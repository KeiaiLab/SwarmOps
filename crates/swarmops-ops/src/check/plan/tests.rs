//! `check plan`: the decision over checks and changed paths, the lists of changed paths, and the
//! three forms over a store, a directory and a workspace.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use proptest::prelude::*;
use swarmops_api::{
    ChangeInput, ChangeOp, CheckPlanReason, CheckPlanReq, CheckPlanResp, CheckPlanState,
    CheckPlanWidened, CheckStage, CommitReq, ContentInput, ErrorCode, Identity, ItemOutcome,
    LandReq, ModeInput, Rev, StatusAfter, StoreOps, WsCreateReq,
};
use swarmops_store::utf8_path;
use swarmops_ws::workspace::Locate;
use swarmops_ws::{Ctx, RealFs, RealHost};

use super::*;
use crate::LocalOps;
use crate::check::parse;

/// Three checks: `all` reads the whole tree, `docs` the files below `docs`, `rust` the manifest
/// and the files below `src`.
const CHECKS: &str = r#"version = 1
[check.all]
argv = ["true"]
[check.docs]
argv = ["true"]
inputs = ["docs/**"]
[check.rust]
argv = ["true"]
inputs = ["Cargo.toml", "src/**"]
"#;

/// The checks of `text`, or the test fails.
#[track_caller]
fn checks(text: &str) -> Vec<Check> {
    match parse(text.as_bytes()) {
        Ok(file) => file.checks,
        Err(refusal) => panic!("{text:?}: {refusal:?}"),
    }
}

/// The paths `list` as changed, read in full.
fn changed(list: &[&str]) -> Changed {
    Changed::known(list.iter().map(|path| (*path).to_owned()).collect())
}

/// Each check of `checks` as `(name, state, reason)`.
fn marks(checks: &[CheckPlanCheckOut]) -> Vec<(&str, CheckPlanState, CheckPlanReason)> {
    (checks.iter())
        .map(|check| (check.name.as_str(), check.state, check.reason))
        .collect()
}

/// The words of a plan's checks: `name state reason`.
fn words(resp: &CheckPlanResp) -> Vec<String> {
    (resp.checks.iter())
        .map(|check| {
            let state = serde_json::to_value(check.state).unwrap();
            let reason = serde_json::to_value(check.reason).unwrap();
            format!("{} {state} {reason}", check.name)
        })
        .collect()
}

/// A store made in a temporary directory.
struct Lab {
    _dir: tempfile::TempDir,
    root: PathBuf,
    ops: LocalOps,
    who: Identity,
}

impl Lab {
    fn new() -> Lab {
        let dir = tempfile::tempdir().unwrap();
        let root = utf8_path::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&root, "test").unwrap();
        Lab {
            _dir: dir,
            root,
            ops,
            who: Identity::parse("agent/test").unwrap(),
        }
    }

    /// A directory beside the store, not made.
    fn beside(&self, name: &str) -> PathBuf {
        self.root.parent().unwrap().join(name)
    }

    /// Commits `puts` (a path and its text) and the deletion of `gone` on `parent`, a root commit
    /// when none, moving `main` there when `advance` says so; the changeset.
    fn commit(
        &self,
        parent: Option<&str>,
        puts: &[(&str, &str)],
        gone: &[&str],
        advance: bool,
    ) -> String {
        let mut changes: Vec<ChangeInput> = (puts.iter())
            .map(|(path, text)| {
                let mut change = ChangeInput::new((*path).to_owned(), ChangeOp::Put);
                change.content = Some(ContentInput::Inline((*text).to_owned()));
                change.mode = Some(ModeInput::File);
                change
            })
            .collect();
        changes.extend(
            (gone.iter()).map(|path| ChangeInput::new((*path).to_owned(), ChangeOp::Delete)),
        );
        let mut req = CommitReq::new(changes, "c");
        req.parent = parent.map(Rev::from);
        req.advance = advance.then(|| "main".to_owned());
        self.ops.commit(&self.who, req).unwrap().changeset
    }

    /// The root commit of the plan's fixture, on `main`: the checks, one file below `docs`, one
    /// below `src`.
    fn base(&self) -> String {
        let puts = [
            (CHECK_FILE, CHECKS),
            ("docs/a.md", "a\n"),
            ("src/lib.rs", "//! lib\n"),
        ];
        self.commit(None, &puts, &[], true)
    }

    /// The plan of landing `head` onto `main`.
    fn plan(&self, head: &str) -> CheckPlanResp {
        plan(&self.ops, CheckPlanReq::new(head)).unwrap()
    }

    /// The workspace context over this store.
    fn ctx(&self) -> Ctx<'_> {
        let who = Some(self.who.clone());
        Ctx::new(
            &self.ops,
            self.root.clone(),
            who,
            Arc::new(RealFs::new()),
            Arc::new(RealHost::default()),
        )
    }

    /// Makes workspace `name` beside the store on `main`, holding `prefixes` (all when none).
    fn workspace(&self, name: &str, prefixes: &[&str]) -> PathBuf {
        let mut req = WsCreateReq::new(name);
        req.path = Some(self.beside(name).display().to_string());
        req.base = Rev::from("main");
        req.prefixes = prefixes.iter().map(|prefix| (*prefix).to_owned()).collect();
        req.all = prefixes.is_empty();
        req.status_after = StatusAfter::None;
        swarmops_ws::create(&self.ctx(), req).unwrap();
        self.beside(name)
    }
}

/// Each check gets one state and one reason, by the first rule that holds: a check with no
/// input is `whole_tree` when any path changed, one whose inputs match a changed path
/// `input_changed`, the others `no_input_changed`; a directory named exactly matches no input.
#[test]
fn a_plan_marks_each_check_with_one_reason() {
    use CheckPlanReason::{InputChanged, NoInputChanged, WholeTree};
    use CheckPlanState::{NotApplicable, Run};

    let checks = checks(CHECKS);
    let plan = |paths: &[&str]| {
        let decided = decide(Target::Unchecked, &checks, &changed(paths), None, &[]);
        assert!(decided.removed.is_empty(), "{decided:?}");
        decided
    };

    // 1. A path below docs: the check that reads docs, and the one that reads everything.
    assert_eq!(
        marks(&plan(&["docs/a.md"]).checks),
        [
            ("all", Run, WholeTree),
            ("docs", Run, InputChanged),
            ("rust", NotApplicable, NoInputChanged),
        ]
    );

    // 2. The manifest and a source file are the rust check's inputs, a file of no input is not.
    for path in ["Cargo.toml", "src/deep/er/lib.rs"] {
        assert_eq!(
            marks(&plan(&[path]).checks),
            [
                ("all", Run, WholeTree),
                ("docs", NotApplicable, NoInputChanged),
                ("rust", Run, InputChanged),
            ],
            "{path}"
        );
    }
    assert_eq!(
        marks(&plan(&["README.md", "docs"]).checks),
        [
            ("all", Run, WholeTree),
            ("docs", NotApplicable, NoInputChanged),
            ("rust", NotApplicable, NoInputChanged),
        ]
    );

    // 3. Nothing changed: nothing to run, and each is told with the one reason.
    let none = plan(&[]);
    assert_eq!(
        marks(&none.checks),
        [
            ("all", NotApplicable, NoInputChanged),
            ("docs", NotApplicable, NoInputChanged),
            ("rust", NotApplicable, NoInputChanged),
        ]
    );

    // 4. Each carries its definition's digest and its stages, as `check list` gives them.
    for (out, check) in none.checks.iter().zip(&checks) {
        assert_eq!(out.definition_digest, check.definition_digest());
        assert_eq!(out.stages, check.stages);
        assert!(out.needs.is_empty() && out.needed_by.is_none(), "{out:?}");
    }
}

