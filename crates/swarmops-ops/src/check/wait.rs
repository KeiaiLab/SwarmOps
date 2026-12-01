//! `check wait` (M32-4): block until every required check of a tree's stage has a final result.
//!
//! ```text
//!   look = check_status ─▶ passed | none ─▶ the roll-up (narrowed to --check)
//!                          failed        ─▶ E_CHECK_FAILED (the failing checks)
//!                          pending       ─▶ timeout passed      ─▶ E_CHECK_PENDING timeout
//!                                           nothing changed for the stall ─▶ E_CHECK_PENDING stalled
//!                                           else sleep, look again
//! ```
//!
//! Each look is [`StoreOps::check_status`]: the roll-up is that one's and no other, so a wait
//! reads the results as `check status` does, at the time of the look. The tree is resolved once,
//! at the first look: every later look asks by that tree. Only the tree is pinned: the target's
//! check file, the rules file and the access file are read at each look. Every look is of every
//! required check of the stage (with a rule of the store's `rules.toml` for the target, of the
//! names it requires; the stage's other checks are listed, never waited on); the checks named
//! only narrow the answer of a pass, by [`narrow`], as `check status` does. A wait writes
//! nothing and holds no lock between looks. Time goes through a [`WaitClock`], so that a test
//! never sleeps.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use swarmops_api::{
    CheckStatusCheckOut, CheckStatusReq, CheckStatusResp, CheckStatusState, CheckVerdict,
    CheckWaitReq, ErrorCode, OpError, StoreOps,
};
use swarmops_core::bytes;

use super::status::narrow;
use super::{
    CHECK_STALL_DEFAULT_S, CHECK_WAIT_DEFAULT_S, CHECK_WAIT_MAX_S, CHECK_WAIT_POLL_MS,
    MAX_WAIT_LISTED,
};
use crate::error;

/// What a wait reads the time from, and sleeps with.
pub trait WaitClock {
    /// Time since the wait started.
    fn elapsed(&self) -> Duration;
    /// Sleeps `d` (a fake advances `elapsed` instead).
    fn sleep(&self, d: Duration);
}

/// The wall clock: [`Instant`] at [`RealClock::new`], and [`std::thread::sleep`].
pub struct RealClock {
    started: Instant,
}

