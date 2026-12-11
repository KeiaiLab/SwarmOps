//! `check wait`'s loop, over a store that answers a list of roll-ups and a clock that never
//! sleeps: what each look decides, how long a wait sleeps, and what its errors say.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use serde_json::{Value, json};
use swarmops_api::{
    AncestryReq, AncestryResp, BlobGetReq, BlobGetResp, BlobHasReq, BlobHasResp, BlobPutReq,
    BlobPutResp, ChangesetDetail, CheckRecordState, CheckStage, CheckStatusCheckOut,
    CheckStatusRecordOut, CheckStatusReq, CheckStatusResp, CheckStatusState, CheckVerdict,
    CheckWaitReq, CommitReq, CommitResp, DeriveReq, DeriveResp, Diff, DiffReq, FileContent,
    Identity, InfoReq, LandReq, LandResp, LogPage, LogReq, OpError, OpLogPage, OpLogReq,
    PathHistoryPage, PathHistoryReq, ReadFileReq, ReadTreeReq, RebaseReq, RebaseResp, RefDeleteReq,
    RefListReq, RefListResp, RefSetReq, RefSetResp, RepoInfo, ResolveRevReq, ResolvedRev, ShowReq,
    StoreOps, TreeListing, UndoReq, UndoResp, VerifyReport, VerifyReq,
};

use super::{WaitClock, wait};

/// The tree every roll-up is about.
const TREE: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

/// A clock whose sleep advances its time and is written down.
struct StepClock {
    now: Cell<Duration>,
    slept: RefCell<Vec<Duration>>,
}

impl StepClock {
    fn new() -> Self {
        Self {
            now: Cell::new(Duration::ZERO),
            slept: RefCell::new(Vec::new()),
        }
    }

    /// The sleeps made so far.
    fn sleeps(&self) -> Vec<Duration> {
        self.slept.borrow().clone()
    }

    /// The sum of the sleeps made so far.
    fn total(&self) -> Duration {
        self.slept.borrow().iter().sum()
    }
}

impl WaitClock for StepClock {
    fn elapsed(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&self, d: Duration) {
        self.now.set(self.now.get() + d);
        self.slept.borrow_mut().push(d);
    }
}

/// A store whose `check_status` answers the next roll-up of its list, the last one again when
/// the list is spent, and counts the looks. Every other operation is not called.
struct Script {
    answers: Vec<CheckStatusResp>,
    looks: Cell<usize>,
    asked: RefCell<Vec<CheckStatusReq>>,
}

impl Script {
    fn new(answers: Vec<CheckStatusResp>) -> Self {
        Self {
            answers,
            looks: Cell::new(0),
            asked: RefCell::new(Vec::new()),
        }
    }

    /// How many looks were made.
    fn looks(&self) -> usize {
        self.looks.get()
    }
}

