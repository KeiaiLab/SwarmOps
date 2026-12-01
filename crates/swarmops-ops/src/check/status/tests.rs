//! `check status`'s roll-up: which record a check reads from, when a result is expired or gone,
//! and what the verdict says. The roll-up runs over records in memory and a tree that counts the
//! inputs it is asked to resolve; the operation over a store is tested in `tests/check_status.rs`.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt::Write as _;

use swarmops_api::{
    CheckExpiredBy, CheckRequiredBy, CheckStage, CheckStatusState, CheckVerdict, EntryKindOut,
    OpError,
};
use swarmops_core::{ObjectId, TreeId};
use swarmops_repo::check::{CheckRecord, CheckState, RecordRequest, decode_check};

use super::*;
use crate::check::inputs::Entry;
use crate::check::parse;
use crate::check::{DEFAULT_RETENTION_DAYS, MAX_STATUS_OUTSIDE};

/// The time every roll-up is made at, unless a test says otherwise.
const NOW: i64 = 1_760_000_000;

/// One day, in seconds.
const DAY: i64 = 86_400;

/// A recorder the access file grants.
const GRANTED: &str = "ci/bot";

/// A recorder it does not.
const STRANGER: &str = "ci/stranger";

/// `build` and `unit` (which needs it, and expires its passes after 100 seconds) read `a.txt`;
/// `lint` reads the whole tree; `docs` is a manual check.
const FILE: &str = r#"version = 1
[check.build]
argv = ["x"]
inputs = ["a.txt"]
[check.unit]
argv = ["x"]
inputs = ["a.txt"]
needs = ["build"]
max_age_s = 100
[check.lint]
argv = ["x"]
[check.docs]
argv = ["x"]
stages = ["manual"]
"#;

/// A tree of one file, which counts how often a directory is listed: each resolution of a check's
/// inputs lists the root once.
struct Counted {
    /// The listings made.
    lists: Cell<usize>,
}

impl Tree for Counted {
    fn list(&self, dir: Option<&str>) -> Result<Vec<Entry>, OpError> {
        self.lists.set(self.lists.get() + 1);
        if dir.is_some() {
            return Ok(Vec::new());
        }
        let mut file = Entry::new("a.txt", EntryKindOut::File);
        file.id = Some("ab".repeat(32));
        Ok(vec![file])
    }
}

/// The records of a store, in journal order.
struct Mem(Vec<CheckRecord>);

impl Records for Mem {
    fn by_key(&self, key: [u8; 32]) -> Result<Vec<CheckRecord>, OpError> {
        Ok((self.0.iter()).filter(|r| r.key == key).cloned().collect())
    }

    fn by_tree(&self, tree: TreeId) -> Result<Vec<CheckRecord>, OpError> {
        Ok((self.0.iter())
            .filter(|r| r.tree == tree)
            .cloned()
            .collect())
    }
}

/// The checks of `text`.
fn checks_of(text: &str) -> Vec<Check> {
    parse(text.as_bytes()).expect("a check file").checks
}

/// The tree every record is about, unless it names another.
fn tree() -> TreeId {
    TreeId::new(ObjectId::new([1; 32]))
}

/// Another tree.
fn other_tree() -> TreeId {
    TreeId::new(ObjectId::new([2; 32]))
}

/// The key of the check `name` of `checks` in the tree `Counted` stands for.
fn key_of(checks: &[Check], name: &str) -> [u8; 32] {
    let tree = Counted {
        lists: Cell::new(0),
    };
    let keys = keys_in(&tree, tree_root(), checks, &[name]).expect("keys");
    keys[name].key
}

/// The root the roll-ups are made in.
fn tree_root() -> [u8; 32] {
    [1; 32]
}

/// The definition a test's record names.
#[derive(Debug, Clone, Copy)]
enum Def {
    /// The check's current one.
    Current,
    /// Another digest.
    Other([u8; 32]),
    /// None: a result from outside the check file.
    None,
}

/// What a test describes of one record.
#[derive(Clone)]
struct Rec {
    /// The check.
    name: &'static str,
    /// The tree.
    tree: TreeId,
    /// The state.
    state: CheckState,
    /// The recorder.
    actor: &'static str,
    /// When it was recorded.
    ts: i64,
    /// When the check completed; 0 for its own time.
    completed_at: i64,
    /// The stage.
    stage: &'static str,
    /// The key it is under: that of the check's, unless set.
    key: Option<[u8; 32]>,
    /// The definition it names: the check's current one, unless set.
    definition: Def,
}

/// A record of `name` in the state `state`, by [`GRANTED`] at `ts`, on the tree.
fn rec(name: &'static str, state: CheckState, ts: i64) -> Rec {
    Rec {
        name,
        tree: tree(),
        state,
        actor: GRANTED,
        ts,
        completed_at: 0,
        stage: "before-land",
        key: None,
        definition: Def::Current,
    }
}

/// The records `recs` describe, as the store decodes them, in order.
fn records(checks: &[Check], recs: &[Rec]) -> Mem {
    let made = recs.iter().map(|rec| {
        let check = checks.iter().find(|c| c.name == rec.name).expect("a check");
        let key = rec.key.unwrap_or_else(|| key_of(checks, rec.name));
        let current = ObjectId::from_hex(&check.definition_digest()).unwrap().0;
        let mut req = RecordRequest::new(rec.tree, key, rec.state, rec.name, rec.actor, rec.ts);
        req.stage = rec.stage.to_owned();
        req.completed_at = rec.completed_at;
        req.definition = match rec.definition {
            Def::Current => Some(current),
            Def::Other(other) => Some(other),
            Def::None => None,
        };
        req.summary = format!("{} {}", rec.name, rec.state.as_str());
        let fact = RecordRequest::fact_of(&req, None).expect("a fact");
        decode_check(&fact).expect("a record")
    });
    Mem(made.collect())
}

/// What a roll-up is run with.
struct Run<'a> {
    /// The checks of the tree's file.
    checks: &'a [Check],
    /// The target's checks, if compared with.
    target: Option<&'a [Check]>,
    /// The names the store's rules require, if they name any.
    require: Option<&'a [String]>,
    /// The stage.
    stage: CheckStage,
    /// The recorders granted every check.
    granted: &'a [&'a str],
    /// The days results stay.
    retention_days: u32,
    /// The time.
    now: i64,
}

impl<'a> Run<'a> {
    /// A roll-up of `checks` for before-land, [`GRANTED`] granted, the default retention, at
    /// [`NOW`].
    fn new(checks: &'a [Check]) -> Self {
        Run {
            checks,
            target: None,
            require: None,
            stage: CheckStage::BeforeLand,
            granted: &[GRANTED],
            retention_days: DEFAULT_RETENTION_DAYS,
            now: NOW,
        }
    }

