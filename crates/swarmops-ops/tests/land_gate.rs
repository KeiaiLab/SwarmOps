//! The landing gate over a local store (M7-C2): onto a target `rules.toml` marks, a land or a
//! revert publishes only a tree whose required results passed, as `check status --target` reads
//! them; every other writer onto it is refused.
//!
//! Every test owns a fresh store whose `rules.toml` marks `main`, requiring `tests`, and whose
//! access file grants the recorder. Results are recorded through `check_record` and judged by the
//! land at the same clock: no record is made at one time and judged at another.

use camino::Utf8PathBuf;
use swarmops_api::{
    ChangeInput, ChangeOp, CheckRecordReq, CheckRecordState, CommitReq, ContentInput, ErrorCode,
    GitImportReq, Identity, LandGroupReq, LandItemIn, LandReq, ModeInput, OpError, OpLogReq,
    RefDeleteReq, RefSetReq, RefTxnMoveIn, RefTxnReq, RevertReq, ShowReq, StoreOps, UndoReq,
};
use swarmops_ops::LocalOps;
use swarmops_testkit::store::grant_checks;
use tempfile::TempDir;

/// The check file of `main`: one check, `tests`, of the before-land stage.
const CHECKS: &str = "version = 1\n[check.tests]\nargv = [\"true\"]\n";

/// The rules that mark `main`, requiring `tests`.
const MARK_MAIN: &str = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";

/// Who commits, records and lands.
fn who() -> Identity {
    Identity::parse("test/lander").expect("an identity")
}

/// A store of the test's own.
struct Store {
    _dir: TempDir,
    ops: LocalOps,
    root: Utf8PathBuf,
    /// What `main` named when the store was made.
    base: String,
}

impl Store {
    /// A store whose `main` holds [`CHECKS`], whose access file grants [`who`] every check, and
    /// whose `rules.toml` is `rules` when given.
    fn new(rules: Option<&str>) -> Store {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8");
        let (ops, _) = LocalOps::init_as(&root, "gate", Some(3)).expect("init");
        let mut req = CommitReq::new(
            vec![put(".swarmops/checks.toml", CHECKS), put("f.txt", "f\n")],
            "checks".to_owned(),
        );
        req.advance = Some("main".to_owned());
        let base = ops.commit(&who(), req).expect("commit").changeset;
        grant_checks(&root, who().agent());
        if let Some(rules) = rules {
            std::fs::write(root.join("rules.toml"), rules).expect("write rules.toml");
        }
        Store {
            _dir: dir,
            ops,
            root,
            base,
        }
    }

    /// What `main` names now.
    fn main(&self) -> String {
        self.ops.show(ShowReq::new("main")).expect("show main").id
    }

    /// The tree `rev` names.
    fn tree(&self, rev: &str) -> String {
        self.ops.show(ShowReq::new(rev)).expect("show").root
    }

    /// A change on `parent` that puts `path`, not landed: its head.
    fn change(&self, parent: &str, path: &str) -> String {
        let mut req = CommitReq::new(vec![put(path, "x\n")], format!("add {path}"));
        req.parent = Some(parent.into());
        self.ops.commit(&who(), req).expect("commit").changeset
    }

    /// A result `state` for `tests` on `rev`: the record's id.
    fn record(&self, rev: &str, state: CheckRecordState) -> String {
        let req = CheckRecordReq::new(rev, "tests", state, "summary");
        self.ops.check_record(&who(), req).expect("record").record
    }

    /// The land of `head` onto `main`.
    fn land(&self, head: &str) -> Result<swarmops_api::LandResp, OpError> {
        self.ops.land(&who(), LandReq::new(head))
    }

    /// The bytes of the store's journal.
    fn journal(&self) -> Vec<u8> {
        let layout = swarmops_testkit::store::layout_of(self.root.clone());
        std::fs::read(layout.journal_log()).expect("the journal")
    }
}

/// A change that puts `text` at `path`.
fn put(path: &str, text: &str) -> ChangeInput {
    let mut change = ChangeInput::new(path.to_owned(), ChangeOp::Put);
    change.content = Some(ContentInput::Inline(text.to_owned()));
    change.mode = Some(ModeInput::File);
    change
}

/// `e` is `code` with `details.reason` `reason`.
#[track_caller]
fn assert_refusal(e: &OpError, code: ErrorCode, reason: &str) {
    assert_eq!(e.code, code.as_str(), "{e:?}");
    assert_eq!(e.details["reason"], reason, "{e:?}");
}

