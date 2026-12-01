//! `check_record` over a local store (M32-2): a check's result on a tree written as one Check
//! record under the key the store computes, its report a blob; the caller's mistakes refused
//! before anything is written, each with its `details.reason`.
//!
//! Every test owns a fresh FORMAT 3 store in a temp dir of its own. The feature `check` is the
//! build's own: no seam is held.

use camino::Utf8PathBuf;
use serde_json::json;
use swarmops_api::{
    ChangeInput, ChangeOp, CheckFindingLevel, CheckFindingOut, CheckRecordReq, CheckRecordState,
    CheckReportBlob, CommitReq, ContentInput, ErrorCode, Identity, ModeInput, OpError, ShowReq,
    StoreOps,
};
use swarmops_ops::LocalOps;
use swarmops_ops::check::record::{parse_report, record_at};
use swarmops_repo::LocalRepo;
use swarmops_repo::check::CheckState;
use swarmops_testkit::store::grant_checks;
use tempfile::TempDir;

/// The check file every test's tree holds: `unit` (before-land) and `docs` (manual).
const CHECKS: &str = "version = 1\n\
    [check.unit]\nargv = [\"true\"]\ninputs = [\"src/**\"]\n\
    [check.docs]\nargv = [\"true\"]\nstages = [\"manual\"]\n";

/// The record time the tests that name one give.
const NOW: i64 = 1_760_000_000;

/// Who records.
fn who() -> Identity {
    Identity::parse("test/check").expect("an identity")
}

/// A store of `format` whose `main` holds the check file and `src/lib.rs`, and whose access
/// file grants [`who`] every check: its temp dir, the operations, and its root.
fn store(format: u32) -> (TempDir, LocalOps, Utf8PathBuf) {
    let (dir, ops, root) = bare_store(format);
    grant_checks(&root, who().agent());
    (dir, ops, root)
}

/// The store of [`store`] with no access file.
fn bare_store(format: u32) -> (TempDir, LocalOps, Utf8PathBuf) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let (ops, _) = LocalOps::init_as(&root, "check", Some(format)).expect("init");
    let put = |path: &str, text: &str| {
        let mut change = ChangeInput::new(path.to_owned(), ChangeOp::Put);
        change.content = Some(ContentInput::Inline(text.to_owned()));
        change.mode = Some(ModeInput::File);
        change
    };
    let changes = vec![
        put(".swarmops/checks.toml", CHECKS),
        put("src/lib.rs", "fn main() {}\n"),
    ];
    let mut req = CommitReq::new(changes, "checks".to_owned());
    req.advance = Some("main".to_owned());
    ops.commit(&who(), req).expect("commit");
    (dir, ops, root)
}

/// A passed `unit` on `main`.
fn passed() -> CheckRecordReq {
    CheckRecordReq::new("main", "unit", CheckRecordState::Passed, "12 tests passed")
}

/// `err`'s code and `details.reason`.
fn refusal(err: &OpError) -> (&str, Option<&str>) {
    let reason = err.details.get("reason").and_then(|reason| reason.as_str());
    (err.code.as_str(), reason)
}

/// `result` is refused `E_INVALID_ARG` with `reason`.
#[track_caller]
fn invalid<T: std::fmt::Debug>(result: Result<T, OpError>, reason: &str) -> OpError {
    let err = result.expect_err("refused");
    assert_eq!(
        refusal(&err),
        (ErrorCode::InvalidArg.as_str(), Some(reason)),
        "{err:?}"
    );
    err
}

