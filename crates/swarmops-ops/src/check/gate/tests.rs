//! The landing gate's judgements, each through [`LandGate::judge_at`] at a time the test gives, on
//! a store of its own whose records were made at that time too ([`record_at`]).

use std::cell::Cell;

use camino::Utf8PathBuf;
use serde_json::{Value, json};
use swarmops_api::{
    ChangeInput, ChangeOp, CheckRecordReq, CheckRecordResp, CheckRecordState, CheckStage,
    CheckStatusResp, CheckVerdict, CommitReq, ContentInput, ErrorCode, Identity, ModeInput,
    OpError, ShowReq, StoreOps,
};
use swarmops_core::{ChangesetId, ObjectId, TreeId};
use swarmops_repo::land::{Gated, Seal};
use swarmops_repo::{CasResult, LandRequest, RepoError};
use swarmops_testkit::store::grant_checks;
use tempfile::TempDir;

use super::{Judgement, LandGate, checks_required, judgement};
use crate::LocalOps;
use crate::check::record::{record_at, tree_id};
use crate::local::now_secs;

/// The time every record is made and every judgement given at.
const NOW: i64 = 1_760_000_000;

/// The check file of `main`: `tests` (a pass counts for an hour) and `lint`.
const CHECKS: &str = "version = 1\n\
    [check.tests]\nargv = [\"true\"]\nmax_age_s = 3600\n\
    [check.lint]\nargv = [\"true\"]\n";

/// The rules that mark `main`, requiring `tests`.
const MARK_MAIN: &str = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";

/// A store of the test's own.
struct Store {
    _dir: TempDir,
    ops: LocalOps,
    root: Utf8PathBuf,
}

impl Store {
    /// Writes `text` as the store's `rules.toml`.
    fn rules(&self, text: &str) {
        std::fs::write(self.root.join("rules.toml"), text).expect("write rules.toml");
    }

    /// The tree `rev` names.
    fn tree(&self, rev: &str) -> TreeId {
        let shown = self.ops.show(ShowReq::new(rev)).expect("show");
        tree_id(&shown.root).expect("a tree id")
    }

    /// A changeset on `main` (not published) whose check file is `checks`; its id.
    fn change(&self, checks: &str) -> String {
        let main = self.ops.show(ShowReq::new("main")).expect("show main").id;
        let mut req = CommitReq::new(
            vec![put(".swarmops/checks.toml", checks)],
            "change".to_owned(),
        );
        req.parent = Some(main.into());
        self.ops.commit(&who(), req).expect("commit").changeset
    }

    /// A changeset on `main` (not published) that adds `path`; its id.
    fn add(&self, path: &str) -> String {
        let main = self.ops.show(ShowReq::new("main")).expect("show main").id;
        let mut req = CommitReq::new(vec![put(path, "x\n")], format!("add {path}"));
        req.parent = Some(main.into());
        self.ops.commit(&who(), req).expect("commit").changeset
    }

    /// A result `state` for `check` on `rev`, recorded at `at`.
    fn record(&self, rev: &str, check: &str, state: CheckRecordState, at: i64) -> CheckRecordResp {
        let req = CheckRecordReq::new(rev, check, state, "summary");
        record_at(&self.ops, &who(), req, at).expect("record")
    }

    /// The gate's judgement of `tree` for `main`, at [`NOW`].
    fn judge(&self, tree: TreeId) -> Judgement {
        LandGate::new(&self.ops)
            .judge_at("main", tree, None, NOW)
            .expect("a judgement")
    }
}

/// The changeset whose full id is `hex`.
fn changeset(hex: &str) -> ChangesetId {
    ChangesetId::new(ObjectId::from_hex(hex).expect("a full id"))
}

/// Who records, and is granted every check.
fn who() -> Identity {
    Identity::parse("test/check").expect("an identity")
}

/// A change that puts `text` at `path`.
fn put(path: &str, text: &str) -> ChangeInput {
    let mut change = ChangeInput::new(path.to_owned(), ChangeOp::Put);
    change.content = Some(ContentInput::Inline(text.to_owned()));
    change.mode = Some(ModeInput::File);
    change
}

/// A store whose `main` holds [`CHECKS`], whose access file grants [`who`] every check, and whose
/// `rules.toml` is `rules` when given.
fn store(rules: Option<&str>) -> Store {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
    let (ops, _) = LocalOps::init_as(&root, "gate", Some(3)).expect("init");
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
    let store = Store {
        _dir: dir,
        ops,
        root,
    };
    if let Some(rules) = rules {
        store.rules(rules);
    }
    store
}