    /// The roll-up over `held`.
    fn over(&self, held: &Mem) -> Rolled {
        let tree = Counted {
            lists: Cell::new(0),
        };
        let counts = |actor: &str, _name: &str| self.granted.contains(&actor);
        let asked = Asked {
            tree: &tree,
            root: self::tree(),
            checks: self.checks,
            target: self.target,
            require: self.require,
            stage: self.stage,
            held,
            counts: &counts,
            retention_days: self.retention_days,
            now: self.now,
        };
        roll_up(&asked).expect("a roll-up")
    }
}

/// The roll-up of `recs` for before-land, with the defaults.
fn roll(checks: &[Check], recs: &[Rec]) -> Rolled {
    Run::new(checks).over(&records(checks, recs))
}

/// The check `name` of `rolled`.
fn of<'r>(rolled: &'r Rolled, name: &str) -> &'r CheckStatusCheckOut {
    (rolled.checks.iter())
        .find(|check| check.name == name)
        .unwrap_or_else(|| panic!("no check {name} in the roll-up"))
}

/// The states of `build`, `unit` and `lint`, in that order.
fn states(rolled: &Rolled) -> Vec<CheckStatusState> {
    ["build", "lint", "unit"]
        .iter()
        .map(|name| of(rolled, name).state)
        .collect()
}

/// Every check of the stage passed, at `ts`.
fn all_passed(ts: i64) -> Vec<Rec> {
    ["build", "unit", "lint"]
        .into_iter()
        .map(|name| rec(name, CheckState::Passed, ts))
        .collect()
}

#[test]
fn no_required_check_is_verdict_none() {
    // 1. A file with checks of other stages only, and a tree with no file at all.
    let manual = checks_of("version = 1\n[check.docs]\nargv = [\"x\"]\nstages = [\"manual\"]\n");
    let rolled = roll(&manual, &[rec("docs", CheckState::Passed, NOW - 5)]);
    assert_eq!(rolled.checks.len(), 0);
    assert_eq!(rolled.verdict, CheckVerdict::None);
    let rolled = roll(&[], &[]);
    assert_eq!(rolled.verdict, CheckVerdict::None);

    // 2. The stage chooses: the manual check is required for the manual stage.
    let mut run = Run::new(&manual);
    run.stage = CheckStage::Manual;
    let held = records(&manual, &[]);
    assert_eq!(run.over(&held).verdict, CheckVerdict::Pending);
}

#[test]
fn passed_when_every_required_passed() {
    let checks = checks_of(FILE);
    let rolled = roll(&checks, &all_passed(NOW - 5));
    assert_eq!(
        states(&rolled),
        [CheckStatusState::Passed; 3],
        "{:?}",
        rolled.checks
    );
    assert_eq!(rolled.verdict, CheckVerdict::Passed);
    // The manual check is no part of the stage.
    assert_eq!(rolled.checks.len(), 3);
    for check in &rolled.checks {
        assert!(check.required && !check.reused && check.waits_on.is_none());
        assert_eq!(check.uncounted, 0);
        let record = check.record.as_ref().expect("a record");
        assert_eq!((record.age_s, record.recorded_by.as_str()), (5, GRANTED));
    }
    assert_eq!(of(&rolled, "unit").max_age_s, Some(100));
    assert_eq!(of(&rolled, "lint").max_age_s, None);

    // One missing keeps it from passing.
    let rolled = roll(&checks, &all_passed(NOW - 5)[..2]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Missing);
    assert_eq!(of(&rolled, "lint").waits_on, Some(CheckWaitsOn::Record));
    assert!(of(&rolled, "lint").record.is_none());
    assert_eq!(rolled.verdict, CheckVerdict::Pending);
}

#[test]
fn failed_on_one_final_failure() {
    let checks = checks_of(FILE);
    for bad in [
        CheckState::Failed,
        CheckState::TimedOut,
        CheckState::Cancelled,
        CheckState::Error,
        CheckState::Neutral,
    ] {
        let mut recs = all_passed(NOW - 5);
        recs[1] = rec("unit", bad, NOW - 4);
        let rolled = roll(&checks, &recs);
        assert_eq!(rolled.verdict, CheckVerdict::Failed, "{bad:?}");
        let state = serde_json::to_value(of(&rolled, "unit").state).unwrap();
        assert_eq!(state, bad.as_str(), "{bad:?}");
    }
}

#[test]
fn neutral_is_final_not_pass() {
    let checks = checks_of("version = 1\n[check.lint]\nargv = [\"x\"]\n");
    let rolled = roll(&checks, &[rec("lint", CheckState::Neutral, NOW - 1)]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Neutral);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
    // An error neither: the infrastructure failed, nothing passed.
    let rolled = roll(&checks, &[rec("lint", CheckState::Error, NOW - 1)]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Error);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
}

#[test]
fn later_final_replaces_earlier_both_ways() {
    let checks = checks_of(FILE);
    let tail = |first: CheckState, second: CheckState| {
        let mut recs = all_passed(NOW - 50);
        recs.push(rec("lint", first, NOW - 20));
        recs.push(rec("lint", second, NOW - 10));
        roll(&checks, &recs)
    };
    // Pass, then fail: failed. Fail, then pass: passed.
    assert_eq!(
        tail(CheckState::Passed, CheckState::Failed).verdict,
        CheckVerdict::Failed
    );
    let healed = tail(CheckState::Failed, CheckState::Passed);
    assert_eq!(healed.verdict, CheckVerdict::Passed);
    assert_eq!(of(&healed, "lint").record.as_ref().unwrap().at, NOW - 10);

    // By another granted recorder, and on another tree with the same key, the same.
    let mut recs = all_passed(NOW - 50);
    let mut later = rec("lint", CheckState::Failed, NOW - 10);
    later.tree = other_tree();
    later.key = Some(key_of(&checks, "lint"));
    recs.push(later);
    let rolled = roll(&checks, &recs);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Failed);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
}

#[test]
fn pending_never_shadows_a_final() {
    let checks = checks_of(FILE);
    // A pass, then a run started again: the pass stands, no pending is shown.
    let mut recs = all_passed(NOW - 50);
    recs.push(rec("lint", CheckState::Pending, NOW - 10));
    let rolled = roll(&checks, &recs);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Passed);
    assert_eq!(of(&rolled, "lint").waiting_s, None);
    assert_eq!(rolled.verdict, CheckVerdict::Passed);

    // A pending alone is shown, with how long it has waited.
    let rolled = roll(&checks, &[rec("lint", CheckState::Pending, NOW - 10)]);
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Pending);
    assert_eq!(lint.waiting_s, Some(10));
    assert_eq!(lint.waits_on, Some(CheckWaitsOn::Record));
    assert_eq!(rolled.verdict, CheckVerdict::Pending);

    // A pending followed by a final shows the final.
    let rolled = roll(
        &checks,
        &[
            rec("lint", CheckState::Pending, NOW - 10),
            rec("lint", CheckState::Failed, NOW - 5),
        ],
    );
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Failed);
}

