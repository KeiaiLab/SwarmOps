//! `check_status` over a local store (M32-3, M32-9, M32-13): the roll-up of a tree's checks read
//! from the records `check record` wrote, by revision, tree or git commit, at a time the test
//! gives ([`status_at`]).
//!
//! Every test owns a fresh store in a temp dir of its own; the access file is the test's own.

use camino::Utf8PathBuf;
use swarmops_api::{
    ChangeInput, ChangeOp, CheckRecordReq, CheckRecordState, CheckRequiredBy, CheckStage,
    CheckStatusReq, CheckStatusResp, CheckStatusState, CheckVerdict, CommitReq, ContentInput,
    ErrorCode, GitImportReq, Identity, ModeInput, OpError, Rev, ShowReq, StoreOps,
};
use swarmops_ops::LocalOps;
use swarmops_ops::check::record::record_at;
use swarmops_ops::check::status::status_at;
use swarmops_testkit::store::grant_checks;
use tempfile::TempDir;

/// The check file every test's tree holds: `unit` (before-land, a pass counts for an hour),
/// `lint` (before-land) and `docs` (manual).
const CHECKS: &str = "version = 1\n\
    [check.unit]\nargv = [\"true\"]\ninputs = [\"src/**\"]\nmax_age_s = 3600\n\
    [check.lint]\nargv = [\"true\"]\n\
    [check.docs]\nargv = [\"true\"]\nstages = [\"manual\"]\n";

/// The same file without `lint`.
const WITHOUT_LINT: &str = "version = 1\n\
    [check.unit]\nargv = [\"true\"]\ninputs = [\"src/**\"]\nmax_age_s = 3600\n\
    [check.docs]\nargv = [\"true\"]\nstages = [\"manual\"]\n";

/// The time every roll-up is made at.
const NOW: i64 = 1_760_000_000;

/// One day, in seconds.
const DAY: i64 = 86_400;

/// Who records, and is granted.
fn who() -> Identity {
    Identity::parse("test/check").expect("an identity")
}

/// A store of `format` whose `main` holds the check file and `src/lib.rs`, and whose access file
/// grants [`who`] every check: its temp dir, the operations, and its root.
fn store(format: u32) -> (TempDir, LocalOps, Utf8PathBuf) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let (ops, _) = LocalOps::init_as(&root, "check", Some(format)).expect("init");
    let mut req = CommitReq::new(
        vec![
            put(".swarmops/checks.toml", CHECKS),
            put("src/lib.rs", "fn main() {}\n"),
        ],
        "checks".to_owned(),
    );
    req.advance = Some("main".to_owned());
    ops.commit(&who(), req).expect("commit");
    grant_checks(&root, who().agent());
    (dir, ops, root)
}

/// A change that puts `text` at `path`.
fn put(path: &str, text: &str) -> ChangeInput {
    let mut change = ChangeInput::new(path.to_owned(), ChangeOp::Put);
    change.content = Some(ContentInput::Inline(text.to_owned()));
    change.mode = Some(ModeInput::File);
    change
}

/// A recorded `state` for `check` on `main`, summarised `summary`, at `at`.
fn record(
    ops: &LocalOps,
    check: &str,
    state: CheckRecordState,
    summary: &str,
    at: i64,
) -> swarmops_api::CheckRecordResp {
    let req = CheckRecordReq::new("main", check, state, summary);
    record_at(ops, &who(), req, at).expect("record")
}

/// The roll-up of `main`, at [`NOW`].
fn status(ops: &LocalOps) -> CheckStatusResp {
    status_at(ops, CheckStatusReq::new(), NOW).expect("a roll-up")
}

/// The state of the check `name` in `resp`.
fn state_of(resp: &CheckStatusResp, name: &str) -> CheckStatusState {
    (resp.checks.iter())
        .find(|check| check.name == name)
        .unwrap_or_else(|| panic!("no check {name}: {:?}", resp.checks))
        .state
}