/// The error `judgement` holds, which must be of `kind` (`pending`, `failed`, `refused`); the data
/// a failure or a refusal carries beside it must be what the error's details say.
#[track_caller]
fn error_of(judgement: Judgement, kind: &str) -> OpError {
    match (kind, judgement) {
        ("pending", Judgement::Pending(e)) => e,
        ("failed", Judgement::Failed(failure)) => {
            let e = failure.error;
            let listed: Vec<Value> = (e.details["failed"].as_array().expect("a list").iter())
                .map(|one| json!([one["name"], one["state"]]))
                .collect();
            let carried: Vec<Value> = (failure.failed.iter())
                .map(|(name, state)| json!([name, state]))
                .collect();
            assert_eq!(carried[..listed.len()], listed[..], "{e:?}");
            assert_eq!(e.details["removed"], json!(failure.removed), "{e:?}");
            e
        }
        ("refused", Judgement::Refused(refusal)) => {
            let e = refusal.error;
            assert_eq!(e.details["reason"], refusal.reason, "{e:?}");
            if refusal.reason == "definition_changed" {
                assert_eq!(e.details["checks"], json!(refusal.changed), "{e:?}");
            } else {
                assert!(refusal.changed.is_empty(), "{e:?}");
            }
            e
        }
        (_, other) => panic!("not {kind}: {other:?}"),
    }
}

/// `e` is `code` with `details.reason` `reason`.
#[track_caller]
fn assert_refusal(e: &OpError, code: ErrorCode, reason: &str) {
    assert_eq!(e.code, code.as_str(), "{e:?}");
    assert_eq!(e.details["reason"], reason, "{e:?}");
}

#[test]
fn unmarked_target_passes_with_nothing_admitted() {
    // 1. No rules file: nothing marks main.
    let s = store(None);
    let tree = s.tree("main");
    let gate = LandGate::new(&s.ops);
    assert!(gate.rule("main").unwrap().is_none());
    gate.closed("main", "ref_set").expect("not closed");
    assert!(gate.seal_fn("main", None).unwrap().is_none());
    match s.judge(tree) {
        Judgement::Passed(admitted) => assert_eq!(admitted.len(), 0, "{admitted:?}"),
        other => panic!("not passed: {other:?}"),
    }

    // 2. A rules file that marks another ref only.
    s.rules("version = 1\n[[target]]\nref = [\"release/*\"]\nrequire = [\"tests\"]\n");
    let gate = LandGate::new(&s.ops);
    assert!(gate.rule("main").unwrap().is_none());
    assert!(gate.rule("release/1").unwrap().is_some());
    gate.closed("main", "ref_set").expect("not closed");
    match s.judge(tree) {
        Judgement::Passed(admitted) => assert_eq!(admitted.len(), 0, "{admitted:?}"),
        other => panic!("not passed: {other:?}"),
    }
}

#[test]
fn passed_names_each_required_record() {
    let s = store(Some(
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\", \"lint\"]\n",
    ));
    let tree = s.tree("main");
    let tests = s.record("main", "tests", CheckRecordState::Passed, NOW - 10);
    let lint = s.record("main", "lint", CheckRecordState::Passed, NOW - 5);

    let Judgement::Passed(admitted) = s.judge(tree) else {
        panic!("not passed");
    };
    let names: Vec<&str> = admitted.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["lint", "tests"]);
    for (out, recorded) in admitted.iter().zip([&lint, &tests]) {
        assert_eq!(out.record, recorded.record, "{out:?}");
        assert_eq!(out.recorded_by, "test/check");
        assert_eq!(out.tree, tree.to_string());
        assert_eq!(out.origin, "local");
        assert_eq!(out.stage, "before-land");
    }
}

#[test]
fn missing_is_pending_with_waiting() {
    let s = store(Some(MARK_MAIN));
    let tree = s.tree("main");
    let e = error_of(s.judge(tree), "pending");
    assert_refusal(&e, ErrorCode::CheckPending, "checks_pending");
    assert_eq!(
        e.message,
        format!("the required checks of {tree} for main have no final passing result yet")
    );
    assert_eq!(e.details["ref"], "main");
    assert_eq!(e.details["tree"], tree.to_string());
    assert_eq!(e.details["stage"], "before-land");
    assert_eq!(
        e.details["waiting"],
        json!([{"name": "tests", "state": "missing"}])
    );
    assert!(e.details.get("waiting_omitted").is_none(), "{e:?}");
    assert!(e.hint.is_some(), "{e:?}");
}