impl StoreOps for Script {
    fn check_status(&self, req: CheckStatusReq) -> Result<CheckStatusResp, OpError> {
        let at = self.looks.get();
        self.looks.set(at + 1);
        let mut resp = self.answers[at.min(self.answers.len() - 1)].clone();
        // A store lists only the checks a request names, as `check status` does.
        if !req.checks.is_empty() {
            resp.checks.retain(|check| req.checks.contains(&check.name));
            resp.narrowed = true;
        }
        self.asked.borrow_mut().push(req);
        Ok(resp)
    }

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

/// The record id `n` names: 64 hex digits.
fn record_id(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

/// A required check `name` in `state`, with record `record` (its id's digit) when given.
fn check(name: &str, state: CheckStatusState, record: Option<u8>) -> CheckStatusCheckOut {
    let mut out = CheckStatusCheckOut::new(name, state, "e".repeat(64), "f".repeat(64));
    out.record = record.map(|n| {
        let outcome = match state {
            CheckStatusState::Passed => CheckRecordState::Passed,
            CheckStatusState::Pending => CheckRecordState::Pending,
            _ => CheckRecordState::Failed,
        };
        CheckStatusRecordOut::new(record_id(n), TREE, outcome, "before-land", "ci/bot", 100, 0)
    });
    out
}

/// A roll-up of `checks` with `verdict`.
fn rollup(verdict: CheckVerdict, checks: Vec<CheckStatusCheckOut>) -> CheckStatusResp {
    let count = checks.len() as u64;
    CheckStatusResp::new(TREE, CheckStage::BeforeLand, verdict, count, checks)
}

/// A pending roll-up: `a` pending, `b` missing, `c` passed.
fn pending() -> CheckStatusResp {
    rollup(
        CheckVerdict::Pending,
        vec![
            check("a", CheckStatusState::Pending, Some(1)),
            check("b", CheckStatusState::Missing, None),
            check("c", CheckStatusState::Passed, Some(3)),
        ],
    )
}

/// A passed roll-up of one check.
fn passed() -> CheckStatusResp {
    rollup(
        CheckVerdict::Passed,
        vec![check("a", CheckStatusState::Passed, Some(1))],
    )
}

/// A request with the given timeout and stall.
fn req(timeout_s: u64, stall_s: u64) -> CheckWaitReq {
    let mut req = CheckWaitReq::new();
    req.tree = Some(TREE.to_owned());
    req.timeout_s = Some(timeout_s);
    req.stall_s = Some(stall_s);
    req
}

/// The details of `error` as a value.
fn detail_map(error: &OpError) -> Value {
    Value::Object(error.details.clone())
}

#[test]
fn passed_on_first_look_answers_it() {
    let store = Script::new(vec![passed()]);
    let clock = StepClock::new();
    let resp = wait(&store, req(60, 60), &clock).unwrap();
    assert_eq!(resp, passed());
    assert_eq!(store.looks(), 1);
    assert_eq!(clock.sleeps(), Vec::<Duration>::new());
}

#[test]
fn none_answers_at_once_and_is_not_passed() {
    let store = Script::new(vec![rollup(CheckVerdict::None, Vec::new())]);
    let clock = StepClock::new();
    let resp = wait(&store, req(60, 60), &clock).unwrap();
    assert_eq!(resp.verdict, CheckVerdict::None);
    assert_eq!(store.looks(), 1);
    assert_eq!(clock.sleeps(), Vec::<Duration>::new());
}

#[test]
fn failed_is_check_failed_with_the_failing_checks() {
    let mut failed = rollup(
        CheckVerdict::Failed,
        vec![
            check("a", CheckStatusState::Failed, Some(7)),
            check("b", CheckStatusState::Passed, Some(8)),
        ],
    );
    failed.removed = vec!["c".to_owned()];
    failed.removed_required = vec!["c".to_owned()];
    failed.target = Some("main".to_owned());
    let store = Script::new(vec![failed]);
    let clock = StepClock::new();
    let error = wait(&store, req(60, 60), &clock).unwrap_err();
    assert_eq!(error.code, "E_CHECK_FAILED");
    assert_eq!(error.exit, 1);
    assert!(!error.retryable);
    assert!(error.message.contains(TREE), "{}", error.message);
    let details = detail_map(&error);
    assert_eq!(details["reason"], "checks_failed");
    assert_eq!(details["tree"], TREE);
    assert_eq!(details["target"], "main");
    assert_eq!(details["stage"], "before-land");
    assert_eq!(details["verdict"], "failed");
    assert_eq!(
        details["failed"],
        json!([{"name": "a", "state": "failed", "record": record_id(7)}])
    );
    assert_eq!(details["removed"], json!(["c"]));
    assert!(details.get("failed_omitted").is_none());
    let hint = error.hint.unwrap();
    assert_eq!(
        hint,
        format!("swarmops check status --tree {TREE} --target main")
    );
    assert_eq!(store.looks(), 1);
}

#[test]
fn pending_then_passed_waits_and_answers() {
    let store = Script::new(vec![pending(), pending(), pending(), passed()]);
    let clock = StepClock::new();
    let resp = wait(&store, req(60, 60), &clock).unwrap();
    assert_eq!(resp.verdict, CheckVerdict::Passed);
    assert_eq!(store.looks(), 4);
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(2); 3]);
}