/// `result` is refused `E_INVALID_ARG` with `reason`.
#[track_caller]
fn invalid<T: std::fmt::Debug>(result: Result<T, OpError>, reason: &str) -> OpError {
    let err = result.expect_err("refused");
    let got = err.details.get("reason").and_then(|reason| reason.as_str());
    assert_eq!(
        (err.code.as_str(), got),
        (ErrorCode::InvalidArg.as_str(), Some(reason)),
        "{err:?}"
    );
    err
}

/// The bytes of the journal of the store at `root`: `journal.log` and `journal.off`.
fn journal_bytes(root: &Utf8PathBuf) -> (Vec<u8>, Vec<u8>) {
    let layout = swarmops_testkit::store::layout_of(root.clone());
    let log = std::fs::read(layout.journal_log()).expect("the journal");
    let off = std::fs::read(layout.journal_off()).expect("the offsets");
    (log, off)
}

/// The store's features file, as text: empty when the store holds none.
fn features_text(root: &Utf8PathBuf) -> String {
    let layout = swarmops_testkit::store::layout_of(root.clone());
    std::fs::read_to_string(layout.features_file()).unwrap_or_default()
}

#[test]
fn status_rolls_up_what_was_recorded() {
    let (_dir, ops, _root) = store(3);
    let unit = record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);
    record(&ops, "lint", CheckRecordState::Passed, "clean", NOW - 20);
    // A result for a check of another stage is no part of this one.
    let mut docs = CheckRecordReq::new("main", "docs", CheckRecordState::Failed, "broken");
    docs.stage = Some("manual".to_owned());
    record_at(&ops, &who(), docs, NOW - 5).expect("record docs");

    let resp = status(&ops);
    let head = ops.show(ShowReq::new("main")).expect("show");
    assert_eq!(resp.tree, head.root);
    assert_eq!(resp.changeset.as_deref(), Some(head.id.as_str()));
    assert_eq!(resp.target, None);
    assert_eq!(resp.stage, CheckStage::BeforeLand);
    assert_eq!(resp.file.as_deref(), Some(".swarmops/checks.toml"));
    assert_eq!(resp.version, Some(1));
    assert_eq!((resp.required_count, resp.retention_days), (2, 90));
    assert_eq!(resp.verdict, CheckVerdict::Passed);
    assert!(resp.removed.is_empty() && resp.outside.is_empty());
    assert!(resp.uncounted_because.is_none());
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["lint", "unit"]);

    // The unit's line: the record, who made it, when, and how old it is.
    let line = &resp.checks[1];
    assert_eq!(
        (line.state, line.reused, line.uncounted),
        (CheckStatusState::Passed, false, 0)
    );
    assert_eq!(line.max_age_s, Some(3600));
    assert_eq!(line.key.len(), 64);
    let shown = line.record.as_ref().expect("a record");
    assert_eq!(shown.id, unit.record);
    assert_eq!(shown.recorded_by, "test/check");
    assert_eq!((shown.at, shown.age_s), (NOW - 10, 10));
    assert_eq!(shown.summary, "ok");

    // The manual stage reads the manual check, whose failure is its.
    let mut req = CheckStatusReq::new();
    req.stage = Some(CheckStage::Manual);
    let manual = status_at(&ops, req, NOW).expect("manual");
    assert_eq!(manual.required_count, 1);
    assert_eq!(state_of(&manual, "docs"), CheckStatusState::Failed);
    assert_eq!(manual.verdict, CheckVerdict::Failed);

    // By the tree's id: the same answer but for the changeset.
    let mut req = CheckStatusReq::new();
    req.tree = Some(head.root.clone());
    let by_tree = status_at(&ops, req, NOW).expect("by tree");
    assert_eq!(by_tree.changeset, None);
    let mut same = resp.clone();
    same.changeset = None;
    assert_eq!(by_tree, same);
}