#[test]
fn pending_record_is_pending() {
    let s = store(Some(MARK_MAIN));
    let tree = s.tree("main");
    s.record("main", "tests", CheckRecordState::Pending, NOW - 10);
    let e = error_of(s.judge(tree), "pending");
    assert_eq!(
        e.details["waiting"],
        json!([{"name": "tests", "state": "pending"}])
    );
}

#[test]
fn expired_is_pending() {
    let s = store(Some(MARK_MAIN));
    let tree = s.tree("main");
    // Passed two hours ago; a pass of `tests` counts for one.
    s.record("main", "tests", CheckRecordState::Passed, NOW - 7_200);
    let e = error_of(s.judge(tree), "pending");
    assert_eq!(
        e.details["waiting"],
        json!([{"name": "tests", "state": "expired"}])
    );
}

#[test]
fn failed_is_check_failed() {
    let s = store(Some(MARK_MAIN));
    let tree = s.tree("main");
    let failed = s.record("main", "tests", CheckRecordState::Failed, NOW - 10);
    let e = error_of(s.judge(tree), "failed");
    assert_refusal(&e, ErrorCode::CheckFailed, "checks_failed");
    assert_eq!(
        e.message,
        format!("the required checks of {tree} for main failed")
    );
    assert_eq!(e.details["ref"], "main");
    assert_eq!(e.details["tree"], tree.to_string());
    assert_eq!(e.details["stage"], "before-land");
    assert_eq!(
        e.details["failed"],
        json!([{"name": "tests", "state": "failed", "record": failed.record}])
    );
    assert_eq!(e.details["removed"], json!([]));
    assert_eq!(
        e.hint.as_deref(),
        Some(
            format!("swarmops check status --tree {tree} --target main --stage before-land")
                .as_str()
        )
    );
}

/// The hint's line names the rule's stage, so that it shows the roll-up the land was judged by.
#[test]
fn the_hint_names_the_rules_stage() {
    let rules = "version = 1\n[[target]]\nref = [\"main\"]\nstage = \"after-land\"\n\
                 require = [\"tests\"]\n";
    let s = store(Some(rules));
    let tree = s.tree("main");
    let e = error_of(s.judge(tree), "pending");
    assert_eq!(e.details["stage"], "after-land");
    let hint = e.hint.expect("a hint");
    let line = format!("swarmops check status --tree {tree} --target main --stage after-land");
    assert!(hint.contains(&line), "{hint}");
}

#[test]
fn required_removed_is_check_failed() {
    let s = store(Some(MARK_MAIN));
    // The change's check file no longer defines `tests`, which main's does and the rules require.
    let change = s.change("version = 1\n[check.lint]\nargv = [\"true\"]\n");
    let tree = s.tree(&change);
    let e = error_of(s.judge(tree), "failed");
    assert_refusal(&e, ErrorCode::CheckFailed, "checks_failed");
    assert_eq!(e.details["removed"], json!(["tests"]));
    assert_eq!(e.details["failed"], json!([]));
}

#[test]
fn uncounted_is_refused_not_pending() {
    let s = store(Some(MARK_MAIN));
    let tree = s.tree("main");
    s.record("main", "tests", CheckRecordState::Passed, NOW - 10);
    std::fs::remove_file(s.root.join("access.toml")).expect("remove access.toml");
    let e = error_of(s.judge(tree), "refused");
    assert_refusal(&e, ErrorCode::PolicyDenied, "results_uncounted");
    assert_eq!(e.details["because"], "no_access_file");
    assert_eq!(e.details["ref"], "main");
    assert_eq!(
        e.hint.as_deref(),
        Some("the operator writes access.toml with a check grant for the recorders")
    );
}

