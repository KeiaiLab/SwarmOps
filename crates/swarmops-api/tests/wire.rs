//! The native wire's messages (native sync design §2.2): each request and result is pinned by a
//! golden file in `tests/golden_wire/`, one JSON line as the wire carries it.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use swarmops_api::wire::{
    MAX_CHUNK_BYTES, MAX_WIRE_IDS, MAX_WIRE_LINE, WIRE_FACTS, WIRE_GET, WIRE_HAS, WIRE_HELLO,
    WIRE_LAND, WIRE_LIST, WIRE_MOVE, WIRE_PROTOCOL, WIRE_PUT, WIRE_REFS, WIRE_STALL_SECS,
    WireBlobWant, WireChunks, WireCursor, WireGetReq, WireHas, WireHasReq, WireHello, WireHelloReq,
    WireLandReq, WireList, WireListReq, WireMove, WireMoveMode, WireMoveReq, WirePut, WirePutReq,
    WireRef, WireRefs, WireRefsReq, WireRequest,
};
use swarmops_api::*;

/// The directory of the golden files.
fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden_wire")
}

/// A changeset or blob id: 64 lowercase hex digits, `digit` repeated.
fn id(digit: char) -> String {
    digit.to_string().repeat(64)
}

/// What a text decodes to, against a pinned value.
#[derive(Debug, PartialEq, Eq)]
enum Decoded {
    /// The text is refused.
    Refused,
    /// It decodes to the pinned value.
    Same,
    /// It decodes to another value.
    Differs,
}

/// Decodes a text against a pinned value.
type Decode = Box<dyn Fn(&str) -> Decoded>;

/// One pinned message: its file's name, its encoding, and how a text decodes against it.
struct Golden {
    name: &'static str,
    encoded: String,
    same: Decode,
}