#[test]
fn timeout_is_check_pending_timeout() {
    let store = Script::new(vec![pending()]);
    let clock = StepClock::new();
    let error = wait(&store, req(5, 60), &clock).unwrap_err();
    assert_eq!(error.code, "E_CHECK_PENDING");
    assert_eq!(error.exit, 4);
    assert!(error.retryable);
    let details = detail_map(&error);
    assert_eq!(details["reason"], "timeout");
    assert_eq!(details["tree"], TREE);
    assert_eq!(details["stage"], "before-land");
    assert_eq!(
        details["waiting"],
        json!([
            {"name": "a", "state": "pending"},
            {"name": "b", "state": "missing"},
        ])
    );
    assert_eq!(details["timeout_s"], 5);
    assert_eq!(details["stall_s"], 60);
    assert!(details.get("waiting_omitted").is_none());
    assert!(details.get("target").is_none());
    assert!(
        error
            .hint
            .unwrap()
            .starts_with("swarmops check wait --tree ")
    );
    // Never more than the timeout, the last sleep cut to the time left.
    assert_eq!(clock.total(), Duration::from_secs(5));
    assert_eq!(clock.sleeps().last(), Some(&Duration::from_secs(1)));
    assert_eq!(store.looks(), 4);
}

#[test]
fn timeout_zero_looks_once() {
    let store = Script::new(vec![pending()]);
    let clock = StepClock::new();
    let error = wait(&store, req(0, 60), &clock).unwrap_err();
    assert_eq!(error.code, "E_CHECK_PENDING");
    assert_eq!(detail_map(&error)["reason"], "timeout");
    assert_eq!(store.looks(), 1);
    assert_eq!(clock.sleeps(), Vec::<Duration>::new());
}

#[test]
fn stall_without_change_is_stalled() {
    let store = Script::new(vec![pending()]);
    let clock = StepClock::new();
    let error = wait(&store, req(3_600, 10), &clock).unwrap_err();
    assert_eq!(error.code, "E_CHECK_PENDING");
    assert_eq!(detail_map(&error)["reason"], "stalled");
    assert_eq!(detail_map(&error)["stall_s"], 10);
    assert_eq!(clock.total(), Duration::from_secs(10));
}

/// `pending()` with check `a`'s record changed to `n`.
fn pending_with_record(n: u8) -> CheckStatusResp {
    let mut resp = pending();
    resp.checks[0] = check("a", CheckStatusState::Pending, Some(n));
    resp
}

#[test]
fn a_new_record_restarts_the_stall() {
    // The record changes at the fourth look, elapsed 6 s: the stall counts from there.
    let store = Script::new(vec![
        pending(),
        pending(),
        pending(),
        pending_with_record(9),
    ]);
    let clock = StepClock::new();
    let error = wait(&store, req(3_600, 10), &clock).unwrap_err();
    assert_eq!(detail_map(&error)["reason"], "stalled");
    assert_eq!(clock.total(), Duration::from_secs(16));
}

#[test]
fn uncounted_change_restarts_the_stall() {
    let mut more = pending();
    more.checks[1].uncounted = 1;
    let store = Script::new(vec![pending(), pending(), pending(), more]);
    let clock = StepClock::new();
    let error = wait(&store, req(3_600, 10), &clock).unwrap_err();
    assert_eq!(detail_map(&error)["reason"], "stalled");
    assert_eq!(clock.total(), Duration::from_secs(16));
}

#[test]
fn timeout_is_tested_before_stall() {
    let store = Script::new(vec![pending()]);
    let clock = StepClock::new();
    let error = wait(&store, req(0, 0), &clock).unwrap_err();
    assert_eq!(detail_map(&error)["reason"], "timeout");
    // And a stall of 0 alone ends the first pending look.
    let store = Script::new(vec![pending()]);
    let clock = StepClock::new();
    let error = wait(&store, req(60, 0), &clock).unwrap_err();
    assert_eq!(detail_map(&error)["reason"], "stalled");
    assert_eq!(store.looks(), 1);
}