#[test]
fn definition_changed_refused_by_default() {
    // 1. A change to the required check's definition, whose own result passed.
    let s = store(Some(MARK_MAIN));
    let changed = CHECKS.replace(
        "argv = [\"true\"]\nmax_age_s",
        "argv = [\"true\", \"x\"]\nmax_age_s",
    );
    let change = s.change(&changed);
    let tree = s.tree(&change);
    s.record(&change, "tests", CheckRecordState::Passed, NOW - 10);
    let e = error_of(s.judge(tree), "refused");
    assert_refusal(&e, ErrorCode::PolicyDenied, "definition_changed");
    assert_eq!(e.details["checks"], json!(["tests"]));
    assert_eq!(e.details["ref"], "main");
    assert_eq!(e.details["tree"], tree.to_string());

    // 2. A required check the change defines itself, which main's file does not: no baseline
    //    on the target, so it counts as a changed definition too.
    s.rules("version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"docs\"]\n");
    let introduced = s.change(&format!("{CHECKS}[check.docs]\nargv = [\"true\"]\n"));
    let tree = s.tree(&introduced);
    s.record(&introduced, "docs", CheckRecordState::Passed, NOW - 10);
    let e = error_of(s.judge(tree), "refused");
    assert_refusal(&e, ErrorCode::PolicyDenied, "definition_changed");
    assert_eq!(e.details["checks"], json!(["docs"]));
    assert!(e.details["note"].as_str().is_some(), "{e:?}");
}

#[test]
fn definition_changed_allowed_when_set() {
    let s = store(Some(
        "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n\
         definition_change = \"allow\"\n",
    ));
    let changed = CHECKS.replace(
        "argv = [\"true\"]\nmax_age_s",
        "argv = [\"true\", \"x\"]\nmax_age_s",
    );
    let change = s.change(&changed);
    let tree = s.tree(&change);
    let tests = s.record(&change, "tests", CheckRecordState::Passed, NOW - 10);
    let Judgement::Passed(admitted) = s.judge(tree) else {
        panic!("not passed");
    };
    assert_eq!(admitted.len(), 1);
    assert_eq!(admitted[0].record, tests.record);
}

#[test]
fn invalid_rules_refuse_any_target() {
    // 1. A file this build does not read: every question refuses, whatever the ref.
    let s = store(Some("version = 2\n"));
    let tree = s.tree("main");
    let gate = LandGate::new(&s.ops);
    let refused = |e: OpError| assert_refusal(&e, ErrorCode::PolicyDenied, "rules_file_invalid");
    refused(gate.rule("main").unwrap_err());
    refused(gate.closed("release/x", "ref_set").unwrap_err());
    refused(gate.judge_at("other", tree, None, NOW).unwrap_err());
    refused(gate.seal_fn("main", None).err().expect("refused"));

    // 2. A path there that does not read as a file: the store's refusal, never no rule.
    std::fs::remove_file(s.root.join("rules.toml")).unwrap();
    std::fs::create_dir(s.root.join("rules.toml")).unwrap();
    let gate = LandGate::new(&s.ops);
    let e = gate.closed("main", "ref_set").unwrap_err();
    assert!(e.details.get("store_file").is_some(), "{e:?}");
    assert!(gate.judge_at("main", tree, None, NOW).is_err());
}

#[test]
fn identity_seal_keeps_the_changeset_id() {
    let s = store(Some(MARK_MAIN));
    let head = s.ops.show(ShowReq::new("main")).expect("show").id;
    let id = changeset(&head);
    let read = s.ops.repo.snapshot().expect("a snapshot");
    let unsigned = read.changeset(id).expect("read").expect("there").changeset;
    drop(read);
    let gate = LandGate::at(&s.ops, NOW);

    // 1. Nothing recorded: the seal refuses with the judgement's error, and signs nothing.
    let signed = Cell::new(0);
    let signing = |u: &swarmops_core::Changeset| {
        signed.set(signed.get() + 1);
        Ok(Seal::new(
            u.message.clone(),
            u.extra_headers.clone(),
            Vec::new(),
        ))
    };
    let mut seal = gate
        .seal_fn("main", Some(Box::new(signing)))
        .unwrap()
        .expect("main is marked");
    let refused = seal(&unsigned).expect_err("refused");
    let e = refused
        .0
        .downcast::<OpError>()
        .expect("an operations error");
    assert_eq!(e.code, ErrorCode::CheckPending.as_str(), "{e:?}");
    assert_eq!(signed.get(), 0);
    assert_eq!(gate.admitted().len(), 0);

    // 2. A pass for its tree: the signing seal is asked once, after the judgement.
    let tests = s.record("main", "tests", CheckRecordState::Passed, NOW - 10);
    seal(&unsigned).expect("admitted");
    assert_eq!(signed.get(), 1);
    drop(seal);
    let admitted = gate.admitted();
    assert_eq!(admitted.len(), 1);
    assert_eq!(admitted[0].record, tests.record);

    // 3. Without a signing seal, the identity seal: the same changeset, the same id.
    let mut seal = gate.seal_fn("main", None).unwrap().expect("main is marked");
    let sealed = seal(&unsigned)
        .expect("admitted")
        .apply(&unsigned)
        .expect("apply");
    assert_eq!(sealed.id().unwrap(), unsigned.id().unwrap());
    assert_eq!(sealed.id().unwrap(), id);
}