#[test]
fn pending_shown_only_for_this_tree() {
    let checks = checks_of(FILE);
    let key = key_of(&checks, "lint");
    let mut elsewhere = rec("lint", CheckState::Pending, NOW - 10);
    elsewhere.tree = other_tree();
    elsewhere.key = Some(key);
    let rolled = roll(&checks, &[elsewhere.clone()]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Missing);

    let rolled = roll(
        &checks,
        &[elsewhere, rec("lint", CheckState::Pending, NOW - 3)],
    );
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Pending);
    assert_eq!(lint.record.as_ref().unwrap().tree, tree().to_string());
    assert_eq!(lint.waiting_s, Some(3));
}

#[test]
fn reused_record_of_an_equal_key_tree() {
    let checks = checks_of(FILE);
    let mut theirs = rec("lint", CheckState::Passed, NOW - 7);
    theirs.tree = other_tree();
    theirs.key = Some(key_of(&checks, "lint"));
    let rolled = roll(&checks, &[theirs]);
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Passed);
    assert!(lint.reused);
    assert_eq!(lint.record.as_ref().unwrap().tree, other_tree().to_string());
}

#[test]
fn other_stage_other_key_and_other_name_never_satisfy() {
    let checks = checks_of(FILE);
    let key = key_of(&checks, "lint");
    let mut manual = rec("lint", CheckState::Passed, NOW - 7);
    manual.stage = "manual";
    let mut stranger_key = rec("lint", CheckState::Passed, NOW - 7);
    stranger_key.tree = other_tree();
    stranger_key.key = Some([9; 32]);
    let mut renamed = rec("build", CheckState::Passed, NOW - 7);
    renamed.key = Some(key);
    let rolled = roll(&checks, &[manual, stranger_key, renamed]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Missing);
    assert_eq!(rolled.verdict, CheckVerdict::Pending);
}

#[test]
fn expired_by_max_age() {
    let checks = checks_of(FILE);
    // `unit` expires a pass after 100 seconds: at 100 it stands, at 101 it is expired.
    let at = |age: i64| {
        let mut recs = all_passed(NOW - 5);
        recs[1] = rec("unit", CheckState::Passed, NOW - age);
        roll(&checks, &recs)
    };
    assert_eq!(of(&at(100), "unit").state, CheckStatusState::Passed);
    assert_eq!(at(100).verdict, CheckVerdict::Passed);
    let old = at(101);
    let unit = of(&old, "unit");
    assert_eq!(unit.state, CheckStatusState::Expired);
    assert_eq!(unit.expired_by, Some(CheckExpiredBy::MaxAge));
    assert_eq!(unit.waits_on, Some(CheckWaitsOn::Record));
    assert_eq!(unit.record.as_ref().unwrap().age_s, 101);
    assert_eq!(old.verdict, CheckVerdict::Pending);

    // A check with no `max_age_s` does not age; a failure does not expire by age.
    let rolled = roll(&checks, &[rec("lint", CheckState::Passed, NOW - 40 * DAY)]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Passed);
    let rolled = roll(&checks, &[rec("unit", CheckState::Failed, NOW - 1_000)]);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Failed);
}

#[test]
fn expired_by_definition_replaced() {
    let checks = checks_of(FILE);

    // 1. A record under the key whose definition is not the check's now (or names none).
    for held in [Def::Other([7; 32]), Def::None] {
        let mut stale = rec("lint", CheckState::Passed, NOW - 5);
        stale.definition = held;
        let rolled = roll(&checks, &[stale]);
        let lint = of(&rolled, "lint");
        assert_eq!(lint.state, CheckStatusState::Expired, "{held:?}");
        assert_eq!(lint.expired_by, Some(CheckExpiredBy::DefinitionReplaced));
    }

    // 2. A final result of this tree under another key: the definition was replaced since.
    let mut before = rec("lint", CheckState::Passed, NOW - 5);
    before.key = Some([9; 32]);
    let rolled = roll(&checks, &[before.clone()]);
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Expired);
    assert_eq!(lint.expired_by, Some(CheckExpiredBy::DefinitionReplaced));
    assert!(lint.record.is_some());
    assert_eq!(rolled.verdict, CheckVerdict::Pending);

    // 3. A result under the key wins over one under another key, as would a pending of this tree.
    let rolled = roll(&checks, &[before, rec("lint", CheckState::Passed, NOW - 2)]);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Passed);
}

#[test]
fn expired_by_clock() {
    let checks = checks_of(FILE);
    // Five minutes of skew are allowed; one second more is the future.
    for (ahead, expired) in [(300, false), (301, true), (86_400, true)] {
        let mut recs = all_passed(NOW - 5);
        recs[2] = rec("lint", CheckState::Passed, NOW + ahead);
        let rolled = roll(&checks, &recs);
        let lint = of(&rolled, "lint");
        if expired {
            assert_eq!(lint.state, CheckStatusState::Expired, "{ahead}");
            assert_eq!(lint.expired_by, Some(CheckExpiredBy::Clock));
            assert_eq!(rolled.verdict, CheckVerdict::Pending);
        } else {
            assert_eq!(lint.state, CheckStatusState::Passed, "{ahead}");
            assert_eq!(rolled.verdict, CheckVerdict::Passed);
        }
        assert_eq!(lint.record.as_ref().unwrap().age_s, 0, "{ahead}");
    }
}

#[test]
fn expired_is_never_passed() {
    let checks = checks_of(FILE);
    // Whichever way a result expires, the verdict is not passed, whatever else passed.
    let mut stale = rec("unit", CheckState::Passed, NOW - 500);
    let recs_with = |last: Rec| {
        let mut recs = all_passed(NOW - 5);
        recs[1] = last;
        recs
    };
    assert_eq!(
        roll(&checks, &recs_with(stale.clone())).verdict,
        CheckVerdict::Pending
    );
    stale.ts = NOW + 1_000;
    assert_eq!(
        roll(&checks, &recs_with(stale.clone())).verdict,
        CheckVerdict::Pending
    );
    stale.ts = NOW - 5;
    stale.definition = Def::Other([4; 32]);
    let rolled = roll(&checks, &recs_with(stale));
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Expired);
    assert_ne!(rolled.verdict, CheckVerdict::Passed);
}

#[test]
fn negative_age_is_zero() {
    let checks = checks_of(FILE);
    // A record a minute ahead of the clock: inside the skew, so it stands, its age 0.
    let rolled = roll(&checks, &[rec("lint", CheckState::Passed, NOW + 60)]);
    let record = of(&rolled, "lint").record.as_ref().unwrap();
    assert_eq!((record.age_s, record.at), (0, NOW + 60));
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Passed);
}