impl RealClock {
    /// A clock whose time starts now.
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitClock for RealClock {
    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// What of a roll-up a change of makes the stall start again: the verdict, the checks removed,
/// and of each required check its name, state, record and uncounted results.
#[derive(PartialEq, Eq)]
struct Fingerprint {
    verdict: CheckVerdict,
    removed: Vec<String>,
    checks: Vec<(String, CheckStatusState, Option<String>, u64)>,
}

impl Fingerprint {
    fn of(resp: &CheckStatusResp) -> Self {
        Self {
            verdict: resp.verdict,
            removed: resp.removed_required.clone(),
            checks: resp
                .checks
                .iter()
                .filter(|check| check.required)
                .map(|check| {
                    let record = check.record.as_ref().map(|record| record.id.clone());
                    (check.name.clone(), check.state, record, check.uncounted)
                })
                .collect(),
        }
    }
}

/// `check wait`: looks at `store`'s roll-up for `req` until it is final, on `clock`: the roll-up
/// when it passed or nothing is required, `E_CHECK_FAILED` when it failed, `E_CHECK_PENDING` when
/// `timeout_s` passes or nothing changed for `stall_s` (the timeout is tested first). A bound
/// over [`CHECK_WAIT_MAX_S`] is `E_INVALID_ARG` (`details.reason` `timeout_s` or `stall_s`, and
/// `details.max`), before any look. The tree is resolved at the first look and asked by from then
/// on. `req.checks` narrows only the answer of a pass (and an unknown name is refused at the first
/// look): the verdict, the failing and waiting lists and the stall cover every required check.
pub fn wait(
    store: &dyn StoreOps,
    req: CheckWaitReq,
    clock: &dyn WaitClock,
) -> Result<CheckStatusResp, OpError> {
    // 1. The bounds, then what each look asks.
    let timeout_s = bounded(req.timeout_s, CHECK_WAIT_DEFAULT_S, "timeout_s")?;
    let stall_s = bounded(req.stall_s, CHECK_STALL_DEFAULT_S, "stall_s")?;
    let timeout = Duration::from_secs(timeout_s);
    let stall = Duration::from_secs(stall_s);
    let errors = Errors {
        stage_named: req.stage.is_some(),
        checks: req.checks.clone(),
        timeout_named: req.timeout_s,
        stall_named: req.stall_s,
        timeout_s,
        stall_s,
    };
    let mut status = CheckStatusReq::new();
    status.rev = req.rev;
    status.tree = req.tree;
    status.git_commit = req.git_commit;
    status.stage = req.stage;
    status.target = req.target;
    let names = req.checks;

    // 2. Look until the roll-up is final, the timeout passes or the stall is over.
    let mut last: Option<Fingerprint> = None;
    let mut stall_start = Duration::ZERO;
    let mut first = true;
    loop {
        let resp = store.check_status(status.clone())?;
        if first {
            // The names are checked as `check status` checks them, and the tree is fixed.
            narrow(resp.clone(), &names)?;
            status.rev = None;
            status.git_commit = None;
            status.tree = Some(resp.tree.clone());
            first = false;
        }
        match resp.verdict {
            CheckVerdict::Passed | CheckVerdict::None => return narrow(resp, &names),
            CheckVerdict::Failed => return Err(errors.failed(&resp)),
            // Pending, and a verdict a later build adds, is waited on.
            _ => {}
        }
        let now = clock.elapsed();
        if now >= timeout {
            return Err(errors.pending("timeout", &resp));
        }
        let fingerprint = Fingerprint::of(&resp);
        if last.as_ref() != Some(&fingerprint) {
            last = Some(fingerprint);
            stall_start = now;
        }
        if now.saturating_sub(stall_start) >= stall {
            return Err(errors.pending("stalled", &resp));
        }
        let poll = Duration::from_millis(CHECK_WAIT_POLL_MS);
        clock.sleep(poll.min(timeout.saturating_sub(now)));
    }
}

/// `given` seconds, or `default` when none, at most [`CHECK_WAIT_MAX_S`]: `E_INVALID_ARG` with
/// `details.reason` `name` and `details.max` for more.
fn bounded(given: Option<u64>, default: u64, name: &str) -> Result<u64, OpError> {
    let seconds = given.unwrap_or(default);
    if seconds <= CHECK_WAIT_MAX_S {
        return Ok(seconds);
    }
    Err(error::error(
        ErrorCode::InvalidArg,
        format!("{name} of {seconds}: at most {CHECK_WAIT_MAX_S}"),
    )
    .with_details(error::details([
        ("reason", name.into()),
        ("max", CHECK_WAIT_MAX_S.into()),
    ]))
    .with_hint(format!("pass {name} of {CHECK_WAIT_MAX_S} or less")))
}

/// Whether a check's result is final: no more records are waited for.
pub(super) fn is_final(state: CheckStatusState) -> bool {
    matches!(
        state,
        CheckStatusState::Passed
            | CheckStatusState::Failed
            | CheckStatusState::TimedOut
            | CheckStatusState::Cancelled
            | CheckStatusState::Error
            | CheckStatusState::Neutral
    )
}

/// The request's words and the bounds in force, for the errors of a wait.
struct Errors {
    stage_named: bool,
    checks: Vec<String>,
    timeout_named: Option<u64>,
    stall_named: Option<u64>,
    timeout_s: u64,
    stall_s: u64,
}

impl Errors {
    /// `E_CHECK_FAILED` for the failed roll-up `resp`.
    fn failed(&self, resp: &CheckStatusResp) -> OpError {
        let mut details = Self::subject(resp);
        details.insert("reason".to_owned(), "checks_failed".into());
        details.insert("verdict".to_owned(), "failed".into());
        list_failed(&mut details, resp);
        // Only the removals the roll-up itself marks required: no second decision here.
        details.insert("removed".to_owned(), resp.removed_required.clone().into());
        error::error(
            ErrorCode::CheckFailed,
            format!("required checks of {} failed", resp.tree),
        )
        .with_details(details)
        .with_hint(error::hint(format!(
            "swarmops check status{}",
            self.line(resp, false)
        )))
    }

    /// `E_CHECK_PENDING` for the roll-up `resp` that is still not final, for `reason`.
    fn pending(&self, reason: &str, resp: &CheckStatusResp) -> OpError {
        let notes: Vec<&str> = waiting(resp)
            .filter_map(|check| check.note.as_deref())
            .collect();
        let why = if reason == "timeout" {
            format!("still waiting after {} s", self.timeout_s)
        } else {
            format!("no result changed for {} s", self.stall_s)
        };
        let mut details = Self::subject(resp);
        details.insert("reason".to_owned(), reason.into());
        list_waiting(&mut details, resp);
        details.insert("timeout_s".to_owned(), self.timeout_s.into());
        details.insert("stall_s".to_owned(), self.stall_s.into());
        let mut hint = format!("swarmops check wait{}", self.line(resp, true));
        for note in notes {
            let _ = write!(hint, " ({note})");
        }
        if let Some(off) = &resp.uncounted_because {
            // No result can count, so no wait can end well: say why.
            details.insert("uncounted_because".to_owned(), word(off));
            let _ = write!(
                hint,
                " (no result counts: {}; see check status)",
                off.reason
            );
        }
        error::error(
            ErrorCode::CheckPending,
            format!("required checks of {} are not final: {why}", resp.tree),
        )
        .with_details(details)
        .with_hint(error::hint(hint))
    }

    /// The tree, the target when asked and the stage of `resp`, as details.
    fn subject(resp: &CheckStatusResp) -> Map<String, Value> {
        let mut details = Map::new();
        details.insert("tree".to_owned(), resp.tree.clone().into());
        if let Some(target) = &resp.target {
            details.insert("target".to_owned(), target.clone().into());
        }
        details.insert("stage".to_owned(), word(&resp.stage));
        details
    }

    /// The flags of a command line that asks what the request asked: the tree, the target, the
    /// stage, and with `bounds` (a wait to run again) the checks, the timeout and the stall named: a
    /// failure's line is of every check, as the failure is.
    fn line(&self, resp: &CheckStatusResp, bounds: bool) -> String {
        let mut line = format!(" --tree {}", resp.tree);
        if let Some(target) = &resp.target {
            let _ = write!(line, " --target {}", error::shell_word(target));
        }
        if self.stage_named {
            let stage = word(&resp.stage);
            let _ = write!(line, " --stage {}", stage.as_str().unwrap_or_default());
        }
        if bounds {
            for name in &self.checks {
                let _ = write!(line, " --check {}", error::shell_word(name));
            }
            if let Some(timeout) = self.timeout_named {
                let _ = write!(line, " --timeout {timeout}");
            }
            if let Some(stall) = self.stall_named {
                let _ = write!(line, " --stall {stall}");
            }
        }
        line
    }
}

/// The required checks of the roll-up `resp` whose result is final and not a pass, in its order.
pub(super) fn failing(resp: &CheckStatusResp) -> impl Iterator<Item = &CheckStatusCheckOut> {
    (resp.checks.iter())
        .filter(|check| check.required)
        .filter(|check| is_final(check.state) && check.state != CheckStatusState::Passed)
}

/// The required checks of the roll-up `resp` whose result is not final, in its order.
pub(super) fn waiting(resp: &CheckStatusResp) -> impl Iterator<Item = &CheckStatusCheckOut> {
    (resp.checks.iter()).filter(|check| check.required && !is_final(check.state))
}

/// `details.failed` of an `E_CHECK_FAILED` for the roll-up `resp`, `check wait`'s and the
/// landing gate's alike: each [`failing`] check's name, state and record (when shown), at most
/// [`MAX_WAIT_LISTED`], and `failed_omitted`, how many more, when there are more.
pub(super) fn list_failed(details: &mut Map<String, Value>, resp: &CheckStatusResp) {
    let all = failing(resp).map(|check| {
        let mut one = Map::new();
        one.insert("name".to_owned(), check.name.clone().into());
        one.insert("state".to_owned(), word(&check.state));
        if let Some(record) = &check.record {
            one.insert("record".to_owned(), record.id.clone().into());
        }
        Value::Object(one)
    });
    list(details, "failed", all.collect());
}

/// `details.waiting` of an `E_CHECK_PENDING` for the roll-up `resp`, `check wait`'s and the
/// landing gate's alike: each [`waiting`] check's name, state and note (when shown), at most
/// [`MAX_WAIT_LISTED`], and `waiting_omitted`, how many more, when there are more.
pub(super) fn list_waiting(details: &mut Map<String, Value>, resp: &CheckStatusResp) {
    let all = waiting(resp).map(|check| {
        let mut one = Map::new();
        one.insert("name".to_owned(), check.name.clone().into());
        one.insert("state".to_owned(), word(&check.state));
        if let Some(note) = &check.note {
            one.insert("note".to_owned(), note.clone().into());
        }
        Value::Object(one)
    });
    list(details, "waiting", all.collect());
}

/// `all` as `details[key]`, its first [`MAX_WAIT_LISTED`], and `details[key_omitted]`, how many
/// more there were, when there were more.
fn list(details: &mut Map<String, Value>, key: &str, mut all: Vec<Value>) {
    let omitted = all.len().saturating_sub(MAX_WAIT_LISTED);
    all.truncate(MAX_WAIT_LISTED);
    details.insert(key.to_owned(), all.into());
    if omitted > 0 {
        details.insert(format!("{key}_omitted"), bytes::to_u64(omitted).into());
    }
}

/// `value`'s word on the wire.
pub(super) fn word<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests;