/// The tree judged is the tree landed: main moves after an attempt's judgement and before its
/// publish, so the attempt does not publish, and the next one merges onto the moved head and is
/// judged again, on the merged tree, which has no result. Nothing is relocated.
#[test]
fn a_target_that_moves_after_the_judgement_is_judged_again() {
    let s = store(Some(MARK_MAIN));
    let base = changeset(&s.ops.show(ShowReq::new("main")).expect("show").id);
    let a = s.add("a.txt");
    let b = changeset(&s.add("b.txt"));
    s.record(&a, "tests", CheckRecordState::Passed, NOW - 10);
    let gate = LandGate::at(&s.ops, NOW);

    // The signing seal, asked only after a judgement that passed, moves main from under the
    // land the first time.
    let signed = Cell::new(0);
    let signing = |u: &swarmops_core::Changeset| {
        signed.set(signed.get() + 1);
        if signed.get() == 1 {
            let moved = s
                .ops
                .repo
                .cas_ref("main", Some(base), Some(b), "test/other");
            assert!(matches!(
                moved.expect("move main").result,
                CasResult::Applied { .. }
            ));
        }
        Ok(Seal::new(
            u.message.clone(),
            u.extra_headers.clone(),
            Vec::new(),
        ))
    };
    let mut seal = gate
        .seal_fn("main", Some(Box::new(signing)))
        .unwrap()
        .expect("main is marked");
    let signature = s.ops.native_signature(&who(), None).expect("a signature");
    let land = LandRequest::new(changeset(&a), "main", signature);
    let outcome = s
        .ops
        .repo
        .land_sealed(land, |_| Ok::<(), OpError>(()), Some(&mut *seal));
    let Err(Gated::Repo(RepoError::SealRefused(refused))) = outcome else {
        panic!("not refused by the seal: {outcome:?}");
    };
    let e = refused
        .0
        .downcast::<OpError>()
        .expect("an operations error");
    assert_refusal(&e, ErrorCode::CheckPending, "checks_pending");
    assert_ne!(e.details["tree"], s.tree(&a).to_string(), "the merged tree");
    assert_eq!(signed.get(), 1, "the second attempt is not signed");
    drop(seal);
    let main = s.ops.show(ShowReq::new("main")).expect("show").id;
    assert_eq!(changeset(&main), b, "main is where it was moved to");
}

/// A land in the serving process (`serve`'s `refs/land/`, the native `wire_land`) is judged as a
/// land on the store's host is. It judges at the clock's time, so its result is recorded at it.
#[test]
fn serve_refs_land_is_judged() {
    let s = store(Some(MARK_MAIN));
    let head = s.add("a.txt");
    let land = || {
        let req = swarmops_api::LandReq::new(head.as_str());
        s.ops.land_gated(&who(), req, |_| Ok(()))
    };
    let e = land().unwrap_err();
    assert_refusal(&e, ErrorCode::CheckPending, "checks_pending");
    let recorded = s.record(&head, "tests", CheckRecordState::Passed, now_secs());
    let landed = land().expect("land");
    assert_eq!(landed.admitted_by.len(), 1, "{landed:?}");
    assert_eq!(landed.admitted_by[0].record, recorded.record);
}

#[test]
fn a_gate_reads_the_rules_once() {
    let s = store(Some(MARK_MAIN));
    let gate = LandGate::new(&s.ops);
    assert!(gate.rule("main").unwrap().is_some());

    // The file changes after the first reading: the gate answers from that reading.
    s.rules("version = 1\n");
    let e = gate.closed("main", "ref_set").unwrap_err();
    assert_refusal(&e, ErrorCode::PolicyDenied, "checks_required");
    assert_eq!(e.details["ref"], "main");
    assert_eq!(e.details["op"], "ref_set");

    // A gate made now reads it again.
    LandGate::new(&s.ops)
        .closed("main", "ref_set")
        .expect("no longer marked");
}