/// The records the store holds under `key` (64 hex digits).
fn records_under(root: &Utf8PathBuf, key: &str) -> Vec<swarmops_repo::check::CheckRecord> {
    let repo = LocalRepo::open(root).expect("open");
    let key = swarmops_core::ObjectId::from_hex(key).expect("a key").0;
    let read = repo.snapshot().expect("a snapshot");
    read.check_records_by_key(key).expect("by key")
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

/// A refused record writes nothing and turns on no feature: the journal is as `before` took it,
/// and the features do not list `check`. Call it in a store that held no record before.
#[track_caller]
fn assert_nothing_written(root: &Utf8PathBuf, before: &(Vec<u8>, Vec<u8>)) {
    assert!(journal_bytes(root) == *before, "the journal is unchanged");
    assert!(
        !features_text(root).lines().any(|line| line == "check"),
        "no `check` feature: {:?}",
        features_text(root)
    );
}

#[test]
fn check_record_writes_one_fact_and_its_blob() {
    let (_dir, ops, root) = store(3);
    let mut req = passed();
    let mut finding = CheckFindingOut::new(CheckFindingLevel::Warning, "slow test");
    finding.path = Some("src/lib.rs".to_owned());
    req.report = Some(CheckReportBlob::new(vec![finding]));
    let resp = record_at(&ops, &who(), req.clone(), NOW).expect("record");

    // 1. The answer: the record, the tree of main, the key, as given.
    let tree = ops.show(ShowReq::new("main")).expect("show").root;
    assert_eq!(resp.tree, tree);
    assert_eq!((resp.record.len(), resp.key.len()), (64, 64));
    assert_eq!(resp.check, "unit");
    assert_eq!(resp.state, CheckRecordState::Passed);
    assert_eq!(resp.stage, "before-land");
    assert!(!resp.replayed);
    assert!(resp.counted);

    // 2. One Check fact under the key, its report blob the report's JSON.
    let records = records_under(&root, &resp.key);
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.state, CheckState::Passed);
    assert_eq!(record.origin, "local");
    assert_eq!(record.actor, "test/check");
    assert_eq!(record.summary, "12 tests passed");
    assert_eq!(hex(&record.record), resp.record);
    let repo = LocalRepo::open(&root).expect("open");
    let blob = repo
        .snapshot()
        .unwrap()
        .blob(record.report.expect("a report"))
        .expect("the blob");
    let read: CheckReportBlob = serde_json::from_slice(&blob).expect("a report");
    assert_eq!(read, req.report.clone().unwrap());

    // 3. The same record again: replayed, still one fact.
    let again = record_at(&ops, &who(), req, NOW).expect("record again");
    assert!(again.replayed);
    assert_eq!(again.record, resp.record);
    assert_eq!(records_under(&root, &resp.key).len(), 1);
}

#[test]
fn check_record_refuses_unknown_check() {
    let (_dir, ops, root) = store(3);
    let before = journal_bytes(&root);
    let mut req = passed();
    req.check = "ghost".to_owned();
    let err = invalid(ops.check_record(&who(), req), "no_such_check");
    assert_eq!(err.details["check"], "ghost");
    assert_nothing_written(&root, &before);
}

#[test]
fn check_record_refuses_wrong_stage() {
    let (_dir, ops, _root) = store(3);
    for stage in ["after-land", "manual", "Before-Land", "-x", ""] {
        let mut req = passed();
        req.stage = Some(stage.to_owned());
        invalid(ops.check_record(&who(), req), "stage");
    }

    // `docs` is a manual check: its stage, given, is taken; the default is not.
    let mut docs = passed();
    docs.check = "docs".to_owned();
    invalid(ops.check_record(&who(), docs.clone()), "stage");
    docs.stage = Some("manual".to_owned());
    assert_eq!(
        ops.check_record(&who(), docs).expect("record").stage,
        "manual"
    );
}

#[test]
fn check_record_refuses_key_mismatch() {
    let (_dir, ops, _root) = store(3);
    let mut req = passed();
    req.expect_key = Some("00".repeat(32));
    let err = invalid(ops.check_record(&who(), req.clone()), "key_mismatch");
    let key = err.details["key"]
        .as_str()
        .expect("the store's key")
        .to_owned();
    assert_eq!(key.len(), 64);

    // The store's key, expected: recorded under it.
    req.expect_key = Some(key.clone());
    assert_eq!(ops.check_record(&who(), req).expect("record").key, key);
}