#[test]
fn completed_at_sets_the_age() {
    let checks = checks_of(FILE);
    // The check completed 1,000 seconds ago and was recorded 10 seconds ago: it is 1,000 old.
    let mut early = rec("lint", CheckState::Passed, NOW - 10);
    early.completed_at = NOW - 1_000;
    let rolled = roll(&checks, &[early]);
    let record = of(&rolled, "lint").record.as_ref().unwrap();
    assert_eq!((record.age_s, record.completed_at), (1_000, NOW - 1_000));

    // `unit` does not outlive its max_age_s whenever it was recorded.
    let mut slow = rec("unit", CheckState::Passed, NOW - 10);
    slow.completed_at = NOW - 101;
    let rolled = roll(&checks, &[slow]);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Expired);

    // A completion later than the record is never later than the record: aged from its own time.
    let mut late = rec("lint", CheckState::Passed, NOW - 10);
    late.completed_at = NOW + 50;
    let rolled = roll(&checks, &[late]);
    assert_eq!(of(&rolled, "lint").record.as_ref().unwrap().age_s, 10);
}

#[test]
fn past_retention_leaves_status_and_uncounted() {
    let checks = checks_of(FILE);
    let mut run = Run::new(&checks);
    run.retention_days = 1;
    let mut stranger = rec("lint", CheckState::Failed, NOW - DAY - 1);
    stranger.actor = STRANGER;
    let held = records(
        &checks,
        &[
            rec("lint", CheckState::Passed, NOW - DAY - 1),
            stranger,
            rec("build", CheckState::Passed, NOW - DAY),
            rec("unit", CheckState::Failed, NOW - 5),
        ],
    );
    let rolled = run.over(&held);

    // 1. Older than a day: gone, the stranger's too (not counted as uncounted).
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Missing);
    assert_eq!((lint.uncounted, lint.record.is_none()), (0, true));

    // 2. Exactly a day old stays.
    assert_eq!(of(&rolled, "build").state, CheckStatusState::Passed);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Failed);

    // 3. A result of the tree past retention under a name no file defines leaves too.
    let ghost = checks_of("version = 1\n[check.ghost]\nargv = [\"x\"]\n");
    let mut all = checks.clone();
    all.extend(ghost.clone());
    let held = records(&all, &[rec("ghost", CheckState::Passed, NOW - 2 * DAY)]);
    let rolled = run.over(&held);
    assert_eq!(rolled.outside.len(), 0);
}

#[test]
fn default_retention_is_90_days() {
    assert_eq!(DEFAULT_RETENTION_DAYS, 90);
    let checks = checks_of(FILE);
    let on_the_edge = rec("lint", CheckState::Passed, NOW - 90 * DAY);
    let past = rec("lint", CheckState::Passed, NOW - 90 * DAY - 1);
    assert_eq!(
        of(&roll(&checks, &[on_the_edge]), "lint").state,
        CheckStatusState::Passed
    );
    assert_eq!(
        of(&roll(&checks, &[past]), "lint").state,
        CheckStatusState::Missing
    );
}

#[test]
fn target_removed_check_fails_verdict() {
    let tree_file = checks_of("version = 1\n[check.lint]\nargv = [\"x\"]\n");
    let target = checks_of(
        "version = 1\n[check.lint]\nargv = [\"x\"]\n[check.slow]\nargv = [\"x\"]\n\
         [check.docs]\nargv = [\"x\"]\nstages = [\"manual\"]\n",
    );
    let mut run = Run::new(&tree_file);
    run.target = Some(target.as_slice());
    let held = records(&tree_file, &[rec("lint", CheckState::Passed, NOW - 5)]);
    let rolled = run.over(&held);

    // The tree's lint passed, but the target's `slow` is gone; `docs` is not of the stage.
    assert_eq!(rolled.removed, ["slow"]);
    assert_eq!(rolled.checks.len(), 1);
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Passed);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);

    // Dropping every check is no `none`: the removal fails it.
    let empty: Vec<Check> = Vec::new();
    let mut run = Run::new(&empty);
    run.target = Some(target.as_slice());
    let rolled = run.over(&Mem(Vec::new()));
    assert_eq!(rolled.removed, ["lint", "slow"]);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);

    // A check the target has for another stage only, moved to this one, is not removed.
    let moved = checks_of("version = 1\n[check.docs]\nargv = [\"x\"]\n");
    let mut run = Run::new(&moved);
    run.target = Some(target.as_slice());
    let rolled = run.over(&Mem(Vec::new()));
    assert_eq!(rolled.removed, ["lint", "slow"]);
}

#[test]
fn without_target_names_no_target() {
    let checks = checks_of(FILE);
    let rolled = Run::new(&checks).over(&records(&checks, &[]));
    assert_eq!(rolled.removed.len(), 0);
    // The same file as target removes nothing.
    let mut run = Run::new(&checks);
    run.target = Some(checks.as_slice());
    assert_eq!(run.over(&records(&checks, &[])).removed.len(), 0);
}

#[test]
fn outside_result_listed_never_required() {
    let checks = checks_of(FILE);
    let ghost =
        checks_of("version = 1\n[check.ghost]\nargv = [\"x\"]\n[check.other]\nargv = [\"x\"]\n");
    let mut all = checks.clone();
    all.extend(ghost.clone());
    let mut recs = all_passed(NOW - 5);
    recs.push(rec("ghost", CheckState::Failed, NOW - 30));
    recs.push(rec("ghost", CheckState::Pending, NOW - 20));
    let mut by_stranger = rec("other", CheckState::Passed, NOW - 20);
    by_stranger.actor = STRANGER;
    recs.push(by_stranger);
    let mut manual = rec("ghost", CheckState::Passed, NOW - 20);
    manual.stage = "manual";
    recs.push(manual);
    let held = records(&all, &recs);
    let rolled = Run::new(&checks).over(&held);

    // The latest final result stands for the name; a name's pending one does not shadow it; a
    // stranger's and another stage's are not shown; the file's names are no outside result.
    assert_eq!(rolled.verdict, CheckVerdict::Passed);
    assert_eq!(rolled.checks.len(), 3);
    assert_eq!(rolled.outside.len(), 1, "{:?}", rolled.outside);
    assert_eq!(rolled.outside[0].name, "ghost");
    assert_eq!(rolled.outside[0].state, CheckRecordState::Failed);
    assert_eq!(rolled.outside_omitted, 0);

    // A name only the target defines is its removed check's, not an outside result.
    let mut run = Run::new(&checks);
    run.target = Some(ghost.as_slice());
    let rolled = run.over(&held);
    assert_eq!(rolled.outside.len(), 0);
    assert_eq!(rolled.removed, ["ghost", "other"]);
}

#[test]
fn outside_results_are_bounded() {
    let checks = checks_of(FILE);
    let names: Vec<&'static str> = (0..MAX_STATUS_OUTSIDE + 5)
        .map(|n| &*Box::leak(format!("x{n:03}").into_boxed_str()))
        .collect();
    let mut text = String::from("version = 1\n");
    for name in &names {
        writeln!(text, "[check.{name}]\nargv = [\"x\"]").unwrap();
    }
    let mut all = checks.clone();
    all.extend(checks_of(&text));
    let recs: Vec<Rec> = names
        .iter()
        .map(|name| rec(name, CheckState::Passed, NOW - 5))
        .collect();
    let rolled = Run::new(&checks).over(&records(&all, &recs));
    assert_eq!(rolled.outside.len(), MAX_STATUS_OUTSIDE);
    assert_eq!(rolled.outside_omitted, 5);
    assert_eq!(rolled.outside[0].name, "x000");
}