/// Two trees share a key (a change outside the check's inputs). A passed, B failed, A passed
/// again with the same content: A's status reads `passed`, not B's `failed`.
#[test]
fn a_rerun_on_one_tree_after_another_trees_result_reads_passed() {
    let (_dir, ops, _root) = store(3);
    let tree_a = ops.show(ShowReq::new("main")).expect("show").root;
    let mut req = CommitReq::new(vec![put("README.md", "hello\n")], "readme".to_owned());
    req.advance = Some("main".to_owned());
    ops.commit(&who(), req).expect("commit");
    let tree_b = ops.show(ShowReq::new("main")).expect("show").root;
    assert_ne!(tree_a, tree_b);

    let on = |tree: &str, state, summary: &str, at| {
        let mut req = CheckRecordReq::new("main", "unit", state, summary);
        req.rev = None;
        req.tree = Some(tree.to_owned());
        record_at(&ops, &who(), req, at).expect("record")
    };
    on(&tree_a, CheckRecordState::Passed, "ok", NOW - 30);
    on(&tree_b, CheckRecordState::Failed, "broken", NOW - 20);
    on(&tree_a, CheckRecordState::Passed, "ok", NOW - 10);

    let mut req = CheckStatusReq::new();
    req.tree = Some(tree_a);
    let resp = status_at(&ops, req, NOW).expect("a roll-up");
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Passed);
}

#[test]
fn a_read_changes_nothing_and_needs_no_check_feature() {
    let (_dir, ops, root) = store(3);

    // 1. A store that holds no record: every check missing, and the store as it was.
    let (journal, features) = (journal_bytes(&root), features_text(&root));
    assert!(
        !features.lines().any(|line| line == "check"),
        "{features:?}"
    );
    let resp = status(&ops);
    assert_eq!(resp.verdict, CheckVerdict::Pending);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Missing);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Missing);
    assert!(journal_bytes(&root) == journal, "the journal is unchanged");
    assert_eq!(features_text(&root), features, "no feature turned on");

    // 2. With records, the same.
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);
    let (journal, features) = (journal_bytes(&root), features_text(&root));
    assert!(features.lines().any(|line| line == "check"));
    let mut req = CheckStatusReq::new();
    req.target = Some("main".to_owned());
    status_at(&ops, req, NOW).expect("a roll-up");
    status(&ops);
    assert!(journal_bytes(&root) == journal, "the journal is unchanged");
    assert_eq!(features_text(&root), features);
}

#[test]
fn status_of_format_2_store_is_all_missing() {
    let (_dir, ops, root) = store(2);
    let (journal, features) = (journal_bytes(&root), features_text(&root));
    let resp = status(&ops);
    assert_eq!(resp.required_count, 2);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Missing);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Missing);
    assert_eq!(resp.verdict, CheckVerdict::Pending);
    assert!(journal_bytes(&root) == journal, "the journal is unchanged");
    assert_eq!(features_text(&root), features);
}

#[test]
fn revoked_grant_reads_missing_with_uncounted() {
    let (_dir, ops, root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);
    record(&ops, "lint", CheckRecordState::Passed, "clean", NOW - 10);
    assert_eq!(status(&ops).verdict, CheckVerdict::Passed);

    // The grant goes to someone else: what the recorder wrote counts no more, and is counted.
    grant_checks(&root, "test/someone-else");
    let resp = status(&ops);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Missing);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Missing);
    assert_eq!(resp.verdict, CheckVerdict::Pending);
    for check in &resp.checks {
        assert_eq!((check.uncounted, check.record.is_none()), (1, true));
    }
    assert!(resp.uncounted_because.is_none(), "the file is usable");

    // A grant that names the check, and not the other, counts for that one only.
    let text = "version = 1\n[[grant]]\nwho = [\"test/check\"]\ncheck = [\"unit\"]\n";
    std::fs::write(root.join("access.toml"), text).expect("access.toml");
    let resp = status(&ops);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Passed);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Missing);
}