#[test]
fn land_onto_marked_target_without_results_is_check_pending() {
    let s = Store::new(Some(MARK_MAIN));
    let head = s.change(&s.base, "a.txt");
    let journal = s.journal();

    let e = s.land(&head).unwrap_err();
    assert_refusal(&e, ErrorCode::CheckPending, "checks_pending");
    assert!(e.retryable, "{e:?}");
    assert_eq!(e.details["ref"], "main");
    assert_eq!(e.details["tree"], s.tree(&head));
    assert_eq!(e.details["waiting"][0]["name"], "tests");
    assert_eq!(s.journal(), journal, "nothing recorded");
    assert_eq!(s.main(), s.base, "main unmoved");
}

#[test]
fn land_with_a_passed_result_for_its_tree_lands_and_names_it() {
    let s = Store::new(Some(MARK_MAIN));
    // Onto main's head, the change's base: the tree the land publishes is the head's own.
    let head = s.change(&s.base, "a.txt");
    let record = s.record(&head, CheckRecordState::Passed);

    let landed = s.land(&head).expect("land");
    assert_eq!(s.main(), landed.landed);
    assert_eq!(s.tree(&landed.landed), s.tree(&head));
    assert!(!landed.relocated);
    assert_eq!(landed.admitted_by.len(), 1, "{landed:?}");
    let admitted = &landed.admitted_by[0];
    assert_eq!(admitted.name, "tests");
    assert_eq!(admitted.record, record);
    assert_eq!(admitted.recorded_by, who().agent());
    assert_eq!(admitted.tree, s.tree(&head));
    assert_eq!(admitted.stage, "before-land");
    assert_eq!(admitted.origin, "local");

    // On the wire, beside the rest of the answer.
    let json = serde_json::to_value(&landed).unwrap();
    assert_eq!(json["admitted_by"][0]["record"], record.as_str());
}

#[test]
fn land_whose_target_moved_is_judged_again() {
    let s = Store::new(Some(MARK_MAIN));
    let a = s.change(&s.base, "a.txt");
    let b = s.change(&s.base, "b.txt");
    // Results for each change's own tree, on main's head as it is now.
    s.record(&a, CheckRecordState::Passed);
    s.record(&b, CheckRecordState::Passed);

    // main moves first, by another judged land.
    let moved = s.land(&b).expect("land b").landed;

    // a now lands onto the moved head: a tree with both files, which has no result. It is not
    // relocated onto the moved head with the old tree's result.
    let e = s.land(&a).unwrap_err();
    assert_refusal(&e, ErrorCode::CheckPending, "checks_pending");
    assert_ne!(e.details["tree"], s.tree(&a), "the merged tree is judged");
    assert_eq!(s.main(), moved, "main unmoved since b");
}

#[test]
fn failed_result_is_check_failed() {
    let s = Store::new(Some(MARK_MAIN));
    let head = s.change(&s.base, "a.txt");
    let record = s.record(&head, CheckRecordState::Failed);
    let journal = s.journal();

    let e = s.land(&head).unwrap_err();
    assert_refusal(&e, ErrorCode::CheckFailed, "checks_failed");
    assert_eq!(e.details["failed"][0]["record"], record.as_str());
    assert_eq!(s.journal(), journal, "nothing recorded");
    assert_eq!(s.main(), s.base);
}

#[test]
fn revert_is_judged() {
    let s = Store::new(Some(MARK_MAIN));
    let head = s.change(&s.base, "a.txt");
    s.record(&head, CheckRecordState::Passed);
    let landed = s.land(&head).expect("land").landed;

    // The revert's tree is the base's again, which has no result yet.
    let revert = || {
        s.ops
            .revert(&who(), RevertReq::new(landed.as_str(), "back"))
    };
    let e = revert().unwrap_err();
    assert_refusal(&e, ErrorCode::CheckPending, "checks_pending");
    assert_eq!(e.details["tree"], s.tree(&s.base));
    assert_eq!(s.main(), landed, "main unmoved");

    // With a pass for that tree it lands, and names it.
    let record = s.record(&s.base, CheckRecordState::Passed);
    let reverted = revert().expect("revert");
    assert_eq!(s.main(), reverted.land.landed);
    assert_eq!(reverted.land.admitted_by.len(), 1);
    assert_eq!(reverted.land.admitted_by[0].record, record);
    assert_eq!(reverted.land.admitted_by[0].tree, s.tree(&s.base));
}