#[test]
fn a_roll_up_that_requires_nothing_is_refused() {
    // `none` is what a roll-up gives when nothing is required, which a valid rules file cannot;
    // it admits nothing.
    let s = store(Some(MARK_MAIN));
    let rule = (LandGate::new(&s.ops).rule("main"))
        .expect("a rule")
        .expect("main is marked");
    let tree = "0".repeat(64);
    let resp = CheckStatusResp::new(&tree, CheckStage::BeforeLand, CheckVerdict::None, 0, vec![]);
    let e = error_of(judgement("main", &rule, &resp), "refused");
    assert_refusal(&e, ErrorCode::PolicyDenied, "no_required_result");
    assert_eq!(e.details["ref"], "main");
    assert_eq!(e.details["tree"], tree.as_str());
}

#[test]
fn checks_required_hint_depends_on_the_op() {
    let hint = |target: &str, op: &'static str| {
        let e = checks_required(target, op);
        assert_refusal(&e, ErrorCode::PolicyDenied, "checks_required");
        assert_eq!(e.details["op"], op);
        e.hint.expect("a hint")
    };

    // A push is told the served land, which is judged, for the same ref.
    let pushed = hint("release/1", "push");
    assert!(pushed.contains("refs/land/release/1"), "{pushed}");

    // A group is told to land its changes one by one.
    let group = hint("main", "land_group");
    assert!(group.contains("one by one"), "{group}");
    assert!(group.contains("swarmops land"), "{group}");

    // A move of the ref to a change is told the land.
    for op in ["ref_set", "commit_advance", "git_import"] {
        let moved = hint("main", op);
        assert!(moved.contains("swarmops land"), "{op}: {moved}");
        assert!(!moved.contains("one by one"), "{op}: {moved}");
    }

    // A sync, a clone, an undo, a delete and a transaction have no agent-side step, and no change
    // to land: only the operator's file changes it.
    for op in ["sync", "clone", "op_undo", "ref_delete", "ref_txn"] {
        let operator = hint("main", op);
        assert!(operator.contains("rules.toml"), "{op}: {operator}");
        assert!(operator.contains("operator"), "{op}: {operator}");
        assert!(!operator.contains("swarmops land"), "{op}: {operator}");
    }

    // The queue lands onto a marked target (M22-C3): a group and a ref move are offered it, for
    // their own ref; a push, a sync, a clone and an undo are not.
    for op in ["land_group", "ref_set", "commit_advance", "git_import"] {
        let queued = hint("release/1", op);
        assert!(
            queued.contains("swarmops queue enqueue release/1"),
            "{op}: {queued}"
        );
    }
    for op in ["push", "sync", "clone", "op_undo", "ref_delete", "ref_txn"] {
        assert!(!hint("main", op).contains("queue"), "{op}");
    }
}

#[test]
fn a_refused_ref_delete_is_told_the_operator_and_the_queue_is_judged() {
    // A delete names no change, so it is offered no land and no queue: only the operator's file.
    let e = checks_required("main", "ref_delete");
    let hint = e.hint.clone().expect("a hint");
    assert!(hint.contains("rules.toml"), "{hint}");
    assert!(hint.contains("operator"), "{hint}");
    assert!(!hint.contains("--head <change>"), "{hint}");

    // The message names every writer the gate judges, the queue's publish among them.
    assert!(
        !e.message.contains("only a land or a revert"),
        "{}",
        e.message
    );
    assert!(e.message.contains("queue"), "{}", e.message);
}

#[test]
fn a_judgement_onto_a_head_reads_that_heads_check_file() {
    // main's file defines `tests`; a head without it, given as what the land merged onto, makes
    // the change's `tests` a check the target does not define.
    let s = store(Some(MARK_MAIN));
    let bare = s.change("version = 1\n[check.lint]\nargv = [\"true\"]\n");
    let onto = changeset(&bare);
    let tree = s.tree("main");
    s.record("main", "tests", CheckRecordState::Passed, NOW - 10);
    let gate = LandGate::new(&s.ops);
    match gate.judge_at("main", tree, None, NOW).unwrap() {
        Judgement::Passed(admitted) => assert_eq!(admitted.len(), 1),
        other => panic!("not passed: {other:?}"),
    }
    let e = error_of(
        gate.judge_at("main", tree, Some(onto), NOW).unwrap(),
        "refused",
    );
    assert_refusal(&e, ErrorCode::PolicyDenied, "definition_changed");
}