#[test]
fn an_unusable_access_file_counts_nothing_and_says_why() {
    let (_dir, ops, root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);
    record(&ops, "lint", CheckRecordState::Passed, "clean", NOW - 10);

    // 1. No access file: the read answers, nothing counts, and the reason is a field.
    std::fs::remove_file(root.join("access.toml")).expect("remove");
    let resp = status(&ops);
    assert_eq!(resp.verdict, CheckVerdict::Pending);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Missing);
    assert!(resp.checks.iter().all(|check| check.uncounted == 1));
    let why = resp.uncounted_because.expect("a reason");
    assert_eq!(why.reason, "no_access_file");
    assert!(why.message.contains("access.toml"), "{why:?}");
    assert_eq!(resp.retention_days, 90);

    // 2. An access file that cannot be read: the same, with its error line in the words.
    let broken = "version = 1\n[[grant]]\nwho = [\"test/check\"\ncheck = [\"*\"]\n";
    std::fs::write(root.join("access.toml"), broken).expect("access.toml");
    let resp = status(&ops);
    assert_eq!(resp.verdict, CheckVerdict::Pending);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Missing);
    assert!(resp.checks.iter().all(|check| check.uncounted == 1));
    let why = resp.uncounted_because.expect("a reason");
    assert_eq!(why.reason, "access_file_invalid");
    assert!(why.message.contains("line"), "{why:?}");
    assert!(
        !why.message.contains(root.as_str()),
        "no host path: {why:?}"
    );

    // 3. Mended, it counts again.
    grant_checks(&root, who().agent());
    let resp = status(&ops);
    assert_eq!(resp.verdict, CheckVerdict::Passed);
    assert!(resp.uncounted_because.is_none());
}

#[test]
fn retention_comes_from_the_access_file() {
    let (_dir, ops, root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "old", NOW - 2 * DAY);
    record(&ops, "lint", CheckRecordState::Passed, "new", NOW - 3_600);

    // 1. The default, 90 days: both are inside it (the unit's pass has aged out by max_age_s).
    let resp = status(&ops);
    assert_eq!(resp.retention_days, 90);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Expired);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Passed);

    // 2. One day: the older one leaves the roll-up, the record staying where it is.
    let text = "version = 1\n[[grant]]\nwho = [\"test/check\"]\ncheck = [\"*\"]\n\
                [checks]\nretention_days = 1\n";
    std::fs::write(root.join("access.toml"), text).expect("access.toml");
    let resp = status(&ops);
    assert_eq!(resp.retention_days, 1);
    let unit = resp.checks.iter().find(|c| c.name == "unit").unwrap();
    assert_eq!(unit.state, CheckStatusState::Missing);
    assert_eq!((unit.uncounted, unit.record.is_none()), (0, true));
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Passed);

    // 3. A day on, the other leaves too.
    let later = status_at(&ops, CheckStatusReq::new(), NOW + DAY).expect("later");
    assert_eq!(state_of(&later, "lint"), CheckStatusState::Missing);
}

#[test]
fn a_pass_expires_by_max_age_and_a_new_one_renews_it() {
    let (_dir, ops, _root) = store(3);
    record(&ops, "lint", CheckRecordState::Passed, "clean", NOW - 10);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 3_600);
    let resp = status(&ops);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Passed, "an hour");
    assert_eq!(resp.verdict, CheckVerdict::Passed);

    // A second later, `unit` is an hour and a second old; nothing was written for it.
    let resp = status_at(&ops, CheckStatusReq::new(), NOW + 1).expect("later");
    let unit = resp.checks.iter().find(|c| c.name == "unit").unwrap();
    assert_eq!(unit.state, CheckStatusState::Expired);
    assert_eq!(unit.expired_by, Some(swarmops_api::CheckExpiredBy::MaxAge));
    assert_eq!(unit.record.as_ref().unwrap().age_s, 3_601);
    assert_eq!(resp.verdict, CheckVerdict::Pending);

    // A new pass renews it.
    record(&ops, "unit", CheckRecordState::Passed, "ok again", NOW);
    let resp = status_at(&ops, CheckStatusReq::new(), NOW + 1).expect("renewed");
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Passed);
}

/// A check re-run every hour that records the same passed result with no `completed_at` is a new
/// result each time, not a replay of the first: status reads `passed`, not `expired`.
#[test]
fn an_identical_rerun_past_max_age_renews_the_pass() {
    let (_dir, ops, _root) = store(3);
    let later = NOW + 3_601;
    record(&ops, "lint", CheckRecordState::Passed, "clean", later);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW);
    let rerun = record(&ops, "unit", CheckRecordState::Passed, "ok", later);
    assert!(!rerun.replayed, "a re-run records a new result");
    let resp = status_at(&ops, CheckStatusReq::new(), later).expect("a roll-up");
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Passed);
}

