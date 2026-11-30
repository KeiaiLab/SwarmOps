//! `LocalOps`'s landing queue (the M22 core design §6): `queue_enqueue`, `queue_status` and
//! `queue_withdraw` over a local store, and the runner's `QueueDriver` that lands an entry.
//!
//! Every test owns a fresh store in a temp dir of its own, the feature `queue` enabled with the
//! test hooks' `supported_for_tests` (the store's build does not support it yet).

use camino::Utf8PathBuf;
use swarmops_api::{
    ChangeInput, ChangeOp, CommitReq, ContentInput, ErrorCode, Identity, ModeInput, OpError,
    OpLogReq, QueueEnqueueReq, QueueEntryState, QueuePublishReq, QueuePublishStatus, QueueRoundReq,
    QueueStatusReq, QueueVerdictReq, QueueWithdrawReq, RemovalReason, StoreOps, VerdictState,
};
use swarmops_ops::LocalOps;
use swarmops_store::{Guard, supported_for_tests};
use swarmops_ws::QueueDriver;
use tempfile::TempDir;

/// The target every test queues on.
const MAIN: &str = "main";

/// The check a verdict names.
const CHECK: &str = "true";

/// Who enqueues and withdraws.
fn who() -> Identity {
    Identity::parse("test/queue").expect("an identity")
}

/// A store of `format` whose `main` names a changeset holding `f.txt`: the store, its temp
/// dir, and that changeset.
fn store(format: u32) -> (TempDir, LocalOps, String) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let (ops, _) = LocalOps::init_as(&root, "queue", Some(format)).expect("init");
    let base = commit(&ops, None, "f.txt", Some(MAIN));
    (dir, ops, base)
}

/// Commits `name` on `parent` (on `main` when none), moving `advance` if given: its changeset.
fn commit(ops: &LocalOps, parent: Option<&str>, name: &str, advance: Option<&str>) -> String {
    let mut change = ChangeInput::new(name.to_owned(), ChangeOp::Put);
    change.content = Some(ContentInput::Inline(format!("{name}\n")));
    change.mode = Some(ModeInput::File);
    let mut req = CommitReq::new(vec![change], format!("add {name}"));
    req.parent = parent.map(Into::into);
    req.advance = advance.map(str::to_owned);
    ops.commit(&who(), req).expect("commit").changeset
}

/// The enqueue of `head` onto `main` with `key`.
fn enqueue_req(head: &str, key: Option<&str>) -> QueueEnqueueReq {
    let mut req = QueueEnqueueReq::new(MAIN, head);
    req.key = key.map(str::to_owned);
    req
}

/// The newest operation's number.
fn newest_op(ops: &LocalOps) -> u64 {
    let page = ops.op_log(OpLogReq::default()).expect("op log");
    page.ops[0].op
}

/// `err`'s code and `details.reason`.
fn refusal(err: &OpError) -> (&str, Option<&str>) {
    let reason = err.details.get("reason").and_then(|reason| reason.as_str());
    (err.code.as_str(), reason)
}

/// Lands entry `id`, alone in `main`'s queue on `base`, through the runner's driver: a round
/// recording its candidate, a passed verdict, a round that finds it, and the publish. Its
/// candidate.
fn land(ops: &LocalOps, base: &str, id: &str) -> String {
    let mut probe = QueueRoundReq::new(MAIN);
    probe.probes = vec![1];
    let round = ops.plan_round(probe).expect("a round with a probe");
    assert_eq!(round.head.as_deref(), Some(base), "built on main");
    assert_eq!(round.items.len(), 1, "one link: {round:?}");
    let link = round.items[0].clone();
    let verdict = QueueVerdictReq::new(MAIN, id, &link.tree, VerdictState::Passed, CHECK);
    ops.record_verdict(verdict).expect("verdict");
    let decided = ops.plan_round(QueueRoundReq::new(MAIN)).expect("a round");
    assert_eq!(
        decided.items[0].candidate, link.candidate,
        "the same chain again"
    );
    assert_eq!(
        decided.items[0].verdict,
        Some(VerdictState::Passed),
        "its verdict"
    );
    let mut publish = QueuePublishReq::new(MAIN, base);
    publish.tip = Some(link.candidate.clone());
    publish.landed = vec![id.to_owned()];
    let published = ops.publish(publish).expect("publish");
    assert_eq!(
        published.status,
        QueuePublishStatus::Published,
        "{published:?}"
    );
    assert_eq!(
        published.head.as_deref(),
        Some(link.candidate.as_str()),
        "main moved"
    );
    link.candidate
}