#[test]
fn unmarked_target_lands_as_before() {
    // No rules file: no result is needed, and the answer names none.
    let s = Store::new(None);
    let head = s.change(&s.base, "a.txt");
    let landed = s.land(&head).expect("land");
    assert_eq!(landed.admitted_by.len(), 0);
    let json = serde_json::to_value(&landed).unwrap();
    assert!(json.get("admitted_by").is_none(), "{json}");

    // A rules file that marks another ref: the same.
    std::fs::write(
        s.root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"release/*\"]\nrequire = [\"tests\"]\n",
    )
    .unwrap();
    let next = s.change(&landed.landed, "b.txt");
    let landed = s.land(&next).expect("land");
    assert_eq!(landed.admitted_by.len(), 0);
}

#[test]
fn a_replayed_land_is_not_judged_again() {
    let s = Store::new(Some(MARK_MAIN));
    let head = s.change(&s.base, "a.txt");
    s.record(&head, CheckRecordState::Passed);
    let mut req = LandReq::new(head.as_str());
    req.idempotency_key = Some("land-1".to_owned());
    let landed = s.ops.land(&who(), req.clone()).expect("land");
    assert_eq!(landed.admitted_by.len(), 1);

    // The result fails since: the replay moves nothing, is not judged, and names nothing.
    s.record(&head, CheckRecordState::Failed);
    let replayed = s.ops.land(&who(), req).expect("replay");
    assert_eq!(replayed.status, swarmops_api::LandStatus::Replayed);
    assert_eq!(replayed.landed, landed.landed);
    assert_eq!(replayed.admitted_by.len(), 0);
}

/// `result` is `E_POLICY_DENIED` `checks_required` for `op` onto `name`, and the store's journal
/// is `journal` still.
#[track_caller]
fn assert_closed<T: std::fmt::Debug>(
    s: &Store,
    journal: &[u8],
    result: Result<T, OpError>,
    name: &str,
    op: &str,
) {
    let e = result.expect_err("closed");
    assert_refusal(&e, ErrorCode::PolicyDenied, "checks_required");
    assert_eq!(e.details["ref"], name, "{e:?}");
    assert_eq!(e.details["op"], op, "{e:?}");
    assert_eq!(s.journal(), journal, "{op}: nothing recorded");
}

#[test]
fn land_group_is_closed() {
    let s = Store::new(Some(MARK_MAIN));
    let head = s.change(&s.base, "a.txt");
    // A pass for the change's tree does not open it: a group land is not judged.
    s.record(&head, CheckRecordState::Passed);
    let journal = s.journal();
    let group = LandGroupReq::new(vec![LandItemIn::new(head.as_str())]);
    assert_closed(
        &s,
        &journal,
        s.ops.land_group(&who(), group),
        "main",
        "land_group",
    );
    assert_eq!(s.main(), s.base);
}

#[test]
fn ref_set_is_closed() {
    let s = Store::new(Some(MARK_MAIN));
    let head = s.change(&s.base, "a.txt");
    s.record(&head, CheckRecordState::Passed);
    let journal = s.journal();
    let mut set = RefSetReq::new("main", head.as_str());
    set.expected_old = Some(s.base.as_str().into());
    assert_closed(&s, &journal, s.ops.ref_set(&who(), set), "main", "ref_set");
    assert_eq!(s.main(), s.base);

    // A ref no rule marks moves as before.
    let mut create = RefSetReq::new("release/1", head.as_str());
    create.create = true;
    s.ops.ref_set(&who(), create).expect("an unmarked ref");
}

#[test]
fn ref_txn_is_closed() {
    let s = Store::new(Some(
        "version = 1\n[[target]]\nref = [\"main\", \"release/*\"]\nrequire = [\"tests\"]\n",
    ));
    let head = s.change(&s.base, "a.txt");
    let journal = s.journal();

    // A move of main beside a move of an unmarked ref: the whole transaction is refused.
    let mut main = RefTxnMoveIn::new("main");
    main.expect = Some(s.base.as_str().into());
    main.to = Some(head.as_str().into());
    let mut work = RefTxnMoveIn::new("work/x");
    work.to = Some(head.as_str().into());
    let txn = RefTxnReq::new(vec![work, main]);
    assert_closed(&s, &journal, s.ops.ref_txn(&who(), txn), "main", "ref_txn");
    assert_eq!(s.main(), s.base);

    // A deletion of a marked ref, in a transaction or alone.
    std::fs::remove_file(s.root.join("rules.toml")).unwrap();
    let mut create = RefSetReq::new("release/1", s.base.as_str());
    create.create = true;
    s.ops.ref_set(&who(), create).expect("create release/1");
    std::fs::write(
        s.root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"release/*\"]\nrequire = [\"tests\"]\n",
    )
    .unwrap();
    let journal = s.journal();
    let mut delete = RefTxnMoveIn::new("release/1");
    delete.expect = Some(s.base.as_str().into());
    let txn = RefTxnReq::new(vec![delete]);
    assert_closed(
        &s,
        &journal,
        s.ops.ref_txn(&who(), txn),
        "release/1",
        "ref_txn",
    );
    let delete = RefDeleteReq::new("release/1", s.base.as_str());
    assert_closed(
        &s,
        &journal,
        s.ops.ref_delete(&who(), delete),
        "release/1",
        "ref_delete",
    );
}