#[test]
fn a_result_from_the_future_is_expired() {
    let (_dir, ops, _root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW + 301);
    record(&ops, "lint", CheckRecordState::Passed, "clean", NOW + 300);
    let resp = status(&ops);
    assert_eq!(state_of(&resp, "unit"), CheckStatusState::Expired);
    assert_eq!(state_of(&resp, "lint"), CheckStatusState::Passed);
    assert_eq!(resp.verdict, CheckVerdict::Pending);
}

#[test]
fn a_target_that_defines_more_fails_the_verdict() {
    let (_dir, ops, _root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);
    record(&ops, "lint", CheckRecordState::Passed, "clean", NOW - 10);

    // A change that drops `lint` from the check file, not landed.
    let req = CommitReq::new(
        vec![put(".swarmops/checks.toml", WITHOUT_LINT)],
        "drop lint".to_owned(),
    );
    let dropped = ops.commit(&who(), req).expect("commit");
    let unit = CheckRecordReq::new(
        dropped.changeset.as_str(),
        "unit",
        CheckRecordState::Passed,
        "ok",
    );
    record_at(&ops, &who(), unit, NOW - 10).expect("record on the change");

    // 1. On its own, everything it requires passed.
    let mut req = CheckStatusReq::new();
    req.rev = Some(Rev::from(dropped.changeset.as_str()));
    let alone = status_at(&ops, req.clone(), NOW).expect("alone");
    assert_eq!(
        (alone.required_count, alone.verdict),
        (1, CheckVerdict::Passed)
    );
    assert_eq!(alone.removed.len(), 0);
    assert_eq!(alone.target, None);
    let json = serde_json::to_value(&alone).unwrap();
    assert!(json.get("target").is_none(), "{json}");

    // 2. Against `main`, which defines `lint`: removed, and failed whatever passed.
    req.target = Some("main".to_owned());
    let against = status_at(&ops, req, NOW).expect("against main");
    assert_eq!(against.removed, ["lint"]);
    assert_eq!(against.required_count, 1);
    assert_eq!(state_of(&against, "unit"), CheckStatusState::Passed);
    assert_eq!(against.verdict, CheckVerdict::Failed);
    assert_eq!(against.target.as_deref(), Some("main"));

    // 3. Only a target: its own head, nothing removed.
    let mut req = CheckStatusReq::new();
    req.target = Some("main".to_owned());
    let head = status_at(&ops, req, NOW).expect("head of main");
    assert_eq!(head.removed.len(), 0);
    assert_eq!(head.verdict, CheckVerdict::Passed);
}

#[test]
fn checks_narrow_the_list_and_not_the_verdict() {
    let (_dir, ops, _root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);
    let mut req = CheckStatusReq::new();
    req.checks = vec!["unit".to_owned(), "unit".to_owned()];
    let resp = status_at(&ops, req, NOW).expect("narrowed");
    assert_eq!(resp.checks.len(), 1);
    assert_eq!(resp.checks[0].name, "unit");
    assert_eq!(resp.required_count, 2, "lint is still required");
    assert_eq!(resp.verdict, CheckVerdict::Pending, "and still missing");

    // A name that is no check of the stage is the caller's mistake, whatever the file holds.
    for name in ["ghost", "docs"] {
        let mut req = CheckStatusReq::new();
        req.checks = vec![name.to_owned()];
        let err = invalid(status_at(&ops, req, NOW), "no_such_check");
        assert_eq!(err.details["check"], name);
    }
}