/// A plan of a stage leaves out the checks that are not of it, marked or not; with no stage,
/// every check is planned.
#[test]
fn a_plan_reads_one_stage() {
    let text = format!("{CHECKS}[check.site]\nargv = [\"true\"]\nstages = [\"manual\"]\n");
    let checks = checks(&text);
    let names = |stage: Option<CheckStage>| -> Vec<String> {
        let decided = decide(Target::Unchecked, &checks, &changed(&["x"]), stage, &[]);
        decided.checks.into_iter().map(|check| check.name).collect()
    };
    assert_eq!(names(None), ["all", "docs", "rust", "site"]);
    assert_eq!(names(Some(CheckStage::BeforeLand)), ["all", "docs", "rust"]);
    assert_eq!(names(Some(CheckStage::Manual)), ["site"]);
    assert_eq!(names(Some(CheckStage::Deploy)), Vec::<String>::new());
}

/// Named checks are the plan's alone; a name the file does not define, or one not of the stage,
/// is `E_INVALID_ARG` with the reason that says which.
#[test]
fn a_plan_of_named_checks() {
    let text = format!("{CHECKS}[check.site]\nargv = [\"true\"]\nstages = [\"manual\"]\n");
    let checks = checks(&text);
    let picked = |names: &[&str]| -> Vec<String> {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let decided = decide(Target::Unchecked, &checks, &changed(&["x"]), None, &names);
        decided.checks.into_iter().map(|check| check.name).collect()
    };
    assert_eq!(picked(&["rust", "docs", "rust"]), ["docs", "rust"]);
    assert_eq!(picked(&["site"]), ["site"]);

    let refused = |stage: Option<CheckStage>, name: &str| {
        let names = [name.to_owned()];
        check_names(&checks, stage, &names, "the test").unwrap_err()
    };
    let missing = refused(None, "nope");
    assert_eq!(missing.code, ErrorCode::InvalidArg.as_str(), "{missing:?}");
    assert_eq!(missing.details["reason"], "check");
    assert_eq!(missing.details["check"], "nope");
    let off = refused(Some(CheckStage::BeforeLand), "site");
    assert_eq!(off.details["reason"], "stage", "{off:?}");
    assert_eq!(off.details["stages"], serde_json::json!(["manual"]));
    check_names(
        &checks,
        Some(CheckStage::Manual),
        &["site".to_owned()],
        "the test",
    )
    .unwrap();
}

/// A change that rebases onto a moved target and one that does not land one tree, so they get
/// one plan: the same tree, the same checks, the same removed list.
#[test]
fn the_same_trees_give_the_same_plan() {
    // 1. The target moves on a file the change does not touch; the change as it was and rebased.
    let lab = Lab::new();
    let base = lab.base();
    let unrebased = lab.commit(Some(&base), &[("docs/a.md", "edited\n")], &[], false);
    let moved = lab.commit(Some(&base), &[("src/lib.rs", "//! moved\n")], &[], true);
    let rebased = lab.commit(Some(&moved), &[("docs/a.md", "edited\n")], &[], false);

    // 2. One tree, one plan.
    let (one, other) = (lab.plan(&unrebased), lab.plan(&rebased));
    assert_eq!(
        (one.outcome, other.outcome),
        (Some(ItemOutcome::Clean), Some(ItemOutcome::Clean))
    );
    assert!(one.tree.is_some(), "{one:?}");
    assert_eq!(one.tree, other.tree, "the root tree both land");
    assert_eq!(one.checks, other.checks);
    assert_eq!(one.removed, other.removed);
    assert_eq!(
        (one.onto.as_deref(), one.target.as_deref()),
        (Some(moved.as_str()), Some("main"))
    );
    assert_eq!(
        words(&one),
        [
            "all \"run\" \"whole_tree\"",
            "docs \"run\" \"input_changed\"",
            "rust \"not_applicable\" \"no_input_changed\"",
        ]
    );
    assert_eq!(
        (one.vouched, one.changed, one.widened_by),
        (false, Some(1), None)
    );
}

/// A change already on the target has nothing to land: no path changed, so no check is needed,
/// and the plan still names the tree of the target.
#[test]
fn nothing_to_land_needs_no_check() {
    let lab = Lab::new();
    let base = lab.base();
    let resp = lab.plan(&base);
    assert_eq!(resp.outcome, Some(ItemOutcome::NothingToLand));
    assert_eq!(resp.changed, Some(0));
    assert!(resp.tree.is_some() && resp.widened_by.is_none(), "{resp:?}");
    assert!(
        resp.checks
            .iter()
            .all(|check| check.state == CheckPlanState::NotApplicable
                && check.reason == CheckPlanReason::NoInputChanged),
        "{resp:?}"
    );
    assert_eq!(resp.checks.len(), 3);
}

/// A change the target holds a land of, asked with its key, is `replayed`: nothing is landed,
/// so no check is needed.
#[test]
fn a_keyed_change_that_landed_is_replayed() {
    let lab = Lab::new();
    let base = lab.base();
    let head = lab.commit(Some(&base), &[("docs/a.md", "edited\n")], &[], false);
    let mut land = LandReq::new(head.as_str());
    land.idempotency_key = Some("plan-1".to_owned());
    lab.ops.land(&lab.who, land).unwrap();

    let mut req = CheckPlanReq::new(head.as_str());
    req.idempotency_key = Some("plan-1".to_owned());
    let resp = plan(&lab.ops, req).unwrap();
    assert_eq!(resp.outcome, Some(ItemOutcome::Replayed));
    assert!(
        resp.checks
            .iter()
            .all(|check| check.state == CheckPlanState::NotApplicable),
        "{resp:?}"
    );
    assert_eq!(resp.changed, Some(0));

    // Without the key the same head is a change with nothing left to land.
    assert_eq!(lab.plan(&head).outcome, Some(ItemOutcome::NothingToLand));
}