#[test]
fn listed_checks_are_capped_at_32() {
    let names: Vec<CheckStatusCheckOut> = (0..40)
        .map(|n| check(&format!("c{n:02}"), CheckStatusState::Failed, Some(1)))
        .collect();
    let store = Script::new(vec![rollup(CheckVerdict::Failed, names)]);
    let error = wait(&store, req(60, 60), &StepClock::new()).unwrap_err();
    let details = detail_map(&error);
    assert_eq!(details["failed"].as_array().unwrap().len(), 32);
    assert_eq!(details["failed_omitted"], 8);

    let waiting: Vec<CheckStatusCheckOut> = (0..40)
        .map(|n| check(&format!("c{n:02}"), CheckStatusState::Missing, None))
        .collect();
    let store = Script::new(vec![rollup(CheckVerdict::Pending, waiting)]);
    let error = wait(&store, req(0, 60), &StepClock::new()).unwrap_err();
    let details = detail_map(&error);
    assert_eq!(details["waiting"].as_array().unwrap().len(), 32);
    assert_eq!(details["waiting_omitted"], 8);
}

#[test]
fn bounds_are_refused() {
    for (timeout_s, stall_s, reason) in [(86_401, 60, "timeout_s"), (60, 86_401, "stall_s")] {
        let store = Script::new(vec![passed()]);
        let error = wait(&store, req(timeout_s, stall_s), &StepClock::new()).unwrap_err();
        assert_eq!(error.code, "E_INVALID_ARG", "{reason}");
        let details = detail_map(&error);
        assert_eq!(details["reason"], reason);
        assert_eq!(details["max"], 86_400);
        assert_eq!(store.looks(), 0, "{reason}: nothing was read");
    }
    // The bound itself is allowed.
    let store = Script::new(vec![passed()]);
    wait(&store, req(86_400, 86_400), &StepClock::new()).unwrap();
}

#[test]
fn the_look_is_the_requests_status() {
    let mut asked = req(60, 60);
    asked.target = Some("release/1".to_owned());
    asked.stage = Some(CheckStage::AfterLand);
    asked.checks = vec!["a".to_owned()];
    let store = Script::new(vec![passed()]);
    let resp = wait(&store, asked, &StepClock::new()).unwrap();
    assert!(resp.narrowed);
    let looks = store.asked.borrow();
    assert_eq!(looks.len(), 1);
    assert_eq!(looks[0].tree.as_deref(), Some(TREE));
    assert_eq!(looks[0].target.as_deref(), Some("release/1"));
    assert_eq!(looks[0].stage, Some(CheckStage::AfterLand));
    // Every look is of every required check: the request's names narrow only the answer.
    assert_eq!(looks[0].checks, Vec::<String>::new());
}

/// A roll-up of the two required checks `unit` and `lint`, in the given states, with `verdict`.
fn two(
    verdict: CheckVerdict,
    unit: CheckStatusState,
    lint: CheckStatusState,
    n: u8,
) -> CheckStatusResp {
    rollup(
        verdict,
        vec![check("unit", unit, Some(1)), check("lint", lint, Some(n))],
    )
}

#[test]
fn the_tree_is_resolved_once_at_the_first_look() {
    let mut asked = req(60, 60);
    asked.tree = None;
    asked.rev = Some(swarmops_api::Rev::new("main"));
    asked.target = Some("main".to_owned());
    asked.stage = Some(CheckStage::AfterLand);
    asked.checks = vec!["a".to_owned()];
    let store = Script::new(vec![pending(), pending(), passed()]);
    wait(&store, asked, &StepClock::new()).unwrap();
    let looks = store.asked.borrow();
    assert_eq!(looks.len(), 3);
    assert_eq!(looks[0].rev, Some(swarmops_api::Rev::new("main")));
    assert_eq!(looks[0].tree, None);
    for look in &looks[1..] {
        assert_eq!(look.rev, None);
        assert_eq!(look.git_commit, None);
        assert_eq!(look.tree.as_deref(), Some(TREE));
        assert_eq!(look.target.as_deref(), Some("main"));
        assert_eq!(look.stage, Some(CheckStage::AfterLand));
        assert_eq!(look.checks, Vec::<String>::new());
    }
}