#[test]
fn a_bad_request_is_the_callers_error() {
    let (_dir, ops, _root) = store(3);
    let head = ops.show(ShowReq::new("main")).expect("show");
    let ask = |rev: Option<&str>, tree: Option<&str>, commit: Option<&str>| {
        let mut req = CheckStatusReq::new();
        req.rev = rev.map(Rev::from);
        req.tree = tree.map(str::to_owned);
        req.git_commit = commit.map(str::to_owned);
        status_at(&ops, req, NOW)
    };
    let oid = "ab".repeat(20);

    // 1. More than one subject.
    invalid(ask(Some("main"), Some(&head.root), None), "subject");
    invalid(ask(Some("main"), None, Some(&oid)), "subject");
    invalid(ask(None, Some(&head.root), Some(&oid)), "subject");

    // 2. A tree or a commit that is no full id.
    invalid(ask(None, Some("abc"), None), "tree");
    invalid(ask(None, Some(&"zz".repeat(32)), None), "tree");
    invalid(ask(None, None, Some("abc")), "git_commit");
    invalid(ask(None, None, Some(&"zz".repeat(20))), "git_commit");

    // 3. A revision, a ref, a tree the store lacks.
    let missing = ask(Some("no-such-rev"), None, None).expect_err("no such revision");
    assert_eq!(missing.code, ErrorCode::RevNotFound.as_str());
    let mut req = CheckStatusReq::new();
    req.target = Some("release/none".to_owned());
    assert!(status_at(&ops, req, NOW).is_err());
    assert!(ask(None, Some(&"ab".repeat(32)), None).is_err());
}

#[test]
fn status_unknown_git_commit_is_not_found() {
    let (_dir, ops, root) = store(3);
    let (journal, features) = (journal_bytes(&root), features_text(&root));
    let mut req = CheckStatusReq::new();
    req.git_commit = Some("ab".repeat(20));
    let err = status_at(&ops, req, NOW).expect_err("an unknown commit");
    assert_eq!(err.code, ErrorCode::RevNotFound.as_str(), "{err:?}");
    assert_eq!(err.details["reason"], "git_commit_unknown");
    assert_eq!(err.details["git_commit"], "ab".repeat(20));
    let hint = err.hint.as_deref().expect("a hint");
    assert!(hint.contains("imported or exported"), "{hint}");
    assert!(hint.contains("so fetch"), "{hint}");
    assert!(journal_bytes(&root) == journal && features_text(&root) == features);
}

#[test]
fn status_by_tree_and_by_git_commit_agree() {
    if let Some(why) = swarmops_testkit::git::skipped("linear") {
        eprintln!("skipped: {why}");
        return;
    }
    let fixture = swarmops_testkit::git::fixture("linear");
    let repo = fixture.repo.as_deref().expect("a repository");
    let (_dir, ops, _root) = store(3);

    // 1. The fixture's history, imported onto its own ref: its head commit is a changeset now.
    let mut import = GitImportReq::new(repo.to_str().expect("UTF-8"));
    import.target_ref = "release/git".to_owned();
    let imported = ops.git_import(&who(), import).expect("import");
    let oid = imported.git_head_sha.clone();
    let shown = ops.show(ShowReq::new("release/git")).expect("show");
    assert_eq!(shown.id, imported.head_changeset);

    // 2. By the commit, by the changeset and by the tree: one tree, one answer.
    let mut by_commit = CheckStatusReq::new();
    by_commit.git_commit = Some(oid.to_ascii_uppercase());
    let commit = status_at(&ops, by_commit, NOW).expect("by commit");
    let mut by_rev = CheckStatusReq::new();
    by_rev.rev = Some(Rev::from("release/git"));
    let rev = status_at(&ops, by_rev, NOW).expect("by rev");
    let mut by_tree = CheckStatusReq::new();
    by_tree.tree = Some(shown.root.clone());
    let tree = status_at(&ops, by_tree, NOW).expect("by tree");

    assert_eq!(commit.tree, shown.root);
    assert_eq!(commit.changeset.as_deref(), Some(shown.id.as_str()));
    assert_eq!(commit, rev);
    assert_eq!(tree.changeset, None);
    let mut same = commit.clone();
    same.changeset = None;
    assert_eq!(tree, same);

    // The fixture holds no check file: nothing is required, and that is not a pass.
    assert_eq!(
        (commit.required_count, commit.verdict),
        (0, CheckVerdict::None)
    );
    assert_eq!(commit.file, None);
}

