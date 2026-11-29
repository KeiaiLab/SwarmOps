//! `check plan`: the decision over checks and changed paths, the lists of changed paths, and the
//! three forms over a store, a directory and a workspace.

use std::fmt::Write as _;
use std::sync::Arc;

use camino::Utf8PathBuf;
use swarmops_api::{
    ChangeInput, ChangeOp, CheckPlanReason, CheckPlanReq, CheckPlanResp, CheckPlanState,
    CheckPlanWidened, CheckStage, CommitReq, ContentInput, ErrorCode, Identity, ItemOutcome,
    LandReq, ModeInput, Rev, StatusAfter, StoreOps, WsCreateReq,
};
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
    root: Utf8PathBuf,
    ops: LocalOps,
    who: Identity,
}

impl Lab {
    fn new() -> Lab {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&root, "test").unwrap();
        Lab {
            _dir: dir,
            root,
            ops,
            who: Identity::parse("agent/test").unwrap(),
        }
    }

    /// A directory beside the store, not made.
    fn beside(&self, name: &str) -> Utf8PathBuf {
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
    fn workspace(&self, name: &str, prefixes: &[&str]) -> Utf8PathBuf {
        let mut req = WsCreateReq::new(name);
        req.path = Some(self.beside(name).to_string());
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