/// A list of changed paths is read by line, or by NUL; a last empty entry is dropped, a list
/// given and empty is no change, and a name with a space is one path.
#[test]
fn changed_lists_read_by_line_or_by_nul() {
    let by = |bytes: &[u8], nul: bool| {
        let mut file = ChangedFile::new(bytes);
        file.nul = nul;
        Changed::from_parts(&[], Some(file))
    };
    let read = |changed: &Changed| changed.paths.clone().unwrap();

    let lines = by(b"b/c.txt\na.txt\nmy file.txt\n", false);
    assert_eq!(read(&lines), ["a.txt", "b/c.txt", "my file.txt"]);
    assert_eq!(lines.widened, None);
    assert_eq!(
        read(&by(b"a.txt\nb.txt", false)),
        ["a.txt", "b.txt"],
        "no last newline"
    );
    let nul = by(b"b/c.txt\0a.txt\0", true);
    assert_eq!(
        (read(&nul), nul.widened),
        (vec!["a.txt".to_owned(), "b/c.txt".to_owned()], None)
    );

    // A newline is no separator in a NUL list, and is a control character in a name.
    let odd = by(b"we\nird.txt\0ok.txt\0", true);
    assert_eq!(read(&odd), ["ok.txt"]);
    assert_eq!(odd.widened, Some(CheckPlanWidened::PathUnreadable));

    // Given and empty: nothing changed. Not given at all: not known.
    let empty = by(b"", false);
    assert_eq!((read(&empty), empty.widened), (Vec::new(), None));
    assert_eq!(Changed::from_parts(&[], None), Changed::unknown());
    assert_eq!(
        Changed::unknown().widened,
        Some(CheckPlanWidened::ChangesUnknown)
    );
}