/// K11: enqueue, status and withdraw round-trip on a FORMAT 3 store; on a FORMAT 2 store an
/// enqueue is `E_FORMAT_REQUIRED`; a head the target names is `E_NOTHING_TO_LAND`; a withdraw
/// of a landed entry is `E_INVALID_ARG` `already_landed` and writes nothing.
#[test]
fn local_queue_ops_round_trip() {
    let _queue: Guard = supported_for_tests(&["queue"]);
    let (_dir, ops, base) = store(3);
    let a = commit(&ops, Some(&base), "a.txt", None);

    // 1. An enqueue: a new waiting entry, first in line, from the merge base.
    let first = (ops.queue_enqueue(&who(), enqueue_req(&a, Some("k")))).expect("enqueue");
    assert!(!first.replayed, "a new key makes a new entry");
    let entry = first.entry;
    assert_eq!(
        (
            entry.state,
            entry.position,
            entry.head.as_str(),
            entry.base.as_str()
        ),
        (QueueEntryState::Waiting, Some(1), a.as_str(), base.as_str()),
        "the entry as enqueued"
    );
    assert_eq!(entry.key.as_deref(), Some("k"), "the entry keeps its key");

    // 2. The status lists it, by target and by id; the same key answers it again.
    let mut by_target = QueueStatusReq::new();
    by_target.target = Some(MAIN.to_owned());
    let listed = ops.queue_status(by_target.clone()).expect("status");
    assert_eq!(listed.entries, vec![entry.clone()], "status of main");
    let mut by_id = QueueStatusReq::new();
    by_id.entry = Some(entry.id.clone());
    let one = ops.queue_status(by_id).expect("status of the entry");
    assert_eq!(one.entries, vec![entry.clone()], "status of the entry");
    let again = (ops.queue_enqueue(&who(), enqueue_req(&a, Some("k")))).expect("replay");
    assert!(again.replayed, "the same key replays");
    assert_eq!(again.entry.id, entry.id, "the same key answers its entry");

    // 3. A head the target names already has nothing to land.
    let err = (ops.queue_enqueue(&who(), enqueue_req(&base, None))).unwrap_err();
    assert_eq!(err.code, ErrorCode::NothingToLand.as_str(), "{err:?}");

    // 4. A withdraw removes it, reason withdrawn.
    let withdrawn =
        (ops.queue_withdraw(&who(), QueueWithdrawReq::new(&entry.id))).expect("withdraw");
    assert_eq!(
        (withdrawn.state, withdrawn.removal, withdrawn.position),
        (
            QueueEntryState::Removed,
            Some(RemovalReason::Withdrawn),
            None
        ),
        "the withdrawn entry"
    );
    let listed = ops.queue_status(by_target.clone()).expect("status");
    assert_eq!(listed.entries, vec![withdrawn], "status after the withdraw");

    // 5. Another entry landed through the runner's driver: a candidate, its verdict, a publish.
    let b = commit(&ops, Some(&base), "b.txt", None);
    let landing = (ops.queue_enqueue(&who(), enqueue_req(&b, None))).expect("enqueue b");
    let id = landing.entry.id;
    let candidate = land(&ops, &base, &id);
    let mut by_id = QueueStatusReq::new();
    by_id.entry = Some(id.clone());
    let landed = ops.queue_status(by_id).expect("status of b").entries;
    assert_eq!(landed.len(), 1, "{landed:?}");
    assert_eq!(
        (landed[0].state, landed[0].landed.as_deref()),
        (QueueEntryState::Landed, Some(candidate.as_str())),
        "b landed as its candidate"
    );

    // 6. A withdraw of the landed entry is refused, and records nothing.
    let before = newest_op(&ops);
    let err = (ops.queue_withdraw(&who(), QueueWithdrawReq::new(&id))).unwrap_err();
    assert_eq!(
        refusal(&err),
        (ErrorCode::InvalidArg.as_str(), Some("already_landed")),
        "{err:?}"
    );
    assert_eq!(
        newest_op(&ops),
        before,
        "the refused withdraw wrote nothing"
    );

    // 7. A FORMAT 2 store has no queue.
    let (_old_dir, old, old_base) = store(2);
    let c = commit(&old, Some(&old_base), "c.txt", None);
    let err = (old.queue_enqueue(&who(), enqueue_req(&c, None))).unwrap_err();
    assert_eq!(err.code, ErrorCode::FormatRequired.as_str(), "{err:?}");
}