#[test]
fn check_record_refuses_bad_report() {
    let (_dir, ops, root) = store(3);
    let before = journal_bytes(&root);

    // 1. A field version 1 does not know, read from the file's bytes.
    let unknown = json!({
        "version": 1, "findings": [], "findings_total": 0,
        "counts": {"error": 0, "warning": 0, "note": 0}, "later": true,
    });
    invalid(
        parse_report(&serde_json::to_vec(&unknown).unwrap()),
        "report",
    );
    let known = json!({
        "version": 1, "findings": [], "findings_total": 0,
        "counts": {"error": 0, "warning": 0, "note": 0},
    });
    assert!(parse_report(&serde_json::to_vec(&known).unwrap()).is_ok());

    // 2. More than 1 MiB of bytes, measured before they are read as JSON.
    let mut big = serde_json::to_vec(&known).unwrap();
    big.resize((1 << 20) + 1, b' ');
    invalid(parse_report(&big), "report");

    // 3. 1,001 findings, a version other than 1, a log digest that is not 64 hex digits.
    let finding = CheckFindingOut::new(CheckFindingLevel::Notice, "n");
    let mut req = passed();
    req.report = Some(CheckReportBlob::new(vec![finding.clone(); 1_001]));
    invalid(ops.check_record(&who(), req), "report");
    let mut versioned = CheckReportBlob::new(Vec::new());
    versioned.version = 2;
    let mut req = passed();
    req.report = Some(versioned);
    invalid(ops.check_record(&who(), req), "report");
    let mut digest = CheckReportBlob::new(Vec::new());
    digest.log_digest = Some("xyz".to_owned());
    let mut req = passed();
    req.report = Some(digest);
    invalid(ops.check_record(&who(), req), "report");

    // 4. More than 1 MiB encoded, within 1,000 findings.
    let mut wide = finding;
    wide.message = Some("m".repeat(2_000));
    let mut req = passed();
    req.report = Some(CheckReportBlob::new(vec![wide; 1_000]));
    invalid(ops.check_record(&who(), req), "report");

    // Every refusal above wrote nothing.
    assert_nothing_written(&root, &before);
}

#[test]
fn check_record_refuses_multiline_summary() {
    let (_dir, ops, _root) = store(3);
    let long = "s".repeat(256);
    for summary in ["two\nlines", "a\rb", "tab\there", "", long.as_str()] {
        let mut req = passed();
        req.summary = summary.to_owned();
        invalid(ops.check_record(&who(), req), "summary");
    }
    let mut req = passed();
    req.summary = "s".repeat(255);
    assert!(ops.check_record(&who(), req).is_ok(), "255 bytes");
}

#[test]
fn check_record_refuses_completed_at_after_record() {
    let (_dir, ops, root) = store(3);
    let before = journal_bytes(&root);
    let mut req = passed();
    req.completed_at = NOW + 1;
    invalid(record_at(&ops, &who(), req.clone(), NOW), "completed_at");
    req.completed_at = -1;
    invalid(record_at(&ops, &who(), req.clone(), NOW), "completed_at");
    assert_nothing_written(&root, &before);
    req.completed_at = NOW;
    assert!(
        record_at(&ops, &who(), req, NOW).is_ok(),
        "at the record's time"
    );
}

#[test]
fn record_at_uses_the_given_time() {
    let (_dir, ops, root) = store(3);
    let resp = record_at(&ops, &who(), passed(), NOW).expect("record");
    let records = records_under(&root, &resp.key);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].ts, NOW);
    assert_eq!(records[0].completed_at, 0);
}

/// `tree` names the tree by its id in place of a revision: its check file is read from the
/// tree, and the key is the one the revision gives; both, or neither, is refused (`target`).
#[test]
fn check_record_takes_a_tree_by_its_id() {
    let (_dir, ops, _root) = store(3);
    let by_rev = record_at(&ops, &who(), passed(), NOW).expect("by rev");
    let mut req = passed();
    req.rev = None;
    req.tree = Some(by_rev.tree.clone());
    let by_tree = record_at(&ops, &who(), req.clone(), NOW).expect("by tree");
    assert_eq!(by_tree.key, by_rev.key);
    assert_eq!(by_tree.tree, by_rev.tree);
    assert!(by_tree.replayed, "the same record");

    // An unknown check of the tree, a tree that is no id, both or neither.
    let mut ghost = req.clone();
    ghost.check = "ghost".to_owned();
    invalid(ops.check_record(&who(), ghost), "no_such_check");
    let mut short = req.clone();
    short.tree = Some("abc".to_owned());
    invalid(ops.check_record(&who(), short), "tree");
    let mut both = req.clone();
    both.rev = Some("main".into());
    invalid(ops.check_record(&who(), both), "target");
    let mut neither = req;
    neither.tree = None;
    invalid(ops.check_record(&who(), neither), "target");
}