/// The paths given as arguments and those read from a file are one list: sorted, each once.
#[test]
fn listed_and_filed_paths_are_one_list() {
    let listed = vec!["b.txt".to_owned(), "a.txt".to_owned()];
    let file = ChangedFile::new(b"a.txt\nc.txt\n");
    let both = Changed::from_parts(&listed, Some(file));
    assert_eq!(both.paths.unwrap(), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(both.widened, None);
    let only = Changed::from_parts(&listed, None);
    assert_eq!(only.paths.unwrap(), ["a.txt", "b.txt"]);
}

/// The directory form reads the files below the directory as they are, and says the caller
/// vouched for them; it knows no tree, no target and no head.
#[test]
fn the_directory_form_is_vouched_for() {
    let lab = Lab::new();
    let dir = lab.beside("tree");
    std::fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::fs::write(dir.join(CHECK_FILE), CHECKS).unwrap();

    let resp = plan_dir(&dir, &changed(&["docs/a.md"]), None, &[]).unwrap();
    assert!(resp.vouched, "{resp:?}");
    assert_eq!(resp.file.as_deref(), Some(CHECK_FILE));
    assert_eq!(resp.version, Some(1));
    assert_eq!(resp.changed, Some(1));
    assert_eq!(
        (
            &resp.tree,
            &resp.target,
            &resp.onto,
            &resp.head,
            &resp.outcome,
            &resp.workspace
        ),
        (&None, &None, &None, &None, &None, &None)
    );
    assert_eq!(
        words(&resp),
        [
            "all \"run\" \"whole_tree\"",
            "docs \"run\" \"input_changed\"",
            "rust \"not_applicable\" \"no_input_changed\"",
        ]
    );

    // A directory that is none is `E_INVALID_ARG`, naming it.
    let none = plan_dir(&lab.beside("absent"), &changed(&[]), None, &[]).unwrap_err();
    assert_eq!(none.code, "E_INVALID_ARG", "{none:?}");
    assert_eq!(none.details["reason"], "dir");
}

/// The workspace form is the plan of its chain, and its edits join the changed paths: a clean
/// workspace is the store's plan of its head and is not vouched for; one with an edit is, and
/// names no tree.
#[test]
fn the_workspace_form_adds_its_edits() {
    let lab = Lab::new();
    lab.base();
    let dir = lab.workspace("w", &[]);
    let ctx = lab.ctx();
    let at = Locate::Name("w".to_owned());

    // 1. Clean: nothing changed, the tree named, the workspace's name given.
    let clean = plan_ws(&ctx, &at, None, &[]).unwrap();
    assert!(!clean.vouched && clean.tree.is_some(), "{clean:?}");
    assert_eq!(
        (clean.workspace.as_deref(), clean.changed, clean.outcome),
        (Some("w"), Some(0), Some(ItemOutcome::NothingToLand))
    );
    assert!(
        clean
            .checks
            .iter()
            .all(|check| check.state == CheckPlanState::NotApplicable)
    );

    // 2. An edit of a source file: the rust check runs, vouched for, no tree.
    std::fs::write(dir.join("src/lib.rs"), "//! edited\n").unwrap();
    let edited = plan_ws(&ctx, &at, None, &[]).unwrap();
    assert!(edited.vouched && edited.tree.is_none(), "{edited:?}");
    assert_eq!(edited.changed, Some(1));
    assert_eq!(
        words(&edited),
        [
            "all \"run\" \"whole_tree\"",
            "docs \"not_applicable\" \"no_input_changed\"",
            "rust \"run\" \"input_changed\"",
        ]
    );
}

/// No list of changed paths in the directory form: every check runs, `widened`, and the plan
/// says why.
#[test]
fn no_changed_list_widens_every_check() {
    let checks = checks(CHECKS);
    let decided = decide(Target::Unchecked, &checks, &Changed::unknown(), None, &[]);
    assert!(
        decided
            .checks
            .iter()
            .all(|check| (check.state, check.reason)
                == (CheckPlanState::Run, CheckPlanReason::Widened)),
        "{decided:?}"
    );

    let lab = Lab::new();
    let dir = lab.beside("tree");
    std::fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::fs::write(dir.join(CHECK_FILE), CHECKS).unwrap();
    let resp = plan_dir(&dir, &Changed::from_parts(&[], None), None, &[]).unwrap();
    assert_eq!(resp.widened_by, Some(CheckPlanWidened::ChangesUnknown));
    assert_eq!(resp.changed, None);
    assert_eq!(resp.checks.len(), 3);
    assert!(
        resp.checks
            .iter()
            .all(|check| check.reason == CheckPlanReason::Widened)
    );
}

/// An entry that is no repository path (absolute, `..`, empty), a quoted line, a control
/// character: left out of the list, every check widened (`path_unreadable`).
#[test]
fn an_unreadable_path_widens_every_check() {
    let checks = checks(CHECKS);
    let bad: [&[u8]; 6] = [
        b"/etc/passwd\ndocs/a.md\n",
        b"../up.txt\ndocs/a.md\n",
        b"\"quoted\\303\\251.txt\"\ndocs/a.md\n",
        b"cr\r\ndocs/a.md\n",
        b"\ndocs/a.md\n",
        b"\xff.txt\ndocs/a.md\n",
    ];
    for bytes in bad {
        let read = Changed::from_parts(&[], Some(ChangedFile::new(bytes)));
        assert_eq!(
            read.widened,
            Some(CheckPlanWidened::PathUnreadable),
            "{bytes:?}"
        );
        assert_eq!(
            read.paths.as_deref(),
            Some(&["docs/a.md".to_owned()][..]),
            "{bytes:?}"
        );
        let decided = decide(Target::Unchecked, &checks, &read, None, &[]);
        assert!(
            decided
                .checks
                .iter()
                .all(|check| check.reason == CheckPlanReason::Widened),
            "{bytes:?}: {decided:?}"
        );
    }

    // A quote leads a path of a NUL list or an argument: it is a name.
    let mut nul = ChangedFile::new(b"\"q.txt\0");
    nul.nul = true;
    assert_eq!(Changed::from_parts(&[], Some(nul)).widened, None);
    assert_eq!(
        Changed::from_parts(&["\"q.txt".to_owned()], None).widened,
        None
    );
}

/// More changed paths than the plan reads, or a list cut at the file's limit: every check
/// widened (`changes_truncated`), and it is named before a path that could not be read.
#[test]
fn a_cut_changed_list_widens_every_check() {
    let checks = checks(CHECKS);

    // 1. A file cut at the limit.
    let mut cut = ChangedFile::new(b"docs/a.md\n");
    cut.cut = true;
    let read = Changed::from_parts(&[], Some(cut));
    assert_eq!(read.widened, Some(CheckPlanWidened::ChangesTruncated));
    let decided = decide(Target::Unchecked, &checks, &read, None, &[]);
    assert!(
        decided
            .checks
            .iter()
            .all(|check| check.reason == CheckPlanReason::Widened)
    );

    // 2. One path more than the plan reads, and an unreadable one: the first cause is named.
    let mut text = String::new();
    for at in 0..=MAX_PLAN_CHANGED_PATHS {
        writeln!(text, "p/{at}").unwrap();
    }
    text.push_str("/absolute\n");
    let big = Changed::from_parts(&[], Some(ChangedFile::new(text.as_bytes())));
    assert_eq!(
        big.paths.as_ref().map(Vec::len),
        Some(MAX_PLAN_CHANGED_PATHS)
    );
    assert_eq!(big.widened, Some(CheckPlanWidened::ChangesTruncated));

    // 3. Exactly the most is read in full.
    let mut exact = String::new();
    for at in 0..MAX_PLAN_CHANGED_PATHS {
        writeln!(exact, "p/{at}").unwrap();
    }
    let all = Changed::from_parts(&[], Some(ChangedFile::new(exact.as_bytes())));
    assert_eq!(
        all.paths.as_ref().map(Vec::len),
        Some(MAX_PLAN_CHANGED_PATHS)
    );
    assert_eq!(all.widened, None);
}

/// A change of more paths than a land check lists (1,000) is widened: every check runs.
#[test]
fn a_change_of_1001_paths_widens_every_check() {
    let lab = Lab::new();
    let base = lab.base();
    let files: Vec<(String, String)> = (0..1_001)
        .map(|at| (format!("gen/f{at:04}.txt"), format!("{at}\n")))
        .collect();
    let puts: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let head = lab.commit(Some(&base), &puts, &[], false);

    let resp = lab.plan(&head);
    assert_eq!(resp.outcome, Some(ItemOutcome::Clean));
    assert_eq!(resp.widened_by, Some(CheckPlanWidened::ChangesTruncated));
    assert_eq!(resp.checks.len(), 3);
    assert!(
        resp.checks
            .iter()
            .all(|check| (check.state, check.reason)
                == (CheckPlanState::Run, CheckPlanReason::Widened)),
        "{resp:?}"
    );
    assert_eq!(resp.changed, Some(1_000));
}

/// A change that conflicts with the target names no tree and no changed path, and every check
/// runs (`conflict`).
#[test]
fn a_conflicting_change_widens_every_check() {
    let lab = Lab::new();
    let base = lab.base();
    lab.commit(Some(&base), &[("docs/a.md", "target\n")], &[], true);
    let head = lab.commit(Some(&base), &[("docs/a.md", "change\n")], &[], false);

    let resp = lab.plan(&head);
    assert_eq!(resp.outcome, Some(ItemOutcome::Conflict));
    assert_eq!(resp.widened_by, Some(CheckPlanWidened::Conflict));
    assert_eq!((resp.tree.as_deref(), resp.changed), (None, None));
    assert_eq!(resp.checks.len(), 3);
    assert!(
        resp.checks
            .iter()
            .all(|check| check.reason == CheckPlanReason::Widened),
        "{resp:?}"
    );
}

/// A sparse workspace's edit off its prefixes is no path a plan can match: every check runs
/// (`edits_outside`), the edit within its prefixes counted as ever.
#[test]
fn edits_off_the_prefixes_widen_every_check() {
    let lab = Lab::new();
    lab.base();
    let dir = lab.workspace("sparse", &["src"]);
    let ctx = lab.ctx();
    let at = Locate::Name("sparse".to_owned());
    std::fs::write(dir.join("src/lib.rs"), "//! edited\n").unwrap();
    let within = plan_ws(&ctx, &at, None, &[]).unwrap();
    assert_eq!((within.widened_by, within.changed), (None, Some(1)));

    std::fs::create_dir_all(dir.join("stray")).unwrap();
    std::fs::write(dir.join("stray/new.txt"), "new\n").unwrap();
    let off = plan_ws(&ctx, &at, None, &[]).unwrap();
    assert_eq!(off.widened_by, Some(CheckPlanWidened::EditsOutside));
    assert!(off.vouched, "{off:?}");
    assert!(
        off.checks
            .iter()
            .all(|check| check.reason == CheckPlanReason::Widened),
        "{off:?}"
    );
}

/// A check file that does not read is an error, not an empty plan.
#[test]
fn a_file_that_does_not_read_is_an_error_not_an_empty_plan() {
    let lab = Lab::new();
    let base = lab.commit(
        None,
        &[(CHECK_FILE, "version = 1\n[check.a]\nargv = []\n")],
        &[],
        true,
    );
    let head = lab.commit(Some(&base), &[("x.txt", "x\n")], &[], false);
    let refused = plan(&lab.ops, CheckPlanReq::new(head.as_str())).unwrap_err();
    assert_eq!(refused.code, "E_CHECK_FILE", "{refused:?}");
    assert_eq!(refused.details["vouched"], false);

    let dir = lab.beside("tree");
    std::fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::fs::write(dir.join(CHECK_FILE), "version = 2\n").unwrap();
    let refused = plan_dir(&dir, &changed(&["x.txt"]), None, &[]).unwrap_err();
    assert_eq!(refused.code, "E_CHECK_FILE", "{refused:?}");
    assert_eq!(refused.details["vouched"], true);

    // An unknown revision is the store's own error.
    let missing = plan(&lab.ops, CheckPlanReq::new("nope")).unwrap_err();
    assert_eq!(missing.code, ErrorCode::RevNotFound.as_str(), "{missing:?}");
}

/// The fixture's check file with `docs` reading `other/**` in place of `docs/**`.
fn narrowed() -> String {
    CHECKS.replace("inputs = [\"docs/**\"]", "inputs = [\"other/**\"]")
}

/// The word of check `name` of `resp`: `state reason`, as the JSON writes them.
fn word_of(resp: &CheckPlanResp, name: &str) -> String {
    let all = words(resp);
    let found = all
        .iter()
        .find(|word| word.starts_with(&format!("{name} ")));
    found
        .unwrap_or_else(|| panic!("no check {name}: {all:?}"))
        .clone()
}

/// A candidate that narrows a check's inputs so that its own change does not match them is not
/// `not_applicable`: its definition is not the target's, so it runs.
#[test]
fn a_narrowed_input_is_a_changed_definition() {
    let lab = Lab::new();
    let base = lab.base();
    let head = lab.commit(
        Some(&base),
        &[(CHECK_FILE, &narrowed()), ("docs/a.md", "edited\n")],
        &[],
        false,
    );
    let resp = lab.plan(&head);
    assert_eq!(
        words(&resp),
        [
            "all \"run\" \"whole_tree\"",
            "docs \"run\" \"definition_changed\"",
            "rust \"not_applicable\" \"no_input_changed\"",
        ]
    );
    assert!(resp.removed.is_empty(), "{resp:?}");
}

/// A check moved into the stage asked is a changed definition there, whatever its inputs say;
/// without a stage the two stage sets differ.
#[test]
fn a_check_moved_into_the_stage_is_a_changed_definition() {
    let site = "[check.site]\nargv = [\"true\"]\ninputs = [\"web/**\"]\n";
    let manual = format!("{CHECKS}{site}stages = [\"manual\"]\n");
    let gate = format!("{CHECKS}{site}");
    let lab = Lab::new();
    let base = lab.commit(
        None,
        &[(CHECK_FILE, &manual), ("web/a.html", "a\n")],
        &[],
        true,
    );
    let head = lab.commit(Some(&base), &[(CHECK_FILE, &gate)], &[], false);

    // 1. The stage asked: the check was not of it at the target, and its inputs do not cover the
    //    check file.
    let mut req = CheckPlanReq::new(head.as_str());
    req.stage = Some(CheckStage::BeforeLand);
    let staged = plan(&lab.ops, req).unwrap();
    assert_eq!(
        word_of(&staged, "site"),
        "site \"run\" \"definition_changed\""
    );
    assert!(staged.removed.is_empty(), "{staged:?}");

    // 2. No stage: its stage set is not the target's.
    let all = lab.plan(&head);
    assert_eq!(word_of(&all, "site"), "site \"run\" \"definition_changed\"");

    // 3. The other way: a check moved out of the stage is no check of the plan, and is named
    //    removed.
    let lab = Lab::new();
    let base = lab.commit(
        None,
        &[(CHECK_FILE, &gate), ("web/a.html", "a\n")],
        &[],
        true,
    );
    let head = lab.commit(Some(&base), &[(CHECK_FILE, &manual)], &[], false);
    let mut req = CheckPlanReq::new(head.as_str());
    req.stage = Some(CheckStage::BeforeLand);
    let out = plan(&lab.ops, req).unwrap();
    assert!(
        out.checks.iter().all(|check| check.name != "site"),
        "{out:?}"
    );
    assert_eq!(out.removed, ["site"]);
}

/// A renamed check runs under its new name, and its old name is removed.
#[test]
fn a_renamed_check_runs_and_its_old_name_is_removed() {
    let lab = Lab::new();
    let base = lab.base();
    let renamed = CHECKS.replace("check.docs", "check.documents");
    let head = lab.commit(Some(&base), &[(CHECK_FILE, &renamed)], &[], false);
    let resp = lab.plan(&head);
    assert_eq!(
        words(&resp),
        [
            "all \"run\" \"whole_tree\"",
            "documents \"run\" \"definition_changed\"",
            "rust \"not_applicable\" \"no_input_changed\"",
        ]
    );
    assert_eq!(resp.removed, ["docs"]);
}

/// A check the candidate deletes has none left to widen: the plan names it removed, the others
/// are planned as ever.
#[test]
fn a_deleted_check_is_named_removed() {
    let lab = Lab::new();
    let base = lab.base();
    let fewer = CHECKS.split("[check.rust]").next().unwrap().to_owned();
    let head = lab.commit(Some(&base), &[(CHECK_FILE, &fewer)], &[], false);
    let resp = lab.plan(&head);
    assert_eq!(
        words(&resp),
        [
            "all \"run\" \"whole_tree\"",
            "docs \"not_applicable\" \"no_input_changed\"",
        ]
    );
    assert_eq!(resp.removed, ["rust"]);
}

/// A head that is behind the target and changes only the legacy file is planned with the
/// target's check file: its checks, not the old ones the head's base holds, and a check the
/// target's file changed since is compared by the target's digest.
#[test]
fn a_stale_head_that_changes_the_legacy_file_plans_with_the_target_s_check_file() {
    // 1. The base holds the check file v1 and a legacy file; the target moves the check file to
    //    v2, which adds a check and changes `docs`; the head edits the legacy file alone.
    let lab = Lab::new();
    let legacy = |argv: &str| format!("{{\"check\": {{\"argv\": [\"{argv}\"]}}}}\n");
    let w1 = legacy("w1");
    let puts = [
        (CHECK_FILE, CHECKS),
        (".swarmops/workspaces.json", w1.as_str()),
    ];
    let base = lab.commit(None, &puts, &[], true);
    let v2 = CHECKS.replace(
        "check.docs]\nargv = [\"true\"]",
        "check.docs]\nargv = [\"false\"]",
    );
    let v2 = format!("{v2}[check.fresh]\nargv = [\"true\"]\n");
    lab.commit(Some(&base), &[(CHECK_FILE, &v2)], &[], true);
    let head = lab.commit(
        Some(&base),
        &[(".swarmops/workspaces.json", legacy("w2").as_str())],
        &[],
        false,
    );

    // 2. The plan lists v2's checks, none removed, and none of them changed.
    let resp = lab.plan(&head);
    let names: Vec<&str> = resp
        .checks
        .iter()
        .map(|check| check.name.as_str())
        .collect();
    assert_eq!(names, ["all", "docs", "fresh", "rust"]);
    assert!(resp.removed.is_empty(), "{resp:?}");
    assert!(
        resp.checks
            .iter()
            .all(|check| check.reason != CheckPlanReason::DefinitionChanged),
        "{resp:?}"
    );
    assert_eq!(resp.changed, Some(1));
}

/// A head that deletes the check file leaves the legacy file's one check, `default`, which the
/// target's file does not define; the target's checks are removed.
#[test]
fn a_head_that_deletes_the_check_file_plans_the_legacy_check() {
    let lab = Lab::new();
    let legacy = "{\"check\": {\"argv\": [\"true\"]}}\n";
    let puts = [(CHECK_FILE, CHECKS), (".swarmops/workspaces.json", legacy)];
    let base = lab.commit(None, &puts, &[], true);
    let head = lab.commit(Some(&base), &[], &[CHECK_FILE], false);
    let resp = lab.plan(&head);
    assert_eq!(resp.file.as_deref(), Some(".swarmops/workspaces.json"));
    assert_eq!(words(&resp), ["default \"run\" \"definition_changed\""]);
    assert_eq!(resp.removed, ["all", "docs", "rust"]);
}

/// A target whose check file does not read has no definition to compare with: every check of the
/// candidate's file is a changed definition, and nothing is removed.
#[test]
fn a_target_whose_file_does_not_read_changes_every_definition() {
    let lab = Lab::new();
    let base = lab.commit(None, &[(CHECK_FILE, "version = 2\n")], &[], true);
    let head = lab.commit(Some(&base), &[(CHECK_FILE, CHECKS)], &[], false);
    let resp = lab.plan(&head);
    assert_eq!(
        words(&resp),
        [
            "all \"run\" \"definition_changed\"",
            "docs \"run\" \"definition_changed\"",
            "rust \"run\" \"definition_changed\"",
        ]
    );
    assert!(resp.removed.is_empty(), "{resp:?}");
}

/// A check file both the change and the target changed merges into bytes no changeset holds: the
/// plan reads the head's and widens every check (`definitions_merged`).
#[test]
fn a_check_file_merged_from_both_sides_widens() {
    let lab = Lab::new();
    let base = lab.commit(
        None,
        &[
            (CHECK_FILE, &format!("{CHECKS}# one\n\n\n\n\n\n# two\n")),
            ("docs/a.md", "a\n"),
        ],
        &[],
        true,
    );
    let target = format!("{CHECKS}# target\n\n\n\n\n\n# two\n");
    lab.commit(Some(&base), &[(CHECK_FILE, &target)], &[], true);
    let theirs = format!("{CHECKS}# one\n\n\n\n\n\n# head\n");
    let head = lab.commit(Some(&base), &[(CHECK_FILE, &theirs)], &[], false);
    let resp = lab.plan(&head);
    assert_eq!(resp.outcome, Some(ItemOutcome::Clean));
    assert_eq!(resp.widened_by, Some(CheckPlanWidened::DefinitionsMerged));
    assert!(
        resp.checks
            .iter()
            .all(|check| check.state == CheckPlanState::Run),
        "{resp:?}"
    );
}

/// An edit of the check file in a workspace, which the target changed since the workspace's base,
/// would merge: every check runs (`definitions_merged`). When the target did not change it, the
/// edit is the file, compared with the target's.
#[test]
fn a_workspace_edit_of_a_check_file_the_target_changed_widens() {
    let lab = Lab::new();
    lab.base();
    let dir = lab.workspace("w", &[]);
    let ctx = lab.ctx();
    let at = Locate::Name("w".to_owned());

    // 1. The target did not change it: the edited file is read, and `docs` narrowed to what its
    //    edit does not touch is a changed definition.
    std::fs::write(dir.join(CHECK_FILE), narrowed()).unwrap();
    let alone = plan_ws(&ctx, &at, None, &[]).unwrap();
    assert_eq!(alone.widened_by, None, "{alone:?}");
    assert_eq!(
        word_of(&alone, "docs"),
        "docs \"run\" \"definition_changed\""
    );
    assert_eq!(
        word_of(&alone, "rust"),
        "rust \"not_applicable\" \"no_input_changed\""
    );

    // 2. The target changes it too: the two would merge.
    let head = lab
        .ops
        .resolve_rev(swarmops_api::ResolveRevReq::new("main"))
        .unwrap()
        .id;
    let moved = format!("{CHECKS}[check.extra]\nargv = [\"true\"]\n");
    lab.commit(Some(&head), &[(CHECK_FILE, &moved)], &[], true);
    let merged = plan_ws(&ctx, &at, None, &[]).unwrap();
    assert_eq!(
        merged.widened_by,
        Some(CheckPlanWidened::DefinitionsMerged),
        "{merged:?}"
    );
    assert!(
        merged
            .checks
            .iter()
            .all(|check| check.state == CheckPlanState::Run),
        "{merged:?}"
    );
}

/// The directory form has no target to compare with: a changed path of the definitions makes
/// every check a changed definition.
#[test]
fn the_directory_form_with_the_check_file_changed_runs_every_check() {
    let lab = Lab::new();
    let dir = lab.beside("tree");
    std::fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::fs::write(dir.join(CHECK_FILE), CHECKS).unwrap();
    for path in [CHECK_FILE, ".swarmops/workspaces.json", ".swarmops"] {
        let resp = plan_dir(&dir, &changed(&[path]), None, &[]).unwrap();
        assert!(
            resp.checks.iter().all(|check| (check.state, check.reason)
                == (CheckPlanState::Run, CheckPlanReason::DefinitionChanged)),
            "{path}: {resp:?}"
        );
    }
    let other = plan_dir(&dir, &changed(&["README.md"]), None, &[]).unwrap();
    assert!(
        other
            .checks
            .iter()
            .all(|check| check.reason != CheckPlanReason::DefinitionChanged)
    );
}

proptest! {
    /// Whatever the files and the paths: a check that is `not_applicable` has no changed path
    /// among its inputs, and the same definition as the target's, with the stage among its
    /// stages.
    #[test]
    fn a_not_applicable_check_has_no_changed_input_and_an_unchanged_definition(
        old in arb_checks(),
        new in arb_checks(),
        paths in proptest::collection::vec(arb_path(), 0..4),
        stage in proptest::option::of(proptest::sample::select(CheckStage::ALL.to_vec())),
    ) {
        let changed = Changed::known(paths.clone());
        let decided = decide(Target::Checks(&old), &new, &changed, stage, &[]);
        for out in decided.checks.iter().filter(|c| c.state == CheckPlanState::NotApplicable) {
            let check = new.iter().find(|c| c.name == out.name).unwrap();
            let before = old.iter().find(|c| c.name == out.name).expect("a defined check");
            prop_assert_eq!(check.definition_digest(), before.definition_digest());
            if let Some(stage) = stage {
                prop_assert!(before.is_of(stage));
            } else {
                prop_assert_eq!(&check.stages, &before.stages);
            }
            let reads = inputs::parse(&check.inputs).unwrap();
            prop_assert!(check.inputs.is_empty() && paths.is_empty()
                || !check.inputs.is_empty() && !paths.iter().any(|p| reads.matches(p)));
        }
        for name in &decided.removed {
            prop_assert!(!new.iter().any(|c| &c.name == name && stage.is_none_or(|s| c.is_of(s))));
        }
    }
}

/// A file of up to four checks from a small set of names, inputs, stages and commands.
fn arb_checks() -> impl Strategy<Value = Vec<Check>> {
    let one = (
        proptest::sample::select(vec!["a", "b", "c", "d"]),
        proptest::sample::select(vec!["true", "false"]),
        proptest::collection::btree_set(
            proptest::sample::select(vec!["docs/**", "src/*", "Cargo.toml", "**"]),
            0..3,
        ),
        proptest::sample::subsequence(CheckStage::ALL.to_vec(), 1..3),
    );
    proptest::collection::vec(one, 0..4).prop_map(|list| {
        let mut by_name = BTreeMap::new();
        for (name, argv, inputs, stages) in list {
            let mut text = format!("version = 1\n[check.{name}]\nargv = [\"{argv}\"]\n");
            if !inputs.is_empty() {
                let list: Vec<String> = inputs.iter().map(|p| format!("{p:?}")).collect();
                writeln!(text, "inputs = [{}]", list.join(", ")).unwrap();
            }
            let stages: Vec<String> = stages.iter().map(|s| format!("{:?}", s.as_str())).collect();
            writeln!(text, "stages = [{}]", stages.join(", ")).unwrap();
            by_name.insert(name, checks(&text).remove(0));
        }
        by_name.into_values().collect()
    })
}

/// A changed path of the small tree the inputs above read.
fn arb_path() -> impl Strategy<Value = String> {
    proptest::sample::select(vec![
        "docs/a.md",
        "docs",
        "src/lib.rs",
        "src/x/y.rs",
        "Cargo.toml",
        "README.md",
    ])
    .prop_map(str::to_owned)
}

// Needs (M30-7).

/// A file whose checks need one another: `build` reads `src/**`, `test` needs `build` and reads
/// `tests/**`, `docs` needs `test` and reads `docs/**`, `lint` needs `build` and reads `lint/**`,
/// `site` reads `site/**`.
const NEEDING: &str = r#"version = 1
[check.build]
argv = ["true"]
inputs = ["src/**"]
[check.docs]
argv = ["true"]
inputs = ["docs/**"]
needs = ["test"]
[check.lint]
argv = ["true"]
inputs = ["lint/**"]
needs = ["build"]
[check.site]
argv = ["true"]
inputs = ["site/**"]
[check.test]
argv = ["true"]
inputs = ["tests/**"]
needs = ["build"]
"#;

/// What a plan says of a check: its name, state, reason and `needed_by`.
type Row = (String, CheckPlanState, CheckPlanReason, Option<String>);

/// The plan of `text` over `paths`, against itself.
fn needing(text: &str, paths: &[&str], stage: Option<CheckStage>, names: &[&str]) -> Vec<Row> {
    let checks = checks(text);
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    let decided = decide(Target::Unchecked, &checks, &changed(paths), stage, &names);
    (decided.checks.into_iter())
        .map(|c| (c.name, c.state, c.reason, c.needed_by))
        .collect()
}

/// The `(name, state, reason)` of each row.
fn triples(rows: &[Row]) -> Vec<(&str, CheckPlanState, CheckPlanReason)> {
    rows.iter().map(|c| (c.0.as_str(), c.1, c.2)).collect()
}

/// A check that a `run` check needs is `run` too, `needed`, whatever it reads: what it needs,
/// transitively, as well; `needed_by` names the first by name of the checks that need it
/// directly, among those that run.
#[test]
fn a_needed_check_runs_with_its_dependant() {
    use CheckPlanReason::{InputChanged, Needed, NoInputChanged};
    use CheckPlanState::{NotApplicable, Run};
    let row = |name: &str, state, reason, by: Option<&str>| -> Row {
        (name.to_owned(), state, reason, by.map(str::to_owned))
    };

    // 1. `docs` reads a changed path: `test` runs for it, and `build` for `test`.
    assert_eq!(
        needing(NEEDING, &["docs/a.md"], None, &[]),
        [
            row("build", Run, Needed, Some("test")),
            row("docs", Run, InputChanged, None),
            row("lint", NotApplicable, NoInputChanged, None),
            row("site", NotApplicable, NoInputChanged, None),
            row("test", Run, Needed, Some("docs")),
        ]
    );

    // 2. Two checks that run need `build`: the smaller name is named.
    assert_eq!(
        needing(NEEDING, &["lint/x", "tests/y"], None, &[]),
        [
            row("build", Run, Needed, Some("lint")),
            row("docs", NotApplicable, NoInputChanged, None),
            row("lint", Run, InputChanged, None),
            row("site", NotApplicable, NoInputChanged, None),
            row("test", Run, InputChanged, None),
        ]
    );

    // 3. A check that needs nothing that runs is not brought in: nothing changed, nothing runs,
    //    and a change that only `site` reads runs `site` alone.
    let none = needing(NEEDING, &[], None, &[]);
    assert!(
        none.iter().all(|c| c.1 == NotApplicable && c.3.is_none()),
        "{none:?}"
    );
    let site = needing(NEEDING, &["site/a"], None, &[]);
    let runs: Vec<&str> = (site.iter())
        .filter(|c| c.1 == Run)
        .map(|c| c.0.as_str())
        .collect();
    assert_eq!(runs, ["site"]);

    // 4. A check that runs for its own reason keeps that reason, though another needs it.
    let both = needing(NEEDING, &["docs/a.md", "tests/b"], None, &[]);
    assert_eq!(both[4], row("test", Run, InputChanged, None), "{both:?}");
    assert_eq!(both[0], row("build", Run, Needed, Some("test")), "{both:?}");

    // 5. Each check lists the checks it needs, sorted; `needed_by` is on the wire, an empty
    //    `needs` is not.
    let checks = checks(NEEDING);
    let paths = changed(&["docs/a.md"]);
    let decided = decide(Target::Unchecked, &checks, &paths, None, &[]);
    let needs: Vec<(&str, Vec<&str>)> = (decided.checks.iter())
        .map(|c| {
            (
                c.name.as_str(),
                c.needs.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        needs,
        [
            ("build", vec![]),
            ("docs", vec!["test"]),
            ("lint", vec!["build"]),
            ("site", vec![]),
            ("test", vec!["build"]),
        ]
    );
    let wire = serde_json::to_value(&decided.checks[0]).unwrap();
    assert_eq!(wire["needed_by"], "test", "{wire}");
    assert!(wire.get("needs").is_none(), "{wire}");
}

/// A need the file does not define leaves its dependant `run`, `widened`: the plan cannot say
/// what the dependant waits for, and the missing check is not listed. It is no error.
#[test]
fn a_need_that_names_nothing_widens_its_dependant() {
    use CheckPlanReason::{InputChanged, NoInputChanged, Widened};
    use CheckPlanState::{NotApplicable, Run};
    let text = NEEDING.replace(
        "needs = [\"build\"]\n[check.site]",
        "needs = [\"ghost\"]\n[check.site]",
    );
    let plan = needing(&text, &["site/a"], None, &[]);
    assert_eq!(
        triples(&plan),
        [
            ("build", NotApplicable, NoInputChanged),
            ("docs", NotApplicable, NoInputChanged),
            ("lint", Run, Widened),
            ("site", Run, InputChanged),
            ("test", NotApplicable, NoInputChanged),
        ]
    );
}

/// A need that is not of the stage asked widens its dependant as well; without a stage, a need of
/// any stage is a check of the file.
#[test]
fn a_need_outside_the_stage_widens_its_dependant() {
    use CheckPlanReason::{InputChanged, NoInputChanged, WholeTree, Widened};
    use CheckPlanState::{NotApplicable, Run};
    let text = "version = 1\n\
        [check.build]\nargv = [\"true\"]\nstages = [\"manual\"]\n\
        [check.docs]\nargv = [\"true\"]\ninputs = [\"docs/**\"]\nneeds = [\"build\"]\n\
        [check.site]\nargv = [\"true\"]\ninputs = [\"site/**\"]\n";
    let stage = Some(CheckStage::BeforeLand);
    let plan = needing(text, &["site/a"], stage, &[]);
    assert_eq!(
        triples(&plan),
        [("docs", Run, Widened), ("site", Run, InputChanged)]
    );

    // Without the stage: `build` is a check of the file, and `docs` reads nothing that changed.
    let all = needing(text, &["site/a"], None, &[]);
    assert_eq!(
        triples(&all),
        [
            ("build", Run, WholeTree),
            ("docs", NotApplicable, NoInputChanged),
            ("site", Run, InputChanged),
        ]
    );

    // In the stage that holds `build`, nothing needs it, and it reads the whole tree.
    let manual = needing(text, &["site/a"], Some(CheckStage::Manual), &[]);
    assert_eq!(triples(&manual), [("build", Run, WholeTree)]);
}

/// A named check's plan brings the checks it needs, transitively, as `check run` selects them:
/// `--check docs` lists `test` and `build` too; a check it does not need is left out.
#[test]
fn a_named_check_s_plan_brings_what_it_needs() {
    let names = |wanted: &[&str]| -> Vec<String> {
        let plan = needing(NEEDING, &["docs/a.md"], None, wanted);
        plan.into_iter().map(|c| c.0).collect()
    };
    assert_eq!(names(&["docs"]), ["build", "docs", "test"]);
    assert_eq!(names(&["lint", "site"]), ["build", "lint", "site"]);
    assert_eq!(names(&["build"]), ["build"]);

    // They are judged as in the whole plan: `build` is needed by `test`, which `docs` needs and
    // `docs` reads a changed path.
    let plan = needing(NEEDING, &["docs/a.md"], None, &["docs"]);
    assert_eq!(plan[0].1, CheckPlanState::Run);
    assert_eq!(plan[0].2, CheckPlanReason::Needed);
    assert_eq!(plan[0].3.as_deref(), Some("test"));

    // A need not of the stage asked is not brought: its dependant is widened instead.
    let text = "version = 1\n\
        [check.build]\nargv = [\"true\"]\nstages = [\"manual\"]\n\
        [check.docs]\nargv = [\"true\"]\nneeds = [\"build\"]\n";
    let plan = needing(text, &[], Some(CheckStage::BeforeLand), &["docs"]);
    assert_eq!(plan.len(), 1, "{plan:?}");
    assert_eq!(plan[0].2, CheckPlanReason::Widened);
}

/// `count` checks named `{prefix}0000` and on, `not_applicable`, none needing another.
fn idle(prefix: &str, count: usize) -> Vec<CheckPlanCheckOut> {
    (0..count)
        .map(|n| {
            let name = format!("{prefix}{n:04}");
            let state = CheckPlanState::NotApplicable;
            CheckPlanCheckOut::new(name, state, CheckPlanReason::NoInputChanged, "d")
        })
        .collect()
}

/// [`bring_needed`] of `checks`, and the steps it took.
fn brought(checks: &mut [CheckPlanCheckOut]) -> u64 {
    STEPS.with(|steps| steps.set(0));
    bring_needed(checks);
    STEPS.with(std::cell::Cell::get)
}

/// A chain of checks, each needing the next, the first run: every other is `needed`, by the one
/// before it. A fan, one check needed by every other, all run: it is `needed`, by the smallest
/// name. At every size the work is a small multiple of the checks times their needs, never the
/// checks squared.
#[test]
fn needs_are_brought_in_linear_work() {
    for count in [10, 100, 1_000] {
        let bound = 4 * u64::try_from(count).unwrap();

        // 1. The chain.
        let mut chain = idle("c", count);
        for (n, check) in chain.iter_mut().enumerate().take(count - 1) {
            check.needs = vec![format!("c{:04}", n + 1)];
        }
        chain[0].state = CheckPlanState::Run;
        chain[0].reason = CheckPlanReason::InputChanged;
        let steps = brought(&mut chain);
        for (n, check) in chain.iter().enumerate().skip(1) {
            assert_eq!(check.state, CheckPlanState::Run, "{count}: {n}");
            assert_eq!(check.reason, CheckPlanReason::Needed, "{count}: {n}");
            let by = format!("c{:04}", n - 1);
            assert_eq!(
                check.needed_by.as_deref(),
                Some(by.as_str()),
                "{count}: {n}"
            );
        }
        assert_eq!(chain[0].reason, CheckPlanReason::InputChanged);
        assert_eq!(chain[0].needed_by, None);
        assert!(
            steps <= bound,
            "a chain of {count}: {steps} steps, more than {bound}"
        );

        // 2. The fan: `a0000` needed by each `b`, which all run.
        let mut fan = idle("a", 1);
        fan.extend(idle("b", count - 1));
        for check in &mut fan[1..] {
            check.needs = vec!["a0000".to_owned()];
            check.state = CheckPlanState::Run;
            check.reason = CheckPlanReason::InputChanged;
        }
        let steps = brought(&mut fan);
        assert_eq!(fan[0].state, CheckPlanState::Run, "{count}");
        assert_eq!(fan[0].reason, CheckPlanReason::Needed, "{count}");
        assert_eq!(fan[0].needed_by.as_deref(), Some("b0000"), "{count}");
        let own = fan[1..]
            .iter()
            .all(|c| c.reason == CheckPlanReason::InputChanged);
        assert!(own, "{count}");
        assert!(
            steps <= bound,
            "a fan of {count}: {steps} steps, more than {bound}"
        );
    }
}
