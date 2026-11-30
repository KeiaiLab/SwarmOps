//! Check records (M7-C1, M32-2): one Check fact per result, its report blob durable before the
//! frame; the same record twice is written once; reads by tree and by key come back in journal
//! order, across the fact runs, the rows past them and the frames past the checkpoint.
//!
//! Every test owns a fresh store: FORMAT 2 upgraded to FORMAT 3 (no `init` makes FORMAT 3 yet).
//! The feature `check` is the build's own: no seam is held.

use std::fs;
use std::sync::Arc;

use camino::Utf8PathBuf;
use swarmops_core::{BlobId, ObjectId, ObjectKind, TreeId, hash_object};
use swarmops_repo::check::{CheckOrigin, CheckRecord, CheckState, RecordRequest, decode_check};
use swarmops_repo::{LocalRepo, RepoError, StoreError, StoreFormat};
use swarmops_store::{Fact, FactKind, Layout, MetaStore, RealFs, Step, check_record_id};
use tempfile::TempDir;

/// Who records, unless a test says otherwise.
const ACTOR: &str = "test/check";

/// The record time every test writes at.
const NOW: i64 = 1_760_000_000;

/// A FORMAT 3 store, and its directory and root.
fn v3_store() -> (TempDir, Utf8PathBuf, LocalRepo) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let repo = LocalRepo::create_as(&root, "check", StoreFormat::V2).expect("create");
    assert!(repo.upgrade().expect("upgrade").upgraded);
    drop(repo);
    let repo = LocalRepo::open(&root).expect("open");
    assert_eq!(repo.format(), StoreFormat::V3);
    (dir, root, repo)
}

/// Tree `n`'s id: any id serves, the store keeps no tree for a record.
fn tree(n: u8) -> TreeId {
    TreeId::new(ObjectId::new([n; 32]))
}

/// Key `n`.
fn key(n: u8) -> [u8; 32] {
    [0x40 + n; 32]
}