fn golden<T>(name: &'static str, value: T) -> Golden
where
    T: Serialize + DeserializeOwned + PartialEq + Debug + 'static,
{
    let encoded = serde_json::to_string(&value).unwrap();
    let same = move |text: &str| match serde_json::from_str::<T>(text) {
        Err(_) => Decoded::Refused,
        Ok(got) if got == value => Decoded::Same,
        Ok(_) => Decoded::Differs,
    };
    Golden {
        name,
        encoded,
        same: Box::new(same),
    }
}

/// A request line of `op`, under this protocol.
fn request<T>(name: &'static str, op: &str, req: T) -> Golden
where
    T: Serialize + DeserializeOwned + PartialEq + Debug + 'static,
{
    golden(name, WireRequest::new(op, WIRE_PROTOCOL, req))
}

/// Every message, each field set to a value other than its default, so that a field lost on
/// the way out or in shows.
fn goldens() -> Vec<Golden> {
    // 1. Requests, as the lines a client writes.
    let mut hello = WireHelloReq::new(1, 2, vec!["blob".into(), "changeset".into()], vec![]);
    hello.features = vec!["lineage".into()];
    let mut refs = WireRefsReq::new();
    refs.after = Some("release/1".into());
    refs.limit = 2;
    let mut list = WireListReq::new(id('a'));
    list.have = vec![id('b')];
    list.after = Some(WireCursor::new(7, id('c')));
    list.limit = 3;
    let mut get = WireGetReq::new("main");
    get.changesets = vec![id('a')];
    get.blobs = vec![WireBlobWant::new(id('a'), id('d'))];
    let mut put = WirePutReq::new(2, 4_096);
    put.adopt = vec![id('b'), id('a')];
    let mut land = WireLandReq::new("main", id('b'), id('a'));
    land.max_attempts = 3;
    land.max_conflict_bytes = 1_024;
    let mut move_ = WireMoveReq::new("feature/x");
    move_.old = Some(id('b'));
    move_.new = Some(id('a'));
    move_.mode = WireMoveMode::Force;

    // 2. Results, as the `result` of an answer's envelope.
    let mut refs_page = WireRefs::new(vec![WireRef::new("main", id('a'))], true);
    refs_page.next = Some("main".into());
    let mut list_page = WireList::new(vec![id('a'), id('b')]);
    list_page.next = Some(WireCursor::new(5, id('b')));

    vec![
        request("hello_req", WIRE_HELLO, hello),
        request("refs_req", WIRE_REFS, refs),
        request("list_req", WIRE_LIST, list),
        request("get_req", WIRE_GET, get),
        request("has_req", WIRE_HAS, WireHasReq::new(vec![id('a'), id('d')])),
        request("put_req", WIRE_PUT, put),
        request("land_req", WIRE_LAND, land),
        request("move_req", WIRE_MOVE, move_),
        golden(
            "hello",
            WireHello::new(
                1,
                "person/ada",
                3,
                vec!["blob".into(), "changeset".into()],
                vec!["lineage".into()],
                "0.12.0",
            ),
        ),
        golden("refs", refs_page),
        golden("list", list_page),
        golden("get", WireChunks::new(2, 4_096)),
        golden("has", WireHas::new(vec![true, false])),
        golden("put", WirePut::new(vec![id('b')], vec![id('a')])),
        golden(
            "move",
            WireMove::new("feature/x", Some(id('b')), Some(id('a'))),
        ),
    ]
}

/// Each message encodes to its golden file's line, and that line decodes to the message; no
/// golden file is left without a message.
#[test]
fn every_wire_message_matches_its_golden() {
    let goldens: Vec<Golden> = goldens()
        .into_iter()
        .chain(queue_goldens())
        .chain(check_goldens())
        .collect();
    for golden in &goldens {
        let path = golden_dir().join(format!("{}.json", golden.name));
        let file = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", golden.name));
        assert_eq!(file, format!("{}\n", golden.encoded), "{}", golden.name);
        assert_eq!((golden.same)(&file), Decoded::Same, "{}", golden.name);
    }

    // Every file is a pinned message's.
    let mut files: Vec<String> = fs::read_dir(golden_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let mut named: Vec<String> = goldens.iter().map(|g| format!("{}.json", g.name)).collect();
    named.sort();
    assert_eq!(files, named);
}

/// Every key path of `value`, outermost first: `["req", "after", "generation"]`.
fn key_paths(value: &Value, prefix: &[String], out: &mut Vec<Vec<String>>) {
    let Value::Object(map) = value else {
        return;
    };
    for (key, inner) in map {
        let mut path = prefix.to_vec();
        path.push(key.clone());
        out.push(path.clone());
        key_paths(inner, &path, out);
    }
}

/// `value` with the key at `path` renamed, as a writer that misspelt one field would send it.
fn renamed(value: &Value, path: &[String]) -> Value {
    let mut copy = value.clone();
    let mut map: &mut Map<String, Value> = copy.as_object_mut().unwrap();
    let (last, outer) = path.split_last().unwrap();
    for key in outer {
        map = map.get_mut(key).unwrap().as_object_mut().unwrap();
    }
    let inner = map.remove(last).unwrap();
    map.insert(format!("{last}_renamed"), inner);
    copy
}

/// The golden test's own check: renaming any one field of any golden line, at any depth, makes
/// the line refused or decode to another value, so a golden can pin no field by accident.
#[test]
fn a_flipped_field_in_any_golden_is_refused_or_differs() {
    for golden in goldens()
        .into_iter()
        .chain(queue_goldens())
        .chain(check_goldens())
    {
        let value: Value = serde_json::from_str(&golden.encoded).unwrap();
        let mut paths = Vec::new();
        key_paths(&value, &[], &mut paths);
        assert!(!paths.is_empty(), "{}", golden.name);
        for path in paths {
            let text = renamed(&value, &path).to_string();
            assert_ne!(
                (golden.same)(&text),
                Decoded::Same,
                "{}: renaming {path:?} went unnoticed",
                golden.name
            );
        }
    }
}

/// The wire's bounds and names are the ones the design documents.
#[test]
fn wire_constants_are_the_documented_values() {
    assert_eq!(WIRE_PROTOCOL, 1);
    assert_eq!(MAX_WIRE_LINE, 1024 * 1024);
    assert_eq!(MAX_WIRE_IDS, 10_000);
    assert_eq!(MAX_CHUNK_BYTES, 64 * 1024 * 1024);
    assert_eq!(WIRE_STALL_SECS, 300);
    let ops = [
        WIRE_HELLO, WIRE_REFS, WIRE_LIST, WIRE_GET, WIRE_HAS, WIRE_PUT, WIRE_LAND, WIRE_MOVE,
        WIRE_FACTS,
    ];
    let names = [
        "wire_hello",
        "wire_refs",
        "wire_list",
        "wire_get",
        "wire_has",
        "wire_put",
        "wire_land",
        "wire_move",
        "wire_facts",
    ];
    assert_eq!(ops, names);
}

/// An answer is one line holding the existing envelope: a land's `LandResp`, or a refusal with
/// its `ConflictReport` in `details`, each within `MAX_WIRE_LINE` and read back unchanged.
#[test]
fn an_envelope_line_of_a_wire_answer_round_trips() {
    // 1. A landed change.
    let landed = LandResp::new(
        LandStatus::Landed,
        id('e'),
        id('b'),
        "main",
        id('b'),
        1,
        false,
        2,
        vec![id('a')],
    );
    let ok = Envelope::ok(WIRE_LAND, landed, Meta::new(3, BTreeMap::new(), "ssh"));
    round_trips(&ok);

    // 2. A refused one, with the paths both sides touched.
    let file = FileConflictOut::new("src/lib.rs", ConflictKindOut::Content);
    let kinds = vec![ConflictKindOut::Content];
    let report = ConflictReport::new(id('b'), id('a'), id('f'), vec![file], kinds, false);
    let mut refusal = OpError::new(ErrorCode::Conflict, "the change conflicts on main");
    let Value::Object(details) = serde_json::to_value(&report).unwrap() else {
        unreachable!("a report is an object");
    };
    refusal.details = details;
    let err: Envelope<LandResp> =
        Envelope::err(WIRE_LAND, refusal, Meta::new(3, BTreeMap::new(), "ssh"));
    round_trips(&err);
}

#[track_caller]
fn round_trips(envelope: &Envelope<LandResp>) {
    let line = serde_json::to_string(envelope).unwrap();
    assert!(!line.contains('\n'));
    assert!(line.len() <= MAX_WIRE_LINE);
    let back: Envelope<LandResp> = serde_json::from_str(&line).unwrap();
    assert_eq!(&back, envelope);
}

/// Rewrites the golden files from `goldens()`. Writes nothing unless `SWARMOPS_REGEN_GOLDEN=1`
/// is set, so `--run-ignored all` never rewrites the pin. Run on purpose, review the diff,
/// commit; `every_wire_message_matches_its_golden` then pins it.
#[test]
#[ignore = "writes tests/golden_wire when SWARMOPS_REGEN_GOLDEN=1; run on purpose"]
fn regenerate_wire_golden() {
    if std::env::var_os("SWARMOPS_REGEN_GOLDEN").is_none() {
        eprintln!("regenerate_wire_golden: SWARMOPS_REGEN_GOLDEN not set; nothing written");
        return;
    }
    fs::create_dir_all(golden_dir()).unwrap();
    for golden in goldens()
        .into_iter()
        .chain(queue_goldens())
        .chain(check_goldens())
    {
        let path = golden_dir().join(format!("{}.json", golden.name));
        fs::write(path, format!("{}\n", golden.encoded)).unwrap();
    }
}

/// The queue's requests and responses (M22 core design §6), as a client and a store exchange
/// them: each field set to a value other than its default.
fn queue_goldens() -> Vec<Golden> {
    // 1. Requests.
    let mut enqueue = QueueEnqueueReq::new("main", Rev::from(id('a')));
    enqueue.base = Some(Rev::from(id('b')));
    enqueue.key = Some("lq-7".into());
    let mut status = QueueStatusReq::new();
    status.target = Some("main".into());
    status.entry = Some(id('e'));
    let mut wait = QueueWaitReq::new(id('e'));
    wait.timeout_s = Some(60);

    // 2. Responses: one entry still checking, one removed by its check, one withdrawn.
    let mut checking =
        QueueEntryOut::new(id('e'), "main", id('a'), id('b'), QueueEntryState::Checking);
    checking.key = Some("lq-7".into());
    checking.position = Some(1);
    checking.candidate = Some(id('c'));
    checking.tree = Some(id('d'));
    checking.verdict = Some(VerdictState::Passed);
    checking.enqueued_by = Some("agent/1".into());
    checking.enqueued_at = Some(1_760_000_000);
    let mut removed =
        QueueEntryOut::new(id('f'), "main", id('a'), id('b'), QueueEntryState::Removed);
    removed.key = Some("lq-8".into());
    removed.removal = Some(RemovalReason::CheckFailed);
    removed.check = Some("just check".into());
    removed.tree = Some(id('d'));
    removed.report = Some(id('8'));
    let mut withdrawn =
        QueueEntryOut::new(id('9'), "main", id('a'), id('b'), QueueEntryState::Removed);
    withdrawn.removal = Some(RemovalReason::Withdrawn);

    vec![
        golden("queue_enqueue_req", enqueue),
        golden(
            "queue_enqueue",
            QueueEnqueueResp::new(checking.clone(), true),
        ),
        golden("queue_status_req", status),
        golden(
            "queue_status",
            QueueStatusResp::new(vec![checking, removed.clone()]),
        ),
        golden("queue_withdraw_req", QueueWithdrawReq::new(id('9'))),
        golden("queue_withdraw", withdrawn),
        golden("queue_wait_req", wait),
    ]
}

/// `check_record`'s request and answer (M32-2), each field set to a value other than its
/// default: a request with a report of one finding, a log digest, a duration and a start.
fn check_goldens() -> Vec<Golden> {
    let mut finding = CheckFindingOut::new(CheckFindingLevel::Warning, "slow test");
    finding.path = Some("src/lib.rs".into());
    finding.line = Some(3);
    let mut report = CheckReportBlob::new(vec![finding]);
    report.findings_total = 4;
    report.counts = CheckReportCounts::new(1, 2, 1);
    report.log_digest = Some(id('7'));
    report.duration_ms = Some(1_200);
    report.started_at = Some(1_760_000_000);
    let mut req = CheckRecordReq::new(
        Rev::from(id('a')),
        "unit",
        CheckRecordState::Failed,
        "1 failed",
    );
    req.tree = Some(id('d'));
    req.stage = Some("after-land".into());
    req.report = Some(report);
    req.expect_key = Some(id('5'));
    req.completed_at = 1_760_000_100;
    let mut resp = CheckRecordResp::new(
        id('6'),
        id('d'),
        "unit",
        id('5'),
        CheckRecordState::TimedOut,
        "after-land",
    );
    resp.replayed = true;
    vec![
        golden("check_record_req", req),
        golden("check_record", resp),
        golden("check_status_req", status_req()),
        golden("check_wait_req", wait_req()),
        golden("check_status", status_resp()),
    ]
}

/// `check_status`'s request (M32-3), each field set to a value other than its default.
fn status_req() -> CheckStatusReq {
    let mut req = CheckStatusReq::new();
    req.rev = Some(Rev::from(id('a')));
    req.tree = Some(id('d'));
    req.git_commit = Some("c".repeat(40));
    req.stage = Some(CheckStage::AfterLand);
    req.target = Some("release/1.0".into());
    req.checks = vec!["unit".into(), "lint".into()];
    req
}

/// `check_wait`'s request (M32-4), each field set to a value other than its default.
fn wait_req() -> CheckWaitReq {
    let mut req = CheckWaitReq::new();
    req.rev = Some(Rev::from(id('a')));
    req.tree = Some(id('d'));
    req.git_commit = Some("c".repeat(40));
    req.stage = Some(CheckStage::AfterLand);
    req.target = Some("release/1.0".into());
    req.checks = vec!["unit".into(), "lint".into()];
    req.timeout_s = Some(90);
    req.stall_s = Some(30);
    req
}

/// `check_status`'s answer by rules: one expired check holding a record, one listed and not
/// required, one required name no file defines, one outside result, two removed checks of which
/// one is required, and the reason no record counts.
fn status_resp() -> CheckStatusResp {
    let mut record = CheckStatusRecordOut::new(
        id('6'),
        id('d'),
        CheckRecordState::Passed,
        "after-land",
        "ci/bot",
        1_760_000_000,
        120,
    );
    record.origin = "serve".into();
    record.completed_at = 1_759_999_880;
    record.summary = "12 tests passed".into();
    record.report = Some(id('7'));
    let mut check = CheckStatusCheckOut::new("unit", CheckStatusState::Expired, id('5'), id('4'));
    check.max_age_s = Some(60);
    check.record = Some(record);
    check.reused = true;
    check.expired_by = Some(CheckExpiredBy::MaxAge);
    check.waits_on = Some(CheckWaitsOn::Record);
    check.waiting_s = Some(30);
    check.uncounted = 2;
    // A check the rules list and do not require, whose definition differs from the target's.
    let mut listed = CheckStatusCheckOut::new("lint", CheckStatusState::Missing, id('1'), id('2'));
    listed.required = false;
    listed.definition_changed = true;
    listed.waits_on = Some(CheckWaitsOn::Record);
    // A required name no check file defines: judged under its outside key, and said so.
    let mut ext = CheckStatusCheckOut::new("ext", CheckStatusState::Missing, id('3'), "");
    ext.outside = true;
    ext.waits_on = Some(CheckWaitsOn::Record);
    ext.note =
        Some("ext is defined in no check file; results for it cannot be recorded yet".into());
    let outside = CheckOutsideOut::new(
        "extra",
        CheckStatusRecordOut::new(
            id('8'),
            id('d'),
            CheckRecordState::Failed,
            "after-land",
            "ci/bot",
            1_760_000_000,
            5,
        ),
    );
    let mut resp = CheckStatusResp::new(
        id('d'),
        CheckStage::AfterLand,
        CheckVerdict::Failed,
        2,
        vec![check, listed, ext],
    );
    resp.changeset = Some(id('a'));
    resp.target = Some("main".into());
    resp.file = Some(".swarmops/checks.toml".into());
    resp.version = Some(1);
    resp.required_by = CheckRequiredBy::Rules;
    resp.removed = vec!["old".into(), "gone".into()];
    resp.removed_required = vec!["old".into()];
    resp.outside = vec![outside];
    resp.outside_omitted = 3;
    resp.retention_days = 30;
    resp.uncounted_because = Some(CheckUncountedOut::new(
        "access_file_invalid",
        "access.toml is not UTF-8 (line 1)",
    ));
    resp
}

/// A store written before the queue: every required operation, none of the queue's; no test
/// calls the former.
struct NoQueue;

impl StoreOps for NoQueue {
    fn repo_info(&self, _: InfoReq) -> Result<RepoInfo, OpError> {
        unreachable!("not called")
    }
    fn commit(&self, _: &Identity, _: CommitReq) -> Result<CommitResp, OpError> {
        unreachable!("not called")
    }
    fn land(&self, _: &Identity, _: LandReq) -> Result<LandResp, OpError> {
        unreachable!("not called")
    }
    fn rebase(&self, _: &Identity, _: RebaseReq) -> Result<RebaseResp, OpError> {
        unreachable!("not called")
    }
    fn resolve_rev(&self, _: ResolveRevReq) -> Result<ResolvedRev, OpError> {
        unreachable!("not called")
    }
    fn blob_put(&self, _: &Identity, _: BlobPutReq) -> Result<BlobPutResp, OpError> {
        unreachable!("not called")
    }
    fn blob_has(&self, _: BlobHasReq) -> Result<BlobHasResp, OpError> {
        unreachable!("not called")
    }
    fn blob_get(&self, _: BlobGetReq) -> Result<BlobGetResp, OpError> {
        unreachable!("not called")
    }
    fn read_file(&self, _: ReadFileReq) -> Result<FileContent, OpError> {
        unreachable!("not called")
    }
    fn read_tree(&self, _: ReadTreeReq) -> Result<TreeListing, OpError> {
        unreachable!("not called")
    }
    fn show(&self, _: ShowReq) -> Result<ChangesetDetail, OpError> {
        unreachable!("not called")
    }
    fn log(&self, _: LogReq) -> Result<LogPage, OpError> {
        unreachable!("not called")
    }
    fn ancestry(&self, _: AncestryReq) -> Result<AncestryResp, OpError> {
        unreachable!("not called")
    }
    fn path_history(&self, _: PathHistoryReq) -> Result<PathHistoryPage, OpError> {
        unreachable!("not called")
    }
    fn diff(&self, _: DiffReq) -> Result<Diff, OpError> {
        unreachable!("not called")
    }
    fn ref_list(&self, _: RefListReq) -> Result<RefListResp, OpError> {
        unreachable!("not called")
    }
    fn ref_set(&self, _: &Identity, _: RefSetReq) -> Result<RefSetResp, OpError> {
        unreachable!("not called")
    }
    fn ref_delete(&self, _: &Identity, _: RefDeleteReq) -> Result<RefSetResp, OpError> {
        unreachable!("not called")
    }
    fn op_log(&self, _: OpLogReq) -> Result<OpLogPage, OpError> {
        unreachable!("not called")
    }
    fn undo(&self, _: &Identity, _: UndoReq) -> Result<UndoResp, OpError> {
        unreachable!("not called")
    }
    fn verify(&self, _: VerifyReq) -> Result<VerifyReport, OpError> {
        unreachable!("not called")
    }
    fn derive(&self, _: DeriveReq) -> Result<DeriveResp, OpError> {
        unreachable!("not called")
    }
}

/// K10: the queue's requests and responses round-trip against their goldens;
/// `E_QUEUE_WAIT_TIMEOUT` is retryable with exit 4; a store without the queue answers each
/// `queue_*` operation `E_INVALID_ARG`, naming it.
#[test]
fn queue_wire_goldens() {
    // 1. Each golden is the encoding of its value and decodes back to it.
    for golden in queue_goldens() {
        let path = golden_dir().join(format!("{}.json", golden.name));
        let file = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", golden.name));
        assert_eq!(file, format!("{}\n", golden.encoded), "{}", golden.name);
        assert_eq!((golden.same)(&file), Decoded::Same, "{}", golden.name);
    }

    // 2. The wait's timeout: retryable, exit 4.
    let code = ErrorCode::QueueWaitTimeout;
    assert_eq!(
        (code.as_str(), code.exit(), code.retryable()),
        ("E_QUEUE_WAIT_TIMEOUT", 4, true)
    );

    // 3. A store without the queue refuses each operation as not built.
    let who = Identity::parse("agent/runner").unwrap();
    let store = NoQueue;
    let refused = [
        store
            .queue_enqueue(&who, QueueEnqueueReq::new("main", Rev::from(id('a'))))
            .unwrap_err(),
        store.queue_status(QueueStatusReq::new()).unwrap_err(),
        store
            .queue_withdraw(&who, QueueWithdrawReq::new(id('e')))
            .unwrap_err(),
    ];
    let ops = ["queue_enqueue", "queue_status", "queue_withdraw"];
    for (error, op) in refused.iter().zip(ops) {
        assert_eq!(error.code, "E_INVALID_ARG", "{op}: {error:?}");
        assert!(!error.retryable, "{op}");
        assert!(error.message.contains(op), "{op}: {}", error.message);
    }
}