#[test]
fn a_narrowed_answer_says_so() {
    let (_dir, ops, _root) = store(3);
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);

    // With `checks` the answer is narrowed, though the verdict and the count cover everything.
    let mut req = CheckStatusReq::new();
    req.checks = vec!["unit".to_owned()];
    let narrowed = status_at(&ops, req, NOW).expect("narrowed");
    assert!(narrowed.narrowed);
    assert_eq!(narrowed.required_count, 2);
    let json = serde_json::to_value(&narrowed).unwrap();
    assert_eq!(json["narrowed"], true, "{json}");

    // Without it the field is left out.
    let whole = status(&ops);
    assert!(!whole.narrowed);
    let json = serde_json::to_value(&whole).unwrap();
    assert!(json.get("narrowed").is_none(), "{json}");
}

#[test]
fn a_tree_with_no_check_file_is_verdict_none() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let (ops, _) = LocalOps::init_as(&root, "check", Some(3)).expect("init");
    let mut req = CommitReq::new(vec![put("src/lib.rs", "fn main() {}\n")], "bare".to_owned());
    req.advance = Some("main".to_owned());
    ops.commit(&who(), req).expect("commit");
    grant_checks(&root, who().agent());

    let resp = status(&ops);
    assert_eq!(resp.file, None);
    assert_eq!((resp.required_count, resp.verdict), (0, CheckVerdict::None));
    assert!(resp.checks.is_empty() && resp.removed.is_empty());
}

#[test]
fn a_target_whose_check_file_does_not_read_is_a_check_file_error() {
    let (_dir, ops, _root) = store(3);
    let good = ops.show(ShowReq::new("main")).expect("show").id;
    // The head of main now holds a check file that is not TOML.
    let mut req = CommitReq::new(
        vec![put(".swarmops/checks.toml", "version = 1\n[check.lint\n")],
        "break the file".to_owned(),
    );
    req.advance = Some("main".to_owned());
    ops.commit(&who(), req).expect("commit");

    // The good tree alone rolls up; compared with the broken target it is refused.
    let mut req = CheckStatusReq::new();
    req.rev = Some(Rev::from(good.as_str()));
    status_at(&ops, req.clone(), NOW).expect("the tree's own file reads");
    req.target = Some("main".to_owned());
    let err = status_at(&ops, req, NOW).expect_err("the target's file does not read");
    assert_eq!(err.code, ErrorCode::CheckFile.as_str(), "{err:?}");
}

/// The roll-up of `main` as the target, at [`NOW`].
fn status_for_main(ops: &LocalOps, stage: Option<CheckStage>) -> Result<CheckStatusResp, OpError> {
    let mut req = CheckStatusReq::new();
    req.target = Some("main".to_owned());
    req.stage = stage;
    status_at(ops, req, NOW)
}

#[test]
fn status_with_invalid_rules_is_policy_denied() {
    let (_dir, ops, root) = store(3);
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = []\n",
    )
    .expect("a rules file");

    // With a target the file is read, and refuses; without one nothing reads it.
    let err = status_for_main(&ops, None).expect_err("refused");
    assert_eq!(err.code, ErrorCode::PolicyDenied.as_str(), "{err:?}");
    assert_eq!(err.details["reason"], "rules_file_invalid", "{err:?}");
    assert_eq!(err.details["line"], 4, "{err:?}");
    status(&ops);
}