/// M7-C2: onto a target `rules.toml` marks, the runner's publish judges the tip's tree, which
/// the exact publish would make the target's, on the results recorded for it: a passed verdict
/// of the queue's own is no recorded result, so the publish is `E_CHECK_PENDING`, and nothing is
/// written: `main` stays, the entry stays open.
#[test]
fn queue_publish_is_judged() {
    let _queue: Guard = supported_for_tests(&["queue"]);
    let (dir, ops, base) = store(3);
    let b = commit(&ops, Some(&base), "b.txt", None);
    let id = (ops.queue_enqueue(&who(), enqueue_req(&b, None)))
        .expect("enqueue b")
        .entry
        .id;
    let mut probe = QueueRoundReq::new(MAIN);
    probe.probes = vec![1];
    let link = ops.plan_round(probe).expect("a round").items[0].clone();
    let verdict = QueueVerdictReq::new(MAIN, &id, &link.tree, VerdictState::Passed, CHECK);
    ops.record_verdict(verdict).expect("verdict");

    // The rules mark main, requiring `tests`; the recorder would be granted.
    let root = dir.path().join("store");
    let rules = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";
    std::fs::write(root.join("rules.toml"), rules).expect("write rules.toml");
    swarmops_testkit::store::grant_checks(&root, who().agent());

    let before = newest_op(&ops);
    let mut publish = QueuePublishReq::new(MAIN, &base);
    publish.tip = Some(link.candidate.clone());
    publish.landed = vec![id.clone()];
    let err = ops.publish(publish).unwrap_err();
    assert_eq!(
        refusal(&err),
        (ErrorCode::CheckPending.as_str(), Some("checks_pending")),
        "{err:?}"
    );
    assert_eq!(err.details["tree"], link.tree.as_str(), "{err:?}");
    assert_eq!(newest_op(&ops), before, "nothing written");
    let main = ops
        .show(swarmops_api::ShowReq::new(MAIN))
        .expect("show main");
    assert_eq!(main.id, base, "main unmoved");
    let mut by_id = QueueStatusReq::new();
    by_id.entry = Some(id);
    let entry = ops.queue_status(by_id).expect("status").entries;
    assert_ne!(entry[0].state, QueueEntryState::Landed, "{entry:?}");
}

/// Commits `path` holding `text` on `parent`, moving `advance` if given: its changeset.
fn commit_text(ops: &LocalOps, parent: &str, path: &str, text: &str, advance: bool) -> String {
    let mut change = ChangeInput::new(path.to_owned(), ChangeOp::Put);
    change.content = Some(ContentInput::Inline(text.to_owned()));
    change.mode = Some(ModeInput::File);
    let mut req = CommitReq::new(vec![change], format!("put {path}"));
    req.parent = Some(parent.into());
    req.advance = advance.then(|| MAIN.to_owned());
    ops.commit(&who(), req).expect("commit").changeset
}