#[test]
fn a_narrowed_wait_fails_for_a_check_it_did_not_name() {
    let mut asked = req(60, 60);
    asked.checks = vec!["unit".to_owned()];
    let failed = two(
        CheckVerdict::Failed,
        CheckStatusState::Passed,
        CheckStatusState::Failed,
        2,
    );
    let store = Script::new(vec![failed]);
    let error = wait(&store, asked, &StepClock::new()).unwrap_err();
    assert_eq!(error.code, "E_CHECK_FAILED");
    let details = detail_map(&error);
    assert_eq!(
        details["failed"],
        json!([{"name": "lint", "state": "failed", "record": record_id(2)}])
    );
    let hint = error.hint.unwrap();
    assert!(!hint.contains("--check"), "{hint}");
}

#[test]
fn a_narrowed_wait_does_not_stall_while_another_check_changes() {
    let mut asked = req(3_600, 4);
    asked.checks = vec!["unit".to_owned()];
    let busy = |n| {
        two(
            CheckVerdict::Pending,
            CheckStatusState::Passed,
            CheckStatusState::Pending,
            n,
        )
    };
    let done = two(
        CheckVerdict::Passed,
        CheckStatusState::Passed,
        CheckStatusState::Passed,
        9,
    );
    let store = Script::new(vec![
        busy(2),
        busy(3),
        busy(4),
        busy(5),
        busy(6),
        busy(7),
        done,
    ]);
    let resp = wait(&store, asked, &StepClock::new()).unwrap();
    assert_eq!(resp.verdict, CheckVerdict::Passed);
    assert!(resp.narrowed);
    assert_eq!(resp.checks.len(), 1);
    assert_eq!(resp.checks[0].name, "unit");
}

#[test]
fn a_narrowed_wait_waits_on_every_pending_check() {
    let mut asked = req(0, 60);
    asked.checks = vec!["unit".to_owned()];
    let store = Script::new(vec![two(
        CheckVerdict::Pending,
        CheckStatusState::Passed,
        CheckStatusState::Pending,
        2,
    )]);
    let error = wait(&store, asked, &StepClock::new()).unwrap_err();
    assert_eq!(
        detail_map(&error)["waiting"],
        json!([{"name": "lint", "state": "pending"}])
    );
}

#[test]
fn an_unknown_check_is_refused_as_check_status_refuses_it() {
    let mut asked = req(60, 60);
    asked.checks = vec!["ghost".to_owned()];
    let store = Script::new(vec![pending()]);
    let error = wait(&store, asked, &StepClock::new()).unwrap_err();
    assert_eq!(error.code, "E_INVALID_ARG");
    assert_eq!(detail_map(&error)["reason"], "no_such_check");
    assert_eq!(store.looks(), 1);
}

#[test]
fn a_wait_that_can_never_succeed_says_why() {
    let mut resp = pending();
    resp.uncounted_because = Some(swarmops_api::CheckUncountedOut::new(
        "no_access_file",
        "no access.toml",
    ));
    let store = Script::new(vec![resp.clone()]);
    let error = wait(&store, req(0, 60), &StepClock::new()).unwrap_err();
    assert_eq!(
        detail_map(&error)["uncounted_because"],
        json!({"reason": "no_access_file", "message": "no access.toml"})
    );
    let hint = error.hint.unwrap();
    assert!(hint.contains("no result counts: no_access_file"), "{hint}");
    // Without the reason, no such detail.
    let store = Script::new(vec![pending()]);
    let error = wait(&store, req(0, 60), &StepClock::new()).unwrap_err();
    assert!(detail_map(&error).get("uncounted_because").is_none());
}

/// A check the store's rules do not require: listed, never waited on.
fn listed(name: &str, state: CheckStatusState, record: Option<u8>) -> CheckStatusCheckOut {
    let mut out = check(name, state, record);
    out.required = false;
    out
}