#[test]
fn commit_advance_is_closed() {
    let s = Store::new(Some(MARK_MAIN));
    let journal = s.journal();
    let mut req = CommitReq::new(vec![put("a.txt", "a\n")], "a".to_owned());
    req.advance = Some("main".to_owned());
    assert_closed(
        &s,
        &journal,
        s.ops.commit(&who(), req),
        "main",
        "commit_advance",
    );
    assert_eq!(s.main(), s.base);
}

#[test]
fn git_import_onto_a_marked_ref_is_closed() {
    let s = Store::new(Some(MARK_MAIN));
    let journal = s.journal();
    // Refused before the path is looked at.
    let import = GitImportReq::new("/nonexistent/repository");
    assert_closed(
        &s,
        &journal,
        s.ops.git_import(&who(), import),
        "main",
        "git_import",
    );
}

#[test]
fn undo_of_a_move_is_closed() {
    // A move of release/1 made before the rules marked it.
    let s = Store::new(None);
    let mut create = RefSetReq::new("release/1", s.base.as_str());
    create.create = true;
    s.ops.ref_set(&who(), create).expect("create release/1");
    let head = s.change(&s.base, "a.txt");
    let mut set = RefSetReq::new("release/1", head.as_str());
    set.expected_old = Some(s.base.as_str().into());
    s.ops.ref_set(&who(), set).expect("move release/1");
    let moved = s.ops.op_log(OpLogReq::default()).expect("op log").ops[0]
        .id
        .clone();

    // Marked now: its undo would move it unjudged.
    std::fs::write(
        s.root.join("rules.toml"),
        "version = 1\n[[target]]\nref = [\"release/*\"]\nrequire = [\"tests\"]\n",
    )
    .unwrap();
    let journal = s.journal();
    assert_closed(
        &s,
        &journal,
        s.ops.undo(&who(), UndoReq::new(moved.as_str())),
        "release/1",
        "op_undo",
    );
    let release = s.ops.show(ShowReq::new("release/1")).expect("show").id;
    assert_eq!(release, head);
}

#[test]
fn an_invalid_rules_file_refuses_every_writer() {
    let s = Store::new(Some("version = 2\n"));
    let head = s.change(&s.base, "a.txt");
    let journal = s.journal();
    let invalid = |e: OpError| assert_refusal(&e, ErrorCode::PolicyDenied, "rules_file_invalid");
    invalid(s.land(&head).unwrap_err());
    let mut create = RefSetReq::new("release/9", head.as_str());
    create.create = true;
    invalid(s.ops.ref_set(&who(), create).unwrap_err());
    assert_eq!(s.journal(), journal);
}

#[test]
fn undo_with_an_invalid_rules_file_is_refused() {
    // A move made while no file was there; the file is invalid when it is undone: refused with
    // the file's own refusal, never read as no rules, and nothing is written.
    let s = Store::new(None);
    let mut create = RefSetReq::new("release/1", s.base.as_str());
    create.create = true;
    s.ops.ref_set(&who(), create).expect("create release/1");
    let moved = s.ops.op_log(OpLogReq::default()).expect("op log").ops[0]
        .id
        .clone();
    std::fs::write(s.root.join("rules.toml"), "version = 2\n").unwrap();
    let journal = s.journal();

    let e = (s.ops.undo(&who(), UndoReq::new(moved.as_str()))).unwrap_err();
    assert_refusal(&e, ErrorCode::PolicyDenied, "rules_file_invalid");
    assert_eq!(s.journal(), journal, "nothing recorded");
    s.ops.show(ShowReq::new("release/1")).expect("still there");
}