#[test]
fn uncounted_records_are_counted_not_shown() {
    let checks = checks_of(FILE);
    let mut loud = rec("lint", CheckState::Failed, NOW - 5);
    loud.actor = STRANGER;
    let mut louder = rec("lint", CheckState::Passed, NOW - 4);
    louder.actor = STRANGER;

    // 1. Only strangers' records: nothing counts, the check is missing, both are counted.
    let rolled = roll(&checks, &[loud.clone(), louder.clone()]);
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Missing);
    assert!(lint.record.is_none());
    assert_eq!(lint.uncounted, 2);

    // 2. A stranger's later record neither replaces a granted one nor shows.
    let rolled = roll(&checks, &[rec("lint", CheckState::Passed, NOW - 9), loud]);
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Passed);
    assert_eq!(lint.record.as_ref().unwrap().at, NOW - 9);
    assert_eq!(lint.uncounted, 1);
    let shown = serde_json::to_string(&rolled.checks).unwrap();
    assert!(!shown.contains(STRANGER), "{shown}");
}

#[test]
fn no_access_file_counts_nothing() {
    let checks = checks_of(FILE);
    let mut run = Run::new(&checks);
    run.granted = &[];
    let held = records(&checks, &all_passed(NOW - 5));
    let rolled = run.over(&held);
    assert_eq!(
        states(&rolled),
        [CheckStatusState::Missing; 3],
        "{:?}",
        rolled.checks
    );
    assert_eq!(rolled.verdict, CheckVerdict::Pending);
    for check in &rolled.checks {
        assert_eq!((check.uncounted, check.record.is_none()), (1, true));
    }
}

#[test]
fn keys_computed_once_per_call() {
    // `unit` needs `build`; `deep` needs both; `wide` needs `deep` and `build`. Each reads a.txt,
    // so each resolution of inputs lists the root once.
    let file = r#"version = 1
[check.build]
argv = ["x"]
inputs = ["a.txt"]
[check.unit]
argv = ["x"]
inputs = ["a.txt"]
needs = ["build"]
[check.deep]
argv = ["x"]
inputs = ["a.txt"]
needs = ["build", "unit"]
[check.wide]
argv = ["x"]
inputs = ["a.txt"]
needs = ["build", "deep"]
"#;
    let checks = checks_of(file);
    let tree = Counted {
        lists: Cell::new(0),
    };
    let counts = |_: &str, _: &str| true;
    let held = Mem(Vec::new());
    let asked = Asked {
        tree: &tree,
        root: self::tree(),
        checks: &checks,
        target: None,
        require: None,
        stage: CheckStage::BeforeLand,
        held: &held,
        counts: &counts,
        retention_days: DEFAULT_RETENTION_DAYS,
        now: NOW,
    };
    let rolled = roll_up(&asked).expect("a roll-up");
    assert_eq!(rolled.checks.len(), 4);
    assert_eq!(
        tree.lists.get(),
        4,
        "one resolution of inputs for each of the four checks, whatever needs it"
    );
}

#[test]
fn a_check_whose_need_is_outside_the_file_fails_the_roll_up() {
    let checks = checks_of("version = 1\n[check.a]\nargv = [\"x\"]\nneeds = [\"gone\"]\n");
    let tree = Counted {
        lists: Cell::new(0),
    };
    let counts = |_: &str, _: &str| true;
    let held = Mem(Vec::new());
    let asked = Asked {
        tree: &tree,
        root: self::tree(),
        checks: &checks,
        target: None,
        require: None,
        stage: CheckStage::BeforeLand,
        held: &held,
        counts: &counts,
        retention_days: DEFAULT_RETENTION_DAYS,
        now: NOW,
    };
    let refused = roll_up(&asked).err().expect("refused");
    assert_eq!(refused.code, ErrorCode::CheckFile.as_str());
}

#[test]
fn the_set_of_states_is_closed() {
    // Every final state is named by the roll-up; pending is the one that is not final.
    let finals: BTreeSet<&str> = CheckState::ALL
        .iter()
        .filter(|state| state.is_final())
        .map(|state| state.as_str())
        .collect();
    assert_eq!(finals.len(), 6);
    for state in CheckState::ALL.iter().filter(|state| state.is_final()) {
        assert!(final_state(*state).is_ok());
    }
}

/// A file of one check, `unit`, that sets `max_age_s` to `max_age` (none when `None`).
fn aging_unit(max_age: Option<u64>) -> Vec<Check> {
    let age = max_age.map_or_else(String::new, |max| format!("max_age_s = {max}\n"));
    checks_of(&format!("version = 1\n[check.unit]\nargv = [\"x\"]\n{age}"))
}

/// The roll-up of `recs` (recorded for the tree's checks) of `tree_checks`, with `target`'s file.
fn against(tree_checks: &[Check], target: &[Check], recs: &[Rec]) -> Rolled {
    let mut run = Run::new(tree_checks);
    run.target = Some(target);
    run.over(&records(tree_checks, recs))
}

#[test]
fn with_a_target_the_stricter_max_age_rules() {
    let old_pass = [rec("unit", CheckState::Passed, NOW - 500)];

    // 1. A tree that raises `max_age_s` over the target's still sees the pass expire at the
    // target's value.
    let (tree_file, target) = (aging_unit(Some(1_000)), aging_unit(Some(100)));
    let rolled = against(&tree_file, &target, &old_pass);
    let unit = of(&rolled, "unit");
    assert_eq!(unit.state, CheckStatusState::Expired);
    assert_eq!(unit.expired_by, Some(CheckExpiredBy::MaxAge));
    assert_eq!(unit.max_age_s, Some(100));
    assert_ne!(rolled.verdict, CheckVerdict::Passed);

    // 2. A tree that sets none where the target sets one uses the target's.
    let rolled = against(&aging_unit(None), &target, &old_pass);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Expired);
    assert_eq!(of(&rolled, "unit").max_age_s, Some(100));

    // 3. The smaller wins when the tree's is smaller.
    let seventy = [rec("unit", CheckState::Passed, NOW - 70)];
    let rolled = against(&aging_unit(Some(50)), &target, &seventy);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Expired);
    assert_eq!(of(&rolled, "unit").max_age_s, Some(50));

    // 4. Only the tree sets one: the tree's.
    let rolled = against(&aging_unit(Some(100)), &aging_unit(None), &old_pass);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Expired);
    assert_eq!(of(&rolled, "unit").max_age_s, Some(100));

    // 5. Neither sets one: no aging. And without a target the tree's own rules, however loose.
    let rolled = against(&aging_unit(None), &aging_unit(None), &old_pass);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Passed);
    assert_eq!(of(&rolled, "unit").max_age_s, None);
    let loose = aging_unit(Some(1_000));
    let rolled = roll(&loose, &old_pass);
    assert_eq!(of(&rolled, "unit").state, CheckStatusState::Passed);
    assert_eq!(of(&rolled, "unit").max_age_s, Some(1_000));
}