#[test]
fn a_wait_on_a_target_with_rules_waits_only_on_the_required_checks() {
    // 1. A not-required check that is failed neither holds the wait nor fails it.
    let first = rollup(
        CheckVerdict::Pending,
        vec![
            check("a", CheckStatusState::Pending, Some(1)),
            listed("b", CheckStatusState::Failed, Some(2)),
        ],
    );
    let last = rollup(
        CheckVerdict::Passed,
        vec![
            check("a", CheckStatusState::Passed, Some(3)),
            listed("b", CheckStatusState::Failed, Some(2)),
        ],
    );
    let store = Script::new(vec![first.clone(), last.clone()]);
    let resp = wait(&store, req(60, 60), &StepClock::new()).unwrap();
    assert_eq!(resp, last);
    assert_eq!(store.looks(), 2);

    // 2. The lists of an answer that is not final name the required checks only.
    let store = Script::new(vec![first]);
    let error = wait(&store, req(0, 60), &StepClock::new()).unwrap_err();
    assert_eq!(
        detail_map(&error)["waiting"],
        json!([{"name": "a", "state": "pending"}])
    );
    let failed = rollup(
        CheckVerdict::Failed,
        vec![
            check("a", CheckStatusState::Failed, Some(1)),
            listed("b", CheckStatusState::Failed, Some(2)),
        ],
    );
    let error = wait(&Script::new(vec![failed]), req(60, 60), &StepClock::new()).unwrap_err();
    assert_eq!(
        detail_map(&error)["failed"],
        json!([{"name": "a", "state": "failed", "record": record_id(1)}])
    );

    // 3. A change in a check that is not required does not restart the stall.
    let busy = |n| {
        rollup(
            CheckVerdict::Pending,
            vec![
                check("a", CheckStatusState::Pending, Some(1)),
                listed("b", CheckStatusState::Pending, Some(n)),
            ],
        )
    };
    let store = Script::new(vec![busy(5), busy(6), busy(7), busy(8)]);
    let clock = StepClock::new();
    let error = wait(&store, req(3_600, 4), &clock).unwrap_err();
    assert_eq!(detail_map(&error)["reason"], "stalled");
    assert_eq!(clock.total(), Duration::from_secs(4));
}

#[test]
fn a_removed_check_that_is_not_required_neither_fails_nor_stalls_the_wait() {
    // 1. A failing roll-up lists the removed names that are required, and only those.
    let mut failed = rollup(
        CheckVerdict::Failed,
        vec![check("a", CheckStatusState::Failed, Some(1))],
    );
    failed.removed = vec!["c".to_owned(), "d".to_owned()];
    failed.removed_required = vec!["d".to_owned()];
    let error = wait(&Script::new(vec![failed]), req(60, 60), &StepClock::new()).unwrap_err();
    assert_eq!(detail_map(&error)["removed"], json!(["d"]));

    // 2. A removed name that is not required lists as nothing at all.
    let mut failed = rollup(
        CheckVerdict::Failed,
        vec![check("a", CheckStatusState::Failed, Some(1))],
    );
    failed.removed = vec!["c".to_owned()];
    let error = wait(&Script::new(vec![failed]), req(60, 60), &StepClock::new()).unwrap_err();
    assert_eq!(detail_map(&error)["removed"], json!([]));

    // 3. A change in the names removed that are not required does not restart the stall.
    let busy = |names: &[&str]| {
        let mut resp = pending();
        resp.removed = names.iter().map(|name| (*name).to_owned()).collect();
        resp
    };
    let store = Script::new(vec![
        busy(&[]),
        busy(&["x"]),
        busy(&["x", "y"]),
        busy(&["y"]),
    ]);
    let clock = StepClock::new();
    let error = wait(&store, req(3_600, 4), &clock).unwrap_err();
    assert_eq!(detail_map(&error)["reason"], "stalled");
    assert_eq!(clock.total(), Duration::from_secs(4));
}

#[test]
fn a_required_name_no_check_file_defines_says_it_cannot_be_recorded() {
    let said = "ext is defined in no check file; results for it cannot be recorded yet";
    let mut ext = check("ext", CheckStatusState::Missing, None);
    ext.outside = true;
    ext.note = Some(said.to_owned());
    let resp = rollup(CheckVerdict::Pending, vec![ext]);
    let error = wait(&Script::new(vec![resp]), req(5, 60), &StepClock::new()).unwrap_err();
    assert_eq!(error.code, "E_CHECK_PENDING");
    assert_eq!(
        detail_map(&error)["waiting"],
        json!([{"name": "ext", "state": "missing", "note": said}])
    );
    let hint = error.hint.unwrap();
    assert!(hint.contains(said), "{hint}");
}