/// A passed `unit` on `tree(1)` under `key(1)`, with a report.
fn request() -> RecordRequest {
    let mut req = RecordRequest::new(tree(1), key(1), CheckState::Passed, "unit", ACTOR, NOW);
    "12 tests passed".clone_into(&mut req.summary);
    req.definition = Some([7; 32]);
    req.report = Some(br#"{"version":1}"#.to_vec());
    req
}

/// The length of the store's journal, in bytes.
fn journal_len(root: &Utf8PathBuf) -> u64 {
    let layout = Layout::with_format(root.clone(), StoreFormat::V3);
    fs::metadata(layout.journal_log())
        .expect("the journal")
        .len()
}

/// The ids of `records`, in order.
fn ids(records: &[CheckRecord]) -> Vec<[u8; 32]> {
    records.iter().map(|record| record.record).collect()
}

#[test]
fn record_then_read_by_tree_and_by_key() {
    let (_dir, _root, repo) = v3_store();
    let req = request();
    let recorded = repo.check_record(&req).expect("record");
    assert!(!recorded.replayed);
    let record = recorded.record;

    // 1. The record as written: every field, its report blob durable and readable.
    assert_eq!(record.tree, tree(1));
    assert_eq!(record.key, key(1));
    assert_eq!(record.state, CheckState::Passed);
    assert_eq!(record.name, "unit");
    assert_eq!(record.stage, "before-land");
    assert_eq!(record.origin, "local");
    assert_eq!(record.origin(), CheckOrigin::Local);
    assert_eq!(record.definition, Some([7; 32]));
    assert_eq!(record.run, None);
    assert_eq!(record.completed_at, 0);
    assert_eq!(record.summary, "12 tests passed");
    assert_eq!((record.ts, record.actor.as_str()), (NOW, ACTOR));
    let blob = BlobId::new(hash_object(ObjectKind::Blob, br#"{"version":1}"#));
    assert_eq!(record.report, Some(blob));
    let read = repo.snapshot().expect("a snapshot");
    assert_eq!(read.blob(blob).expect("the report"), br#"{"version":1}"#);

    // 2. Found by its tree and by its key, the same record, its id the fact's.
    let by_tree = read.check_records_by_tree(tree(1)).expect("by tree");
    let by_key = read.check_records_by_key(key(1)).expect("by key");
    assert_eq!(by_tree, std::slice::from_ref(&record));
    assert_eq!(by_key, std::slice::from_ref(&record));
    assert_eq!(
        record.record,
        check_record_id(&record.fact().unwrap()).unwrap()
    );
    assert_eq!(
        read.check_records_by_tree(tree(2)).unwrap(),
        Vec::<CheckRecord>::new()
    );
    assert_eq!(
        read.check_records_by_key(key(2)).unwrap(),
        Vec::<CheckRecord>::new()
    );
}

#[test]
fn records_come_back_in_journal_order_across_a_checkpoint_and_a_compaction() {
    let (_dir, root, repo) = v3_store();
    let mut req = request();
    let mut record = |summary: &str| {
        req.summary = summary.to_owned();
        repo.check_record(&req).expect("record").record
    };

    // 1. A, then more Check facts than a run's floor in one frame (another key), then a
    //    checkpoint and a run: A lies in the fact runs.
    let a = record("a");
    let meta = MetaStore::open_in(
        Layout::with_format(root.clone(), StoreFormat::V3),
        Arc::new(RealFs::new()),
    )
    .expect("the metadata");
    let mut write = meta.write().expect("a write");
    let filler = request();
    for n in 0..1_100u32 {
        let mut other = filler.clone();
        other.key = key(9);
        other.summary = format!("filler {n}");
        other.report = None;
        let fact = RecordRequest::fact_of(&other, None).unwrap();
        write
            .put_fact(fact, swarmops_store::Expect::Any)
            .expect("a filler");
    }
    write.commit().expect("the fillers");
    repo.flush_metadata().expect("a checkpoint");
    assert_eq!(repo.step_views().expect("a run"), Step::Done);

    // 2. B in a row past the runs (a checkpoint passed it), C in a frame past the checkpoint.
    let b = record("b");
    repo.flush_metadata().expect("a checkpoint");
    let c = record("c");

    // 3. In journal order by key and by tree, whatever their times.
    let read = repo.snapshot().expect("a snapshot");
    let by_key = read.check_records_by_key(key(1)).expect("by key");
    assert_eq!(ids(&by_key), ids(&[a.clone(), b.clone(), c.clone()]));
    let by_tree = read.check_records_by_tree(tree(1)).expect("by tree");
    let mine: Vec<CheckRecord> = by_tree.into_iter().filter(|r| r.key == key(1)).collect();
    assert_eq!(ids(&mine), ids(&[a, b, c]));
}

#[test]
fn replay_needs_same_actor_tree_stage_and_key() {
    let (_dir, _root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("record");

    // Each of actor, tree, stage and key changed alone: a record of its own, appended.
    let mut variants = Vec::new();
    let mut by_actor = request();
    by_actor.actor = "test/other".to_owned();
    variants.push(by_actor);
    let mut by_tree = request();
    by_tree.tree = tree(2);
    variants.push(by_tree);
    let mut by_stage = request();
    by_stage.stage = "after-land".to_owned();
    variants.push(by_stage);
    let mut by_key = request();
    by_key.key = key(2);
    variants.push(by_key);
    for req in &variants {
        let recorded = repo.check_record(req).expect("record");
        assert!(!recorded.replayed, "{req:?}");
        assert_ne!(recorded.record.record, first.record.record);
    }

    // The same request again, with other recorders' records after the first on its tree and
    // stage: no longer the last, so a record of its own.
    assert!(!repo.check_record(&request()).expect("record").replayed);

    // And now it is the last: once more, the replay of that one.
    let again = repo.check_record(&request()).expect("record");
    assert!(again.replayed);
}

#[test]
fn same_record_twice_is_replayed_writing_nothing() {
    let (_dir, root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("record");
    let length = journal_len(&root);

    // The same call again: answered, nothing written.
    let again = repo.check_record(&request()).expect("record");
    assert!(again.replayed);
    assert_eq!(again.op, None);
    assert_eq!(again.record, first.record);
    assert_eq!(journal_len(&root), length, "no frame");
    let read = repo.snapshot().expect("a snapshot");
    assert_eq!(read.check_records_by_key(key(1)).unwrap().len(), 1);

    // The second call's report blob, stored before the lock, is there, and no record but the
    // first names it.
    let blob = first.record.report.expect("a report");
    assert_eq!(read.blob(blob).expect("the report"), br#"{"version":1}"#);

    // Another summary is another record.
    let mut other = request();
    other.summary = "11 tests passed".to_owned();
    assert!(!repo.check_record(&other).expect("record").replayed);
    assert!(journal_len(&root) > length);
}

#[test]
fn a_second_final_result_is_appended() {
    let (_dir, _root, repo) = v3_store();
    let passed = repo.check_record(&request()).expect("passed").record;
    let mut failed = request();
    failed.state = CheckState::Failed;
    failed.summary = "1 test failed".to_owned();
    let failed = repo.check_record(&failed).expect("failed");
    assert!(!failed.replayed);

    // A pending after both is accepted too; the key's records, in order.
    let mut pending = request();
    pending.state = CheckState::Pending;
    pending.report = None;
    let pending = repo.check_record(&pending).expect("pending");
    assert!(!pending.replayed);
    let read = repo.snapshot().expect("a snapshot");
    let records = read.check_records_by_key(key(1)).expect("by key");
    let states: Vec<CheckState> = records.iter().map(|r| r.state).collect();
    assert_eq!(
        states,
        [CheckState::Passed, CheckState::Failed, CheckState::Pending]
    );
    assert_eq!(records[0], passed);
    assert_eq!(records[1], failed.record);
}

/// A replay is the LAST record held for the actor, tree, stage and key, not any earlier one: a
/// result that comes back after another is a record of its own, and the latest is the newest.
#[test]
fn a_result_after_another_is_not_a_replay_of_the_first() {
    let (_dir, root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("passed");
    let mut failed = request();
    failed.state = CheckState::Failed;
    failed.summary = "1 test failed".to_owned();
    failed.ts = NOW + 30;
    let failed = repo.check_record(&failed).expect("failed");
    assert!(!failed.replayed);
    let length = journal_len(&root);

    // The first's content again, later: not a replay of the first.
    let mut again = request();
    again.ts = NOW + 60;
    let third = repo.check_record(&again).expect("passed again");
    assert!(!third.replayed);
    assert!(third.op.is_some());
    assert_ne!(
        third.record.record, first.record.record,
        "their times differ"
    );
    assert!(journal_len(&root) > length, "a frame");

    let read = repo.snapshot().expect("a snapshot");
    let records = read.check_records_by_key(key(1)).expect("by key");
    let states: Vec<CheckState> = records.iter().map(|r| r.state).collect();
    assert_eq!(
        states,
        [CheckState::Passed, CheckState::Failed, CheckState::Passed]
    );
    assert_eq!(records.last().expect("a latest"), &third.record);

    // And now that one is the last: its content once more is its replay.
    let mut replay = request();
    replay.ts = NOW + 60;
    let replay = repo.check_record(&replay).expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.record, third.record);
}

/// The key's latest result is decided across recorders: A passed, B failed, A passed again with
/// the same content is a record of its own, so the latest is A's `passed`, not B's `failed`.
#[test]
fn another_recorders_result_between_is_not_skipped_by_a_replay() {
    let (_dir, root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("A passed");
    let mut failed = request();
    failed.actor = "test/other".to_owned();
    failed.state = CheckState::Failed;
    failed.summary = "1 test failed".to_owned();
    failed.ts = NOW + 30;
    assert!(!repo.check_record(&failed).expect("B failed").replayed);
    let length = journal_len(&root);

    let mut again = request();
    again.ts = NOW + 60;
    let third = repo.check_record(&again).expect("A passed again");
    assert!(!third.replayed);
    assert_ne!(third.record.record, first.record.record);
    assert!(journal_len(&root) > length, "a frame");

    let read = repo.snapshot().expect("a snapshot");
    let records = read.check_records_by_key(key(1)).expect("by key");
    assert_eq!(records.len(), 3);
    let last = records.last().expect("a latest");
    assert_eq!(
        (last.state, last.actor.as_str()),
        (CheckState::Passed, ACTOR)
    );

    // A's content once more is now the replay of that last record.
    let mut replay = request();
    replay.ts = NOW + 60;
    assert!(repo.check_record(&replay).expect("replay").replayed);
}

/// The last record under a key for a stage is the last of ANY tree: A passed, B failed (an equal
/// key), A passed again with the same content is a record of its own, so the key's latest final
/// is A's `passed`, which is what a status of A reads.
#[test]
fn a_result_for_another_tree_with_an_equal_key_is_not_skipped_by_a_replay() {
    let (_dir, root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("A passed");
    let mut failed = request();
    failed.tree = tree(2);
    failed.state = CheckState::Failed;
    failed.summary = "1 test failed".to_owned();
    failed.ts = NOW + 30;
    assert!(!repo.check_record(&failed).expect("B failed").replayed);
    let length = journal_len(&root);

    let mut again = request();
    again.ts = NOW + 60;
    let third = repo.check_record(&again).expect("A passed again");
    assert!(!third.replayed, "the last under the key is B's");
    assert!(third.op.is_some());
    assert_ne!(third.record.record, first.record.record);
    assert!(journal_len(&root) > length, "a frame");

    let read = repo.snapshot().expect("a snapshot");
    let records = read.check_records_by_key(key(1)).expect("by key");
    let states: Vec<(TreeId, CheckState)> = records.iter().map(|r| (r.tree, r.state)).collect();
    assert_eq!(
        states,
        [
            (tree(1), CheckState::Passed),
            (tree(2), CheckState::Failed),
            (tree(1), CheckState::Passed)
        ]
    );
    assert_eq!(records.last().expect("a latest"), &third.record);

    // A's content once more is now the replay of that last record.
    let mut replay = request();
    replay.ts = NOW + 60;
    assert!(repo.check_record(&replay).expect("replay").replayed);
}

/// A record id names a record's content: two equal records written in the same second have the
/// same id, and journal order, not the id, says which is later.
#[test]
fn equal_records_in_the_same_second_share_an_id_and_keep_their_order() {
    let (_dir, _root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("passed");
    let mut failed = request();
    failed.state = CheckState::Failed;
    failed.summary = "1 test failed".to_owned();
    assert!(!repo.check_record(&failed).expect("failed").replayed);
    let again = repo.check_record(&request()).expect("passed again");
    assert!(!again.replayed);
    assert_eq!(again.record.record, first.record.record, "one content");

    let read = repo.snapshot().expect("a snapshot");
    let records = read.check_records_by_key(key(1)).expect("by key");
    let states: Vec<CheckState> = records.iter().map(|r| r.state).collect();
    assert_eq!(
        states,
        [CheckState::Passed, CheckState::Failed, CheckState::Passed]
    );
    assert_eq!(records[0].record, records[2].record, "equal ids, in order");
    assert_ne!(records[0].record, records[1].record);
}

#[test]
fn unknown_origin_reads_as_unknown() {
    let (_dir, _root, repo) = v3_store();
    let mut req = request();
    req.origin = "robot".to_owned();
    let record = repo.check_record(&req).expect("record").record;
    assert_eq!(record.origin, "robot");
    assert_eq!(record.origin(), CheckOrigin::Unknown);
    let read = repo.snapshot().expect("a snapshot");
    let found = read.check_records_by_key(key(1)).expect("read back");
    assert_eq!(found[0].origin(), CheckOrigin::Unknown);
    for (word, origin) in [
        ("local", CheckOrigin::Local),
        ("serve", CheckOrigin::Serve),
        ("forge", CheckOrigin::Forge),
        ("", CheckOrigin::Unknown),
    ] {
        assert_eq!(CheckOrigin::of(word), origin, "{word:?}");
    }
}

#[test]
fn format_2_store_is_format_required() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let repo = LocalRepo::create_as(&root, "check", StoreFormat::V2).expect("create");
    let err = repo.check_record(&request()).unwrap_err();
    assert!(
        matches!(
            &err,
            RepoError::Store(StoreError::FormatRequired { name, needs: 3, store: 2 })
                if name == "check"
        ),
        "{err:?}"
    );

    // Nothing written: no report blob either.
    let blob = BlobId::new(hash_object(ObjectKind::Blob, br#"{"version":1}"#));
    assert!(repo.snapshot().expect("a snapshot").blob(blob).is_err());
}

/// Every state's code and word; a decoded fact of another kind, or a cut body, is refused.
#[test]
fn states_and_decoding_are_the_frozen_ones() {
    let states = [
        (CheckState::Pending, 0, "pending", false),
        (CheckState::Passed, 1, "passed", true),
        (CheckState::Failed, 2, "failed", true),
        (CheckState::TimedOut, 3, "timed_out", true),
        (CheckState::Cancelled, 4, "cancelled", true),
        (CheckState::Error, 5, "error", true),
        (CheckState::Neutral, 6, "neutral", true),
    ];
    for (state, code, word, is_final) in states {
        assert_eq!(state.code(), code);
        assert_eq!(CheckState::from_code(code), Some(state));
        assert_eq!(state.as_str(), word);
        assert_eq!(state.is_final(), is_final);
    }
    assert_eq!(CheckState::from_code(7), None);
    let lineage = Fact::new(
        FactKind::Lineage,
        0,
        [1; 32],
        [2; 32],
        0,
        String::new(),
        vec![3; 32],
    )
    .unwrap();
    assert!(matches!(
        decode_check(&lineage),
        Err(RepoError::Internal(_))
    ));
}

/// A result with no `completed_at` completes when it is recorded: the same content an hour later
/// is a new result, a repeat in the same second is the retry the replay is for.
#[test]
fn a_repeat_without_completed_at_is_a_replay_only_in_the_same_second() {
    let (_dir, _root, repo) = v3_store();
    let first = repo.check_record(&request()).expect("first");
    assert!(!first.replayed);

    let mut hour = request();
    hour.ts = NOW + 3_600;
    let hour = repo.check_record(&hour).expect("an hour later");
    assert!(!hour.replayed, "completed an hour later");
    assert!(hour.op.is_some());
    assert_eq!(hour.record.ts, NOW + 3_600);

    // The same second as the last: the replay of it.
    let mut same_second = request();
    same_second.ts = NOW + 3_600;
    let same_second = repo.check_record(&same_second).expect("same second");
    assert!(same_second.replayed);
    assert_eq!(same_second.record, hour.record);

    let read = repo.snapshot().expect("a snapshot");
    assert_eq!(read.check_records_by_key(key(1)).unwrap().len(), 2);
}

/// An explicit `completed_at` is the same completion at any later time, but a replay is a
/// retry: the held record must be at most a day older than the request.
#[test]
fn a_repeat_with_completed_at_is_a_replay_within_a_day_only() {
    let (_dir, _root, repo) = v3_store();
    let mut req = request();
    req.completed_at = NOW - 5;
    let first = repo.check_record(&req).expect("first");
    assert!(!first.replayed);

    let mut hour = req.clone();
    hour.ts = NOW + 3_600;
    let hour = repo.check_record(&hour).expect("an hour later");
    assert!(hour.replayed, "the same completion, inside the window");
    assert_eq!(hour.record, first.record);

    // Exactly a day is inside; a second more is not.
    let mut day = req.clone();
    day.ts = NOW + 86_400;
    assert!(repo.check_record(&day).expect("a day").replayed);
    let mut past = req.clone();
    past.ts = NOW + 86_401;
    let past = repo.check_record(&past).expect("past the day");
    assert!(!past.replayed);
    assert!(past.op.is_some());
    assert_eq!(past.record.ts, NOW + 86_401);

    let read = repo.snapshot().expect("a snapshot");
    assert_eq!(read.check_records_by_key(key(1)).unwrap().len(), 2);
}