#[test]
fn definition_changed_is_for_a_check_in_both_files_whose_definition_differs() {
    let file = |argv: &str| checks_of(&format!("version = 1\n[check.lint]\nargv = [\"{argv}\"]\n"));
    let flag = |tree_file: &[Check], target: &[Check]| {
        let rolled = against(tree_file, target, &[]);
        let lint = of(&rolled, "lint");
        let json = serde_json::to_value(lint).unwrap();
        assert_eq!(
            json.get("definition_changed").is_some(),
            lint.definition_changed,
            "left out of the JSON exactly when false: {json}"
        );
        (lint.definition_changed, rolled.verdict)
    };

    // 1. The same definition: no flag. 2. A different one: the flag, and the verdict is no
    // different for it.
    let same = file("x");
    assert_eq!(flag(&same, &same), (false, CheckVerdict::Pending));
    assert_eq!(flag(&file("y"), &same), (true, CheckVerdict::Pending));

    // 3. A check only the tree defines is new, not changed.
    let target = checks_of("version = 1\n[check.other]\nargv = [\"x\"]\n");
    let rolled = against(&same, &target, &[]);
    assert!(!of(&rolled, "lint").definition_changed);
    assert_eq!(rolled.removed, ["other"]);

    // 4. Without a target there is nothing to differ from.
    let rolled = Run::new(&same).over(&records(&same, &[]));
    assert!(!of(&rolled, "lint").definition_changed);
}

#[test]
fn retention_is_by_the_records_own_time_never_completed_at() {
    let checks = checks_of(FILE);
    // A pass, then a failure recorded now that claims to have completed before retention began.
    let mut ancient = rec("lint", CheckState::Failed, NOW - 5);
    ancient.completed_at = NOW - 100 * DAY;
    let rolled = roll(
        &checks,
        &[rec("lint", CheckState::Passed, NOW - 1_000), ancient],
    );
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Failed);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
    // Its age still counts from `completed_at`.
    let age = u64::try_from(100 * DAY).unwrap();
    assert_eq!(lint.record.as_ref().unwrap().age_s, age);

    // A record past retention by its own time leaves, whatever it says of completion.
    let mut claims_recent = rec("lint", CheckState::Failed, NOW - 91 * DAY);
    claims_recent.completed_at = NOW - 1;
    let rolled = roll(
        &checks,
        &[rec("lint", CheckState::Passed, NOW - 1_000), claims_recent],
    );
    assert_eq!(of(&rolled, "lint").state, CheckStatusState::Passed);
}

#[test]
fn a_recorder_granted_now_counts_whenever_it_recorded() {
    // The roll-up knows the access file as it is now and no history of it: a record by an actor
    // granted now counts, by design.
    let checks = checks_of(FILE);
    let mut late = rec("lint", CheckState::Passed, NOW - 5);
    late.actor = "ci/late";
    let held = records(&checks, &[late]);
    let mut run = Run::new(&checks);
    assert_eq!(
        of(&run.over(&held), "lint").state,
        CheckStatusState::Missing
    );
    run.granted = &[GRANTED, "ci/late"];
    assert_eq!(of(&run.over(&held), "lint").state, CheckStatusState::Passed);
}

#[test]
fn a_check_moved_or_renamed_in_the_tree_is_removed_against_the_target() {
    let target = checks_of("version = 1\n[check.lint]\nargv = [\"x\"]\n");
    for (what, name, text) in [
        (
            "moved",
            "lint",
            "version = 1\n[check.lint]\nargv = [\"x\"]\nstages = [\"manual\"]\n",
        ),
        (
            "renamed",
            "lint2",
            "version = 1\n[check.lint2]\nargv = [\"x\"]\n",
        ),
    ] {
        let tree_file = checks_of(text);
        let passed = [rec(name, CheckState::Passed, NOW - 5)];
        let rolled = against(&tree_file, &target, &passed);
        assert_eq!(rolled.removed, ["lint"], "{what}");
        assert_eq!(rolled.verdict, CheckVerdict::Failed, "{what}");
    }
}

#[test]
fn every_final_failure_alone_is_a_failed_verdict() {
    let checks = checks_of("version = 1\n[check.lint]\nargv = [\"x\"]\n");
    for (bad, state) in [
        (CheckState::Error, CheckStatusState::Error),
        (CheckState::Cancelled, CheckStatusState::Cancelled),
        (CheckState::TimedOut, CheckStatusState::TimedOut),
    ] {
        let rolled = roll(&checks, &[rec("lint", bad, NOW - 1)]);
        assert_eq!(of(&rolled, "lint").state, state, "{bad:?}");
        assert_eq!(rolled.verdict, CheckVerdict::Failed, "{bad:?}");
    }
}

#[test]
fn the_newest_final_of_thousands_of_records_wins() {
    let checks = checks_of("version = 1\n[check.lint]\nargv = [\"x\"]\n");
    // 3,000 records under one key, alternating, the newest a failure after a pass.
    let recs: Vec<Rec> = (0..3_000_i64)
        .map(|at| {
            let state = if at % 2 == 0 {
                CheckState::Passed
            } else {
                CheckState::Failed
            };
            rec("lint", state, NOW - 10_000 + at)
        })
        .collect();
    let rolled = roll(&checks, &recs);
    let lint = of(&rolled, "lint");
    assert_eq!(lint.state, CheckStatusState::Failed);
    assert_eq!(lint.record.as_ref().unwrap().at, NOW - 10_000 + 2_999);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
    // A pass after all of them wins in turn.
    let mut more = recs;
    more.push(rec("lint", CheckState::Passed, NOW - 1));
    assert_eq!(roll(&checks, &more).verdict, CheckVerdict::Passed);
}

/// Two before-land checks, `a` and `b`, that read the whole tree.
const AB: &str = "version = 1\n[check.a]\nargv = [\"x\"]\n[check.b]\nargv = [\"x\"]\n";