#[test]
fn status_by_rules_end_to_end() {
    let (_dir, ops, root) = store(3);
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\"]\n",
    )
    .expect("a rules file");
    record(&ops, "unit", CheckRecordState::Passed, "ok", NOW - 10);

    // Only `unit` is required: it passed, `lint` (not recorded) is listed and not required.
    let resp = status_for_main(&ops, None).expect("a roll-up");
    assert_eq!(resp.required_by, CheckRequiredBy::Rules);
    assert_eq!(
        (resp.required_count, resp.verdict),
        (1, CheckVerdict::Passed)
    );
    let lint = resp.checks.iter().find(|c| c.name == "lint").expect("lint");
    assert_eq!(
        (lint.required, lint.state),
        (false, CheckStatusState::Missing)
    );
    assert!(
        resp.checks
            .iter()
            .find(|c| c.name == "unit")
            .unwrap()
            .required
    );

    // A name no check file defines is an outside result, which nothing can record yet: pending.
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\", \"ext\"]\n",
    )
    .expect("a rules file");
    let resp = status_for_main(&ops, None).expect("a roll-up");
    let ext = resp.checks.iter().find(|c| c.name == "ext").expect("ext");
    assert_eq!((ext.outside, ext.state), (true, CheckStatusState::Missing));
    assert_eq!(
        (resp.required_count, resp.verdict),
        (2, CheckVerdict::Pending)
    );

    // On the wire: `outside` only where true, checks by name.
    let json = serde_json::to_value(&resp).unwrap();
    assert_eq!(json["required_by"], "rules");
    assert_eq!(json["checks"][0]["name"], "ext");
    assert_eq!(json["checks"][0]["outside"], true);
    assert_eq!(json["checks"][0]["definition_digest"], "");
    assert!(json["checks"][2].get("outside").is_none(), "{json}");
}

#[test]
fn other_stage_ignores_the_rules() {
    let (_dir, ops, root) = store(3);
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\"]\n",
    )
    .expect("a rules file");
    let resp = status_for_main(&ops, Some(CheckStage::Manual)).expect("a roll-up");
    assert_eq!(resp.required_by, CheckRequiredBy::Stage);
    assert_eq!(resp.checks.len(), 1);
    assert!(resp.checks[0].required);
}

#[test]
fn without_target_ignores_the_rules() {
    let (_dir, ops, root) = store(3);
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\"]\n",
    )
    .expect("a rules file");
    let resp = status(&ops);
    assert_eq!(resp.required_by, CheckRequiredBy::Stage);
    assert_eq!(resp.required_count, 2);
}

#[test]
fn with_rules_the_target_must_name_a_ref() {
    let (_dir, ops, root) = store(3);
    let main = ops
        .resolve_rev(swarmops_api::ResolveRevReq::new("main"))
        .expect("main")
        .id;
    assert!(main.len() > 12);

    // Without a rules file any revision is a target, as before.
    for target in [main.clone(), "main~0".to_owned(), main[..12].to_owned()] {
        let mut req = CheckStatusReq::new();
        req.target = Some(target);
        status_at(&ops, req, NOW).expect("a roll-up");
    }

    // With one, a target that is not exactly a ref's name is refused, and says what is.
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\"]\n",
    )
    .expect("a rules file");
    for target in [main.clone(), "main~0".to_owned(), main[..12].to_owned()] {
        let mut req = CheckStatusReq::new();
        req.target = Some(target);
        let err = invalid(status_at(&ops, req, NOW), "target_not_a_ref");
        assert!(
            err.hint.as_deref().is_some_and(|h| h.contains("ref")),
            "{err:?}"
        );
    }
    let resp = status_for_main(&ops, None).expect("a ref is a target");
    assert_eq!(resp.required_by, CheckRequiredBy::Rules);
}

#[test]
fn a_required_check_the_change_introduces_is_a_changed_definition_end_to_end() {
    let (_dir, ops, root) = store(3);
    std::fs::write(
        root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\", \"extra\"]\n",
    )
    .expect("a rules file");

    // A change that adds `extra` to the check file, rolled up against `main`, which has none.
    let with_extra = format!("{CHECKS}[check.extra]\nargv = [\"true\"]\n");
    let req = CommitReq::new(
        vec![put(".swarmops/checks.toml", &with_extra)],
        "adds extra".to_owned(),
    );
    let change = ops.commit(&who(), req).expect("commit");
    let mut req = CheckStatusReq::new();
    req.rev = Some(Rev::from(change.changeset.as_str()));
    req.target = Some("main".to_owned());
    let resp = status_at(&ops, req, NOW).expect("a roll-up");
    let flag = |name: &str| {
        resp.checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no check {name}"))
            .definition_changed
    };
    assert!(flag("extra"), "{resp:?}");
    assert!(!flag("unit"), "{resp:?}");
}