/// M22-C3: the runner's judgement of a tree is the landing gate's, each answer mapped: a pass,
/// a missing result, a failure and a time-out of the required check `tests`, a change to its
/// definition (which cannot land), a refusal no result can lift (the run's error), and a target
/// the rules no longer mark (pending). Results are recorded and judged at the same clock.
#[test]
fn queue_driver_judge_maps_the_gate() {
    use swarmops_api::{CheckRecordReq, CheckRecordState, ShowReq};
    use swarmops_ws::Judged;

    // 1. `main` defines `tests`; the rules mark it, requiring `tests`; the recorder granted.
    let _queue: Guard = supported_for_tests(&["queue"]);
    let (dir, ops, base) = store(3);
    let checks = "version = 1\n[check.tests]\nargv = [\"true\"]\n";
    let head = commit_text(&ops, &base, ".swarmops/checks.toml", checks, true);
    let root = dir.path().join("store");
    let rules = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";
    std::fs::write(root.join("rules.toml"), rules).expect("write rules.toml");
    swarmops_testkit::store::grant_checks(&root, who().agent());

    // 2. Five changes on the head, the first four with a result each but the fourth.
    let tree = |rev: &str| ops.show(ShowReq::new(rev)).expect("show").root;
    let record = |rev: &str, state| {
        let req = CheckRecordReq::new(rev, "tests", state, "summary");
        ops.check_record(&who(), req).expect("record");
    };
    let mut trees = Vec::new();
    for (path, state) in [
        ("a.txt", Some(CheckRecordState::Passed)),
        ("b.txt", Some(CheckRecordState::Failed)),
        ("c.txt", Some(CheckRecordState::TimedOut)),
        ("d.txt", None),
    ] {
        let change = commit_text(&ops, &head, path, "x\n", false);
        if let Some(state) = state {
            record(&change, state);
        }
        trees.push(tree(&change));
    }
    let redefined = "version = 1\n[check.tests]\nargv = [\"false\"]\n";
    let change = commit_text(&ops, &head, ".swarmops/checks.toml", redefined, false);
    trees.push(tree(&change));

    // 3. Each answer, in order.
    let judged = ops.judge(MAIN, &head, &trees).expect("judged");
    let failing = |judged: &Judged| match judged {
        Judged::Failed {
            check,
            state,
            message,
        } => {
            assert!(!message.is_empty(), "{judged:?}");
            Some((check.clone(), *state))
        }
        _ => None,
    };
    assert_eq!(judged[0], Judged::Passed);
    let tests = "tests".to_owned();
    assert_eq!(
        failing(&judged[1]),
        Some((tests.clone(), VerdictState::Failed))
    );
    assert_eq!(
        failing(&judged[2]),
        Some((tests.clone(), VerdictState::TimedOut))
    );
    assert_eq!(judged[3], Judged::Pending);
    assert_eq!(failing(&judged[4]), Some((tests, VerdictState::Failed)));

    // 4. No grant: no result can count, and the call fails with the gate's refusal.
    std::fs::remove_file(root.join("access.toml")).expect("remove access.toml");
    let err = ops.judge(MAIN, &head, &trees[..1]).unwrap_err();
    assert_eq!(
        refusal(&err),
        (ErrorCode::PolicyDenied.as_str(), Some("results_uncounted")),
        "{err:?}"
    );

    // 5. A file that does not read refuses; no rule is pending, never a pass.
    std::fs::write(root.join("rules.toml"), "version = 2\n").expect("write rules.toml");
    let err = ops.judge(MAIN, &head, &trees[..1]).unwrap_err();
    assert_eq!(
        refusal(&err),
        (ErrorCode::PolicyDenied.as_str(), Some("rules_file_invalid")),
        "{err:?}"
    );
    std::fs::remove_file(root.join("rules.toml")).expect("remove rules.toml");
    let judged = ops.judge(MAIN, &head, &trees[..1]).expect("judged");
    assert_eq!(judged, [Judged::Pending]);
}

/// M7-C2: a `rules.toml` this build does not read refuses the publish with a tip, whatever the
/// target: never read as no rules. Nothing is written; `main` stays.
#[test]
fn queue_publish_with_invalid_rules_is_refused() {
    let _queue: Guard = supported_for_tests(&["queue"]);
    let (dir, ops, base) = store(3);
    let b = commit(&ops, Some(&base), "b.txt", None);
    let id = (ops.queue_enqueue(&who(), enqueue_req(&b, None)))
        .expect("enqueue b")
        .entry
        .id;
    let mut probe = QueueRoundReq::new(MAIN);
    probe.probes = vec![1];
    let link = ops.plan_round(probe).expect("a round").items[0].clone();
    let verdict = QueueVerdictReq::new(MAIN, &id, &link.tree, VerdictState::Passed, CHECK);
    ops.record_verdict(verdict).expect("verdict");
    let root = dir.path().join("store");
    std::fs::write(root.join("rules.toml"), "version = 2\n").expect("write rules.toml");

    let before = newest_op(&ops);
    let mut publish = QueuePublishReq::new(MAIN, &base);
    publish.tip = Some(link.candidate.clone());
    publish.landed = vec![id];
    let err = ops.publish(publish).unwrap_err();
    assert_eq!(
        refusal(&err),
        (ErrorCode::PolicyDenied.as_str(), Some("rules_file_invalid")),
        "{err:?}"
    );
    assert_eq!(newest_op(&ops), before, "nothing written");
    let main = ops
        .show(swarmops_api::ShowReq::new(MAIN))
        .expect("show main");
    assert_eq!(main.id, base, "main unmoved");
}