/// The names `names` as the list the store's rules require.
fn required(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// A roll-up of `checks` where the rules require `names`, over `recs` (which may name checks of
/// `defs` too, that the roll-up is not given: results from outside the file).
fn by_rules(checks: &[Check], names: &[&str], defs: &[Check], recs: &[Rec]) -> Rolled {
    let list = required(names);
    let mut run = Run::new(checks);
    run.require = Some(list.as_slice());
    let mut all = checks.to_vec();
    all.extend_from_slice(defs);
    run.over(&records(&all, recs))
}

/// A record of the outside result `name` on this tree, under its outside key, with no definition.
fn outside_rec(name: &'static str, state: CheckState, ts: i64) -> Rec {
    let mut out = rec(name, state, ts);
    out.key = Some(outside_key(tree_root(), name).expect("a key"));
    out.definition = Def::None;
    out
}

/// A file that defines `names`, so that [`records`] can describe their results.
fn ghosts(names: &[&str]) -> Vec<Check> {
    let mut text = "version = 1\n".to_owned();
    for name in names {
        let _ = writeln!(text, "[check.{name}]\nargv = [\"x\"]");
    }
    checks_of(&text)
}

/// A file of the one check `a`.
const A: &str = "version = 1\n[check.a]\nargv = [\"x\"]\n";

#[test]
fn rules_require_only_their_names() {
    let checks = checks_of(AB);
    let recs = [
        rec("a", CheckState::Passed, NOW - 5),
        rec("b", CheckState::Failed, NOW - 5),
    ];
    let rolled = by_rules(&checks, &["a"], &[], &recs);
    assert_eq!(rolled.checks.len(), 2);
    assert!(of(&rolled, "a").required);
    assert_eq!(of(&rolled, "a").state, CheckStatusState::Passed);
    assert!(!of(&rolled, "b").required);
    assert_eq!(of(&rolled, "b").state, CheckStatusState::Failed);
    assert_eq!(rolled.verdict, CheckVerdict::Passed);

    // A required check that failed fails it; one that is missing leaves it pending; a
    // not-required one that is missing changes nothing.
    let failing = by_rules(&checks, &["b"], &[], &recs);
    assert_eq!(failing.verdict, CheckVerdict::Failed);
    let waiting = by_rules(&checks, &["a", "b"], &[], &recs[..1]);
    assert_eq!(waiting.verdict, CheckVerdict::Pending);
    let quiet = by_rules(&checks, &["a"], &[], &recs[..1]);
    assert_eq!(of(&quiet, "b").state, CheckStatusState::Missing);
    assert_eq!(quiet.verdict, CheckVerdict::Passed);
}

#[test]
fn rules_required_count_is_the_list() {
    let checks = checks_of(AB);
    let recs = [rec("a", CheckState::Passed, NOW - 5)];
    let rolled = by_rules(&checks, &["a"], &[], &recs);
    assert_eq!(rolled.required_count, 1);
    assert_eq!(rolled.required_by, CheckRequiredBy::Rules);

    // Without rules: every check of the stage, by the stage.
    let plain = roll(&checks, &recs);
    assert_eq!(plain.required_count, 2);
    assert_eq!(plain.required_by, CheckRequiredBy::Stage);
    assert!(plain.checks.iter().all(|check| check.required));
}

#[test]
fn required_name_removed_from_the_tree_fails() {
    let tree_file = checks_of("version = 1\n[check.b]\nargv = [\"x\"]\n");
    let target = checks_of(AB);
    let list = required(&["a"]);
    let mut run = Run::new(&tree_file);
    run.target = Some(target.as_slice());
    run.require = Some(list.as_slice());
    let rolled = run.over(&records(
        &tree_file,
        &[rec("b", CheckState::Passed, NOW - 5)],
    ));
    assert_eq!(rolled.removed, ["a"]);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
    assert_eq!(rolled.required_count, 1);
    // The removed name is not judged as an outside result too.
    assert!(rolled.checks.iter().all(|check| check.name != "a"));
}

#[test]
fn unrequired_removal_does_not_fail() {
    let tree_file = checks_of(A);
    let target = checks_of("version = 1\n[check.a]\nargv = [\"x\"]\n[check.c]\nargv = [\"x\"]\n");
    let list = required(&["a"]);
    let mut run = Run::new(&tree_file);
    run.target = Some(target.as_slice());
    run.require = Some(list.as_slice());
    let rolled = run.over(&records(
        &tree_file,
        &[rec("a", CheckState::Passed, NOW - 5)],
    ));
    assert_eq!(rolled.removed, ["c"]);
    assert_eq!(rolled.verdict, CheckVerdict::Passed);
}

#[test]
fn outside_required_name_judged_under_its_outside_key() {
    let checks = checks_of(A);
    let defs = ghosts(&["ext"]);

    // 1. A counted pass under this tree's outside key.
    let key = outside_key(tree_root(), "ext").expect("a key");
    let passed = [
        rec("a", CheckState::Passed, NOW - 5),
        outside_rec("ext", CheckState::Passed, NOW - 5),
    ];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &passed);
    let ext = of(&rolled, "ext");
    assert_eq!(ext.state, CheckStatusState::Passed);
    assert!(ext.required && ext.outside && !ext.reused);
    assert_eq!(ext.definition_digest, "");
    assert_eq!(ext.key, hex(&key));
    assert_eq!(ext.max_age_s, None);
    assert!(ext.record.is_some());
    assert!(!of(&rolled, "a").outside);
    assert_eq!(rolled.verdict, CheckVerdict::Passed);

    // 2. A pass under another tree's outside key is under a different key: it does not count.
    let mut other = outside_rec("ext", CheckState::Passed, NOW - 5);
    other.key = Some(outside_key([2; 32], "ext").expect("a key"));
    other.tree = other_tree();
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &[passed[0].clone(), other]);
    let ext = of(&rolled, "ext");
    assert_eq!(ext.state, CheckStatusState::Missing);
    assert_eq!(ext.waits_on, Some(CheckWaitsOn::Record));
    assert_eq!(rolled.verdict, CheckVerdict::Pending);

    // 3. None at all.
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &passed[..1]);
    assert_eq!(of(&rolled, "ext").state, CheckStatusState::Missing);
    assert_eq!(rolled.verdict, CheckVerdict::Pending);

    // 4. A failure fails the verdict; the latest final one stands.
    let failed = [
        rec("a", CheckState::Passed, NOW - 5),
        outside_rec("ext", CheckState::Passed, NOW - 50),
        outside_rec("ext", CheckState::Failed, NOW - 5),
    ];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &failed);
    assert_eq!(of(&rolled, "ext").state, CheckStatusState::Failed);
    assert_eq!(rolled.verdict, CheckVerdict::Failed);
}

#[test]
fn outside_required_pending_and_clock() {
    let checks = checks_of(A);
    let defs = ghosts(&["ext"]);
    let a = rec("a", CheckState::Passed, NOW - 5);

    // A counted pending one of this tree: pending, with how long.
    let pending = [a.clone(), outside_rec("ext", CheckState::Pending, NOW - 20)];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &pending);
    let ext = of(&rolled, "ext");
    assert_eq!(ext.state, CheckStatusState::Pending);
    assert_eq!(ext.waiting_s, Some(20));
    assert_eq!(ext.waits_on, Some(CheckWaitsOn::Record));
    assert_eq!(rolled.verdict, CheckVerdict::Pending);

    // A pending one never shadows a final one.
    let both = [
        a.clone(),
        outside_rec("ext", CheckState::Passed, NOW - 30),
        outside_rec("ext", CheckState::Pending, NOW - 20),
    ];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &both);
    assert_eq!(of(&rolled, "ext").state, CheckStatusState::Passed);

    // A final one recorded past now + 300 is expired by the clock, never a pass.
    let future = [
        a.clone(),
        outside_rec("ext", CheckState::Passed, NOW + CLOCK_SKEW_S + 1),
    ];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &future);
    let ext = of(&rolled, "ext");
    assert_eq!(ext.state, CheckStatusState::Expired);
    assert_eq!(ext.expired_by, Some(CheckExpiredBy::Clock));
    assert_eq!(rolled.verdict, CheckVerdict::Pending);

    // At the skew itself it still counts.
    let edge = [
        a,
        outside_rec("ext", CheckState::Passed, NOW + CLOCK_SKEW_S),
    ];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &edge);
    assert_eq!(of(&rolled, "ext").state, CheckStatusState::Passed);
}