/// Both a revision and a tree, or neither, is refused (`target`) and writes nothing.
#[test]
fn check_record_refuses_bad_target_writing_nothing() {
    let (_dir, ops, root) = store(3);
    let before = journal_bytes(&root);
    let mut both = passed();
    both.tree = Some("00".repeat(32));
    invalid(ops.check_record(&who(), both), "target");
    let mut neither = passed();
    neither.rev = None;
    invalid(ops.check_record(&who(), neither), "target");
    assert_nothing_written(&root, &before);
}

/// A result that comes back after another is a new record, not a replay of the first: passed,
/// failed, passed again with the same report is written, written, written; the same call once
/// more is then the replay of the last.
#[test]
fn check_record_replays_only_the_last_record() {
    let (_dir, ops, root) = store(3);
    let mut report = CheckReportBlob::new(Vec::new());
    report.log_digest = Some("ab".repeat(32));
    let mut ok = passed();
    ok.report = Some(report);
    let mut red = ok.clone();
    red.state = CheckRecordState::Failed;
    red.summary = "1 test failed".to_owned();

    let first = record_at(&ops, &who(), ok.clone(), NOW).expect("passed");
    let second = record_at(&ops, &who(), red, NOW + 1).expect("failed");
    let third = record_at(&ops, &who(), ok.clone(), NOW + 2).expect("passed again");
    assert_eq!(
        [first.replayed, second.replayed, third.replayed],
        [false, false, false]
    );
    assert_ne!(third.record, first.record);
    let records = records_under(&root, &first.key);
    assert_eq!(records.len(), 3);
    assert_eq!(records[2].state, CheckState::Passed);
    assert_eq!(hex(&records[2].record), third.record);

    let again = record_at(&ops, &who(), ok, NOW + 2).expect("again");
    assert!(again.replayed);
    assert_eq!(again.record, third.record);
    assert_eq!(records_under(&root, &first.key).len(), 3);
}

#[test]
fn check_record_on_format_2_is_format_required() {
    let (_dir, ops, _root) = store(2);
    let err = ops.check_record(&who(), passed()).expect_err("refused");
    assert_eq!(err.code, ErrorCode::FormatRequired.as_str(), "{err:?}");

    // The caller's mistakes come first.
    let mut req = passed();
    req.summary = String::new();
    invalid(ops.check_record(&who(), req), "summary");
}