#[test]
fn outside_list_leaves_out_required_names() {
    let checks = checks_of(A);
    let defs = ghosts(&["ext", "other"]);
    let recs = [
        rec("a", CheckState::Passed, NOW - 5),
        outside_rec("ext", CheckState::Passed, NOW - 5),
        outside_rec("other", CheckState::Passed, NOW - 5),
    ];
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &recs);
    let names: Vec<&str> = rolled.outside.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["other"]);

    // Without the rule both are listed, and neither is required.
    let plain = Run::new(&checks).over(&records(&[checks.clone(), defs].concat(), &recs));
    let names: Vec<&str> = plain.outside.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["ext", "other"]);
}

#[test]
fn uncounted_required_is_missing() {
    let checks = checks_of(A);
    let defs = ghosts(&["ext"]);
    let mut by_stranger = rec("a", CheckState::Passed, NOW - 5);
    by_stranger.actor = STRANGER;
    let mut outside = outside_rec("ext", CheckState::Passed, NOW - 5);
    outside.actor = STRANGER;
    let rolled = by_rules(&checks, &["a", "ext"], &defs, &[by_stranger, outside]);
    for name in ["a", "ext"] {
        let check = of(&rolled, name);
        assert_eq!(check.state, CheckStatusState::Missing, "{name}");
        assert_eq!(check.uncounted, 1, "{name}");
        assert!(check.record.is_none(), "{name}");
    }
    assert_eq!(rolled.verdict, CheckVerdict::Pending);
}

/// The roll-up of `tree_file` against `target`, the rules requiring `names` (none: no rule).
fn introduced(tree_file: &[Check], target: &[Check], names: Option<&[&str]>) -> Rolled {
    let list = names.map(required);
    let mut run = Run::new(tree_file);
    run.target = Some(target);
    run.require = list.as_deref();
    run.over(&records(tree_file, &[]))
}

#[test]
fn a_required_check_the_change_defines_itself_is_a_changed_definition() {
    let tree_file = checks_of(AB);
    let target = checks_of(A);

    // 1. Required, defined by the tree and not by the target: changed. `a` is the same in both.
    let rolled = introduced(&tree_file, &target, Some(&["a", "b"]));
    assert!(of(&rolled, "b").definition_changed);
    assert!(!of(&rolled, "a").definition_changed);

    // 2. The same name not required: nothing changes for it.
    let rolled = introduced(&tree_file, &target, Some(&["a"]));
    assert!(!of(&rolled, "b").definition_changed);

    // 3. Without a rule (the stage requires every check) it is the old behaviour.
    let rolled = introduced(&tree_file, &target, None);
    assert!(!of(&rolled, "b").definition_changed);

    // 4. Defined identically in both files: not changed, whatever is required.
    let rolled = introduced(&tree_file, &tree_file, Some(&["a", "b"]));
    assert!(!of(&rolled, "a").definition_changed && !of(&rolled, "b").definition_changed);

    // 5. Without a target there is nothing to differ from.
    let list = required(&["a", "b"]);
    let mut run = Run::new(&tree_file);
    run.require = Some(list.as_slice());
    let rolled = run.over(&records(&tree_file, &[]));
    assert!(!of(&rolled, "b").definition_changed);
}

#[test]
fn a_required_name_defined_only_for_another_stage_is_outside_and_never_passes() {
    let tree_file = checks_of(
        "version = 1\n[check.a]\nargv = [\"x\"]\n[check.m]\nargv = [\"x\"]\nstages = [\"manual\"]\n",
    );
    let recs = [
        rec("a", CheckState::Passed, NOW - 5),
        rec("m", CheckState::Passed, NOW - 5),
    ];
    let rolled = by_rules(&tree_file, &["a", "m"], &[], &recs);

    // It is judged as a result from outside the file, and a pass of its check for the other stage
    // is not one for this.
    let m = of(&rolled, "m");
    assert!(m.required && m.outside);
    assert_eq!(m.state, CheckStatusState::Missing);
    assert_eq!(m.waits_on, Some(CheckWaitsOn::Record));
    assert_ne!(rolled.verdict, CheckVerdict::Passed);
    assert_eq!(rolled.verdict, CheckVerdict::Pending);
    // A check file does define it, so it carries no "defined nowhere" note.
    assert_eq!(m.note, None);
}

#[test]
fn a_required_name_no_check_file_defines_carries_a_note() {
    let checks = checks_of(A);
    let rolled = by_rules(&checks, &["a", "ext"], &[], &[]);
    let note = of(&rolled, "ext").note.as_deref().expect("a note");
    assert!(note.contains("ext is defined in no check file"), "{note}");
    assert!(note.contains("cannot be recorded yet"), "{note}");
    assert_eq!(of(&rolled, "a").note, None);

    // A name the target's file defines (removed) is judged nowhere, and one only the target
    // defines for another stage has a definition in a file too.
    let target = checks_of(
        "version = 1\n[check.a]\nargv = [\"x\"]\n[check.t]\nargv = [\"x\"]\nstages = [\"manual\"]\n",
    );
    let list = required(&["a", "t"]);
    let mut run = Run::new(&checks);
    run.target = Some(target.as_slice());
    run.require = Some(list.as_slice());
    let rolled = run.over(&records(&checks, &[]));
    assert_eq!(of(&rolled, "t").note, None);
}

#[test]
fn removed_required_lists_the_removals_that_count() {
    let tree_file = checks_of(A);
    let target = checks_of(
        "version = 1\n[check.a]\nargv = [\"x\"]\n[check.b]\nargv = [\"x\"]\n[check.c]\nargv = [\"x\"]\n",
    );

    // With a rule: only those it lists.
    let list = required(&["a", "b"]);
    let mut run = Run::new(&tree_file);
    run.target = Some(target.as_slice());
    run.require = Some(list.as_slice());
    let rolled = run.over(&records(&tree_file, &[]));
    assert_eq!(rolled.removed, ["b", "c"]);
    assert_eq!(rolled.removed_required, ["b"]);

    // Without one: every removed check.
    let rolled = against(&tree_file, &target, &[]);
    assert_eq!(rolled.removed, ["b", "c"]);
    assert_eq!(rolled.removed_required, ["b", "c"]);
}