/// The files below the store's `objects` directory, by path: a report blob is one of them.
fn object_files(root: &Utf8PathBuf) -> Vec<std::path::PathBuf> {
    let layout = swarmops_testkit::store::layout_of(root.clone());
    let mut found = Vec::new();
    let mut dirs = vec![layout.objects_dir().into_std_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).expect("read a directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// A passed `unit` with a report: refused, it must leave no blob either.
fn passed_with_report() -> CheckRecordReq {
    let mut req = passed();
    req.report = Some(CheckReportBlob::new(vec![CheckFindingOut::new(
        CheckFindingLevel::Warning,
        "slow test",
    )]));
    req
}

/// The store's access file, replaced by `text`.
fn write_access(root: &Utf8PathBuf, text: &str) {
    std::fs::write(root.join("access.toml"), text).expect("write access.toml");
}

/// Whether the access file of `ops`, as it is now, counts `record`.
fn counts(ops: &LocalOps, record: &swarmops_repo::check::CheckRecord) -> bool {
    let access = swarmops_ops::serve::access::Access::load(ops).expect("the access file");
    access.grants_check(&record.actor, &record.name)
}

/// The records of the tree `tree` (64 hex digits), in journal order.
fn records_of_tree(root: &Utf8PathBuf, tree: &str) -> Vec<swarmops_repo::check::CheckRecord> {
    let repo = LocalRepo::open(root).expect("open");
    let id = swarmops_core::ObjectId::from_hex(tree).expect("a tree id");
    let read = repo.snapshot().expect("a snapshot");
    read.check_records_by_tree(swarmops_core::TreeId::new(id))
        .expect("by tree")
}

/// A store with no access file grants nothing: the record is refused as `serve` refuses a
/// store without one, `E_AUTH` `no_access_file`, and nothing is written: not a frame, not the
/// report's blob, not the `check` feature.
#[test]
fn record_without_access_file_is_no_access_file() {
    let (_dir, ops, root) = bare_store(3);
    let journal = journal_bytes(&root);
    let features = features_text(&root);
    let objects = object_files(&root);

    let err = ops
        .check_record(&who(), passed_with_report())
        .expect_err("refused");
    assert_eq!(err.code, ErrorCode::Auth.as_str(), "{err:?}");
    assert_eq!(refusal(&err).1, Some("no_access_file"), "{err:?}");
    assert!(err.hint.is_some(), "{err:?}");

    assert_nothing_written(&root, &journal);
    assert_eq!(features_text(&root), features, "meta/features unchanged");
    assert_eq!(object_files(&root), objects, "no report blob");

    // Also through the clock-given entry, and for a caller who names no check of the file.
    let mut ghost = passed();
    ghost.check = "ghost".to_owned();
    for req in [passed(), ghost] {
        let err = record_at(&ops, &who(), req, NOW).expect_err("refused");
        assert_eq!(refusal(&err).1, Some("no_access_file"), "{err:?}");
    }
    assert_nothing_written(&root, &journal);
}

/// An identity no grant covers for that check is refused `E_POLICY_DENIED` `not_granted`, or
/// `E_AUTH` `unknown_identity` when no grant names it: the journal, the blobs and the features
/// are as they were, and the answer does not tell whether the check exists.
#[test]
fn ungranted_record_is_policy_denied() {
    let (_dir, ops, root) = store(3);
    // `test/check` may record `docs` only; `ci/*` may record `unit`.
    write_access(
        &root,
        "version = 1\n[[grant]]\nwho = [\"test/check\"]\ncheck = [\"docs\"]\n\
         [[grant]]\nwho = [\"ci/*\"]\ncheck = [\"unit\"]\n",
    );
    let journal = journal_bytes(&root);
    let objects = object_files(&root);

    // 1. Named, not for this check.
    let err = ops
        .check_record(&who(), passed_with_report())
        .expect_err("refused");
    assert_eq!(err.code, ErrorCode::PolicyDenied.as_str(), "{err:?}");
    assert_eq!(refusal(&err).1, Some("not_granted"), "{err:?}");
    assert_eq!(err.details["action"], "check");
    assert_eq!(err.details["check"], "unit");
    assert_eq!(err.details["identity"], "test/check");
    assert_nothing_written(&root, &journal);

    // 2. A check the file does not define: the same refusal, before the check file is read.
    let mut ghost = passed();
    ghost.check = "ghost".to_owned();
    let err = ops.check_record(&who(), ghost).expect_err("refused");
    assert_eq!(refusal(&err).1, Some("not_granted"), "{err:?}");

    // 3. Named by no grant at all.
    let stranger = Identity::parse("person/eve").unwrap();
    let err = record_at(&ops, &stranger, passed_with_report(), NOW).expect_err("refused");
    assert_eq!(err.code, ErrorCode::Auth.as_str(), "{err:?}");
    assert_eq!(refusal(&err).1, Some("unknown_identity"), "{err:?}");

    // 4. An identity that a pattern admits, for the check it names, is let in; nothing else is.
    let runner = Identity::parse("ci/runner-1").unwrap();
    assert!(ops.check_record(&runner, passed()).is_ok());
    let mut docs = passed();
    docs.check = "docs".to_owned();
    docs.stage = Some("manual".to_owned());
    let err = ops.check_record(&runner, docs).expect_err("refused");
    assert_eq!(refusal(&err).1, Some("not_granted"), "{err:?}");
    assert_eq!(object_files(&root), objects, "no blob for a refusal");
}

/// A granted caller's record is written and counts.
#[test]
fn granted_record_counts() {
    let (_dir, ops, root) = store(3);
    let resp = record_at(&ops, &who(), passed(), NOW).expect("record");
    assert!(resp.counted);
    let again = record_at(&ops, &who(), passed(), NOW).expect("replay");
    assert!(again.replayed && again.counted);
    let records = records_of_tree(&root, &resp.tree);
    assert_eq!(records.len(), 1);
    assert!(counts(&ops, &records[0]));
}

/// A record in the journal counts only while the access file, as it is now, grants its
/// recorder: a revoked grant stops it, and no file at all counts nothing. The record itself is
/// never rewritten.
#[test]
fn revoked_grant_stops_counting() {
    let (_dir, ops, root) = store(3);
    let resp = ops.check_record(&who(), passed()).expect("record");
    let before = journal_bytes(&root);
    let record = records_of_tree(&root, &resp.tree).remove(0);
    assert!(counts(&ops, &record));

    // 1. The grant goes to another identity: the record stays, and no longer counts.
    write_access(
        &root,
        "version = 1\n[[grant]]\nwho = [\"ci/other\"]\ncheck = [\"*\"]\n",
    );
    assert!(!counts(&ops, &record));
    assert_eq!(records_of_tree(&root, &resp.tree).len(), 1, "still listed");
    assert!(journal_bytes(&root) == before, "nothing rewritten");

    // 2. The grant covers another check: the same.
    write_access(
        &root,
        "version = 1\n[[grant]]\nwho = [\"test/check\"]\ncheck = [\"docs\"]\n",
    );
    assert!(!counts(&ops, &record));

    // 3. Granted again, it counts again.
    grant_checks(&root, "test/*");
    assert!(counts(&ops, &record));

    // 4. No access file: nothing counts.
    std::fs::remove_file(root.join("access.toml")).unwrap();
    let access = swarmops_ops::serve::access::Access::load(&ops).expect_err("no file");
    assert_eq!(access.code, ErrorCode::Auth.as_str());
}

/// A record that reached the journal another way, by an identity no grant covered, is listed
/// and does not count; a grant added later makes it count.
#[test]
fn added_grant_starts_counting_earlier_records() {
    let (_dir, ops, root) = store(3);
    let resp = ops.check_record(&who(), passed()).expect("record");

    // 1. A record by `ci/late`, appended to the store as a host's account may: not through the
    //    operation, which would refuse it.
    let tree = swarmops_core::TreeId::new(swarmops_core::ObjectId::from_hex(&resp.tree).unwrap());
    let key = swarmops_core::ObjectId::from_hex(&resp.key).unwrap().0;
    let repo = LocalRepo::open(&root).expect("open");
    let mut write = swarmops_repo::check::RecordRequest::new(
        tree,
        key,
        CheckState::Failed,
        "unit",
        "ci/late",
        NOW,
    );
    write.summary = "1 failed".to_owned();
    repo.check_record(&write).expect("appended");
    drop(repo);

    // 2. Listed, but only the granted recorder's counts.
    let records = records_of_tree(&root, &resp.tree);
    assert_eq!(records.len(), 2);
    let by = |actor: &str| records.iter().find(|r| r.actor == actor).expect(actor);
    assert!(counts(&ops, by("test/check")));
    assert!(!counts(&ops, by("ci/late")));

    // 3. The grant added: its earlier record counts, and its grant covers no other check.
    write_access(
        &root,
        "version = 1\n[[grant]]\nwho = [\"test/check\", \"ci/late\"]\ncheck = [\"unit\"]\n",
    );
    assert!(counts(&ops, by("ci/late")));
    let access = swarmops_ops::serve::access::Access::load(&ops).unwrap();
    assert!(!access.grants_check("ci/late", "docs"));
}

/// `bytes` in lowercase hex.
fn hex(bytes: &[u8; 32]) -> String {
    swarmops_core::ObjectId::new(*bytes).to_string()
}
