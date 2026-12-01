//! The landing gate (M7-C2): the one way every writer onto a ref asks the store's `rules.toml`
//! whether the ref may move, made per request ([`LandGate::new`]).
//!
//! ```text
//!   land, revert ──────── seal_fn ──► each attempt's tree judged for the target, outside every
//!                                     lock, then signed when signing.toml asks; the land then
//!                                     publishes exactly that changeset or nothing, never
//!                                     relocated: a target that moved is merged and judged again
//!   queue publish ──────── admit ───► the chain's tip tree judged before its exact publish
//!   land group, ref set, ref txn, ref delete, commit --advance, git import, op undo, a push,
//!   a sync (at its start and at its move of main), a clone ─── closed ──► checks_required onto a
//!                                     marked ref
//! ```
//!
//! A judgement is `check status --tree <tree> --target <ref>`'s roll-up for the rule's stage
//! ([`status_given`]), and nothing else: the gate decides only what a land does with its answer,
//! never which checks are required, which result is the latest, or whether one passed.
//!
//! The file is read once per gate, the first time it is asked anything, and every judgement of the
//! gate is made with that reading, passed to the roll-up, which does not read the file again. An
//! invalid file, or a path there that does not read, refuses every writer the gate is asked about,
//! whichever ref it names, for the gate's whole life: the gate fails closed. No file, or no
//! `[[target]]` that names the ref, is no rule, and the writer goes on as it does without one.
//! Nothing bypasses the gate: the operator's way out is editing `rules.toml`.

use std::cell::{OnceCell, RefCell};

use serde_json::{Map, Value};
use swarmops_api::{
    CheckStatusReq, CheckStatusResp, CheckStatusState, CheckVerdict, ErrorCode, LandAdmittedOut,
    OpError,
};
use swarmops_core::{Changeset, ChangesetId, TreeId};
use swarmops_repo::land::{Seal, SealFn, SealRefused};

use super::rules::{DefinitionChange, Rules, TargetRule};
use super::status::{Given, status_given};
use super::wait::{capped, is_final, word};
use crate::local::{Resolved, now_secs};
use crate::serve::refused;
use crate::{LocalOps, error};

/// What the gate found of a tree for a target ([`LandGate::judge_at`]).
#[derive(Debug)]
pub(crate) enum Judgement {
    /// Every required result passed: the records that admit it, one per required check; none
    /// onto a target no rule marks.
    Passed(Vec<LandAdmittedOut>),
    /// A required result is missing, pending or expired: `E_CHECK_PENDING` `checks_pending`.
    Pending(OpError),
    /// A required result failed, or a required check was removed: `E_CHECK_FAILED`
    /// `checks_failed`.
    Failed(OpError),
    /// The land is refused whatever its results say: `E_POLICY_DENIED` (`results_uncounted`,
    /// `definition_changed`, `no_required_result`).
    Refused(OpError),
}

/// The landing gate of one request: see [the module documentation](self).
pub(crate) struct LandGate<'a> {
    /// The store's operations.
    ops: &'a LocalOps,
    /// The file as the gate first read it ([`LandGate::reading`]): unset until it is read, then
    /// `None` for no file, or the refusal of a path that does not read as a valid file.
    read: OnceCell<Result<Option<Rules>, OpError>>,
    /// What the last judgement a seal of the gate's passed admitted ([`LandGate::admitted`]).
    admitted: RefCell<Vec<LandAdmittedOut>>,
    /// The time [`LandGate::admit`] judges at, in Unix seconds: the clock's ([`now_secs`]) unless
    /// a test gives one (`LandGate::at`).
    now: Option<i64>,
}

impl<'a> LandGate<'a> {
    /// The gate of a request on the store `ops` serves; it has read nothing yet.
    pub(crate) fn new(ops: &'a LocalOps) -> LandGate<'a> {
        LandGate {
            ops,
            read: OnceCell::new(),
            admitted: RefCell::new(Vec::new()),
            now: None,
        }
    }

    /// [`LandGate::new`] whose admissions and seals judge at `now`, a test's time.
    #[cfg(test)]
    pub(crate) fn at(ops: &'a LocalOps, now: i64) -> LandGate<'a> {
        LandGate {
            now: Some(now),
            ..LandGate::new(ops)
        }
    }

    /// The file as the gate first read it: read the first time the gate is asked and kept for its
    /// life; `None` for no file. A file that did not read is its refusal every time.
    fn reading(&self) -> Result<Option<&Rules>, OpError> {
        let read = self.read.get_or_init(|| Rules::load(self.ops));
        match read {
            Ok(rules) => Ok(rules.as_ref()),
            Err(refused) => Err(refused.clone()),
        }
    }

    /// The rule for the ref `target`: `None` with no file, or with no `[[target]]` that names it.
    /// A file that does not read is its refusal (`rules_file_invalid`, or the store's I/O
    /// refusal), whatever ref is asked about.
    pub(crate) fn rule(&self, target: &str) -> Result<Option<TargetRule>, OpError> {
        Ok(self
            .reading()?
            .and_then(|rules| rules.rule(target).cloned()))
    }

    /// Whether the rules mark any ref at all. A file that does not read is its refusal.
    pub(crate) fn marks_any(&self) -> Result<bool, OpError> {
        Ok(self.reading()?.is_some_and(Rules::marks_any))
    }

    /// The judgement of `tree` landed onto `target` at `now` (Unix seconds): with no rule,
    /// `Passed` with nothing admitted; with one, the roll-up of `check status --tree <tree>
    /// --target <target> --stage <the rule's stage>`, the target's check file read from `onto`
    /// (the head the land merged onto) when given, else from what the ref names now. A roll-up
    /// that cannot be made is its error: the land is refused with it, never admitted.
    pub(crate) fn judge_at(
        &self,
        target: &str,
        tree: TreeId,
        onto: Option<ChangesetId>,
        now: i64,
    ) -> Result<Judgement, OpError> {
        // 1. The rule, from the gate's one reading.
        let rules = self.reading()?;
        let Some(rule) = rules.and_then(|rules| rules.rule(target)) else {
            return Ok(Judgement::Passed(Vec::new()));
        };

        // 2. One roll-up, with that reading: the file is not read again.
        let mut req = CheckStatusReq::new();
        req.tree = Some(tree.to_string());
        req.target = Some(target.to_owned());
        req.stage = Some(rule.stage);
        let given = Given { rules, onto };
        let resolved = Resolved::default();
        let resp = status_given(&self.ops.recording(&resolved), req, now, &given)?;

        // 3. What the land does with its answer.
        Ok(judgement(target, rule, &resp))
    }

    /// [`LandGate::judge_at`] at the clock's time ([`now_secs`], whose test hook is
    /// `SWARMOPS_TEST_NOW`): the records that admit `tree`
    /// onto `target`, or the judgement's error.
    pub(crate) fn admit(
        &self,
        target: &str,
        tree: TreeId,
        onto: Option<ChangesetId>,
    ) -> Result<Vec<LandAdmittedOut>, OpError> {
        let now = self.now.unwrap_or_else(now_secs);
        match self.judge_at(target, tree, onto, now)? {
            Judgement::Passed(admitted) => Ok(admitted),
            Judgement::Pending(e) | Judgement::Failed(e) | Judgement::Refused(e) => Err(e),
        }
    }

    /// Refuses `op`, a writer the gate does not judge, onto the ref `target` when the rules mark
    /// it: `E_POLICY_DENIED` `checks_required` (`details.ref`, `details.op`). A file that does not
    /// read refuses it whatever the ref.
    pub(crate) fn closed(&self, target: &str, op: &'static str) -> Result<(), OpError> {
        match self.rule(target)? {
            Some(_) => Err(checks_required(target, op)),
            None => Ok(()),
        }
    }

    /// The seal of a land onto `target`: `signing` unchanged when no rule marks the target; onto
    /// a marked one, a seal that judges each attempt's unsigned changeset, its tree onto its first
    /// parent ([`LandGate::admit`]), keeps what admitted it ([`LandGate::admitted`]), and then
    /// seals it with `signing` when given, else with the identity seal, which leaves the
    /// changeset as it is. A judgement that does not pass refuses the seal with its error, and
    /// `signing` is not asked. A file that does not read is its refusal.
    pub(crate) fn seal_fn<'s>(
        &'s self,
        target: &str,
        signing: Option<Box<SealFn<'s>>>,
    ) -> Result<Option<Box<SealFn<'s>>>, OpError> {
        if self.rule(target)?.is_none() {
            return Ok(signing);
        }
        let target = target.to_owned();
        let mut signing = signing;
        let seal = move |unsigned: &Changeset| {
            let onto = unsigned.parents.first().copied();
            let admitted = (self.admit(&target, unsigned.root, onto)).map_err(SealRefused::new)?;
            *self.admitted.borrow_mut() = admitted;
            match signing.as_mut() {
                Some(sign) => sign(unsigned),
                None => Ok(identity(unsigned)),
            }
        };
        Ok(Some(Box::new(seal)))
    }

    /// The records the last judgement a seal of the gate passed admitted: the answer's
    /// `admitted_by` for the land that published that seal's changeset.
    pub(crate) fn admitted(&self) -> Vec<LandAdmittedOut> {
        self.admitted.borrow().clone()
    }
}

/// The seal that changes nothing: the unsigned changeset's message and extra headers, and no
/// metadata of its own, so that [`Seal::apply`] gives the same changeset, of the same id.
fn identity(unsigned: &Changeset) -> Seal {
    Seal::new(
        unsigned.message.clone(),
        unsigned.extra_headers.clone(),
        Vec::new(),
    )
}

/// What a land onto `target`, whose rule is `rule`, does with the roll-up `resp`, in this order:
/// results that cannot count refuse it; a changed definition of a required check refuses it
/// where the rule refuses changes; then the verdict decides, and only `passed` admits it.
fn judgement(target: &str, rule: &TargetRule, resp: &CheckStatusResp) -> Judgement {
    // 1. No result can count: nothing would ever admit the land.
    if let Some(off) = &resp.uncounted_because {
        return Judgement::Refused(results_uncounted(target, resp, &off.reason, &off.message));
    }

    // 2. A required check whose definition the land changes, where the rule refuses changes.
    let changed: Vec<&str> = (resp.checks.iter())
        .filter(|check| check.required && check.definition_changed)
        .map(|check| check.name.as_str())
        .collect();
    if !changed.is_empty() && rule.definition_change == DefinitionChange::Refuse {
        return Judgement::Refused(definition_changed(target, resp, &changed));
    }

    // 3. The verdict, as the roll-up gave it.
    match resp.verdict {
        CheckVerdict::Failed => Judgement::Failed(checks_failed(target, resp)),
        CheckVerdict::Pending => Judgement::Pending(checks_pending(target, resp)),
        CheckVerdict::Passed => match admitted_by(resp) {
            Ok(admitted) => Judgement::Passed(admitted),
            Err(e) => Judgement::Refused(e),
        },
        // `none` (nothing required, which a valid file cannot give), or a verdict this build does
        // not know: fail closed.
        _ => Judgement::Refused(no_required_result(target, resp)),
    }
}

/// The records of a roll-up that passed: for each required check, by name, the record shown.
/// A required check shown with no record cannot have passed, so it is `E_INTERNAL`.
fn admitted_by(resp: &CheckStatusResp) -> Result<Vec<LandAdmittedOut>, OpError> {
    (resp.checks.iter())
        .filter(|check| check.required)
        .map(|check| {
            let record = (check.record.as_ref())
                .filter(|_| check.state == CheckStatusState::Passed)
                .ok_or_else(|| {
                    error::error(
                        ErrorCode::Internal,
                        format!("the required check {} passed with no record", check.name),
                    )
                })?;
            Ok(LandAdmittedOut::new(
                check.name.clone(),
                record.stage.clone(),
                record.id.clone(),
                record.recorded_by.clone(),
                record.tree.clone(),
                record.origin.clone(),
            ))
        })
        .collect()
}

/// `details` with `ref` and `tree` of a land onto `target` judged by `resp`.
fn subject(target: &str, resp: &CheckStatusResp) -> Map<String, Value> {
    let mut details = Map::new();
    details.insert("ref".to_owned(), target.into());
    details.insert("tree".to_owned(), resp.tree.clone().into());
    details
}

/// The line that shows the roll-up a land onto `target` was judged by.
fn status_line(target: &str, resp: &CheckStatusResp) -> String {
    format!(
        "swarmops check status --tree {} --target {}",
        resp.tree,
        error::shell_word(target)
    )
}

/// `E_POLICY_DENIED` `results_uncounted`: no result recorded for the land can count, for the
/// roll-up's reason `because` (`no_access_file`, `access_file_invalid`), which says `why`.
fn results_uncounted(target: &str, resp: &CheckStatusResp, because: &str, why: &str) -> OpError {
    let message = format!("no recorded result counts for a land onto {target}: {why}");
    let mut e = refused(ErrorCode::PolicyDenied, "results_uncounted", message)
        .with_hint("the operator writes access.toml with a check grant for the recorders");
    e.details.extend(subject(target, resp));
    e.details.insert("because".to_owned(), because.into());
    e
}

/// `E_POLICY_DENIED` `definition_changed`: the land changes the definition of the required checks
/// `names` (or defines one the target's check file does not), and the rule refuses that.
fn definition_changed(target: &str, resp: &CheckStatusResp, names: &[&str]) -> OpError {
    let message = format!(
        "a land onto {target} changes the definition of the required checks {}",
        names.join(", ")
    );
    let mut e = refused(ErrorCode::PolicyDenied, "definition_changed", message).with_hint(
        "land the change to the check file first, while rules.toml does not yet require the \
         check, then add its name to require; definition_change = \"allow\" is per target, is \
         the operator's to set and stays until it is set back to refuse",
    );
    e.details.extend(subject(target, resp));
    e.details.insert("checks".to_owned(), names.into());
    e.details.insert(
        "note".to_owned(),
        "a required check the target's check file does not define yet counts as changed: land \
         the check file first, then add the name to require"
            .into(),
    );
    e
}

/// `E_CHECK_FAILED` `checks_failed`: a required result is final and not a pass, or a required
/// check was removed, as the roll-up `resp` says.
fn checks_failed(target: &str, resp: &CheckStatusResp) -> OpError {
    let failed: Vec<Value> = (resp.checks.iter())
        .filter(|check| check.required)
        .filter(|check| is_final(check.state) && check.state != CheckStatusState::Passed)
        .map(|check| {
            let mut one = Map::new();
            one.insert("name".to_owned(), check.name.clone().into());
            one.insert("state".to_owned(), word(&check.state));
            if let Some(record) = &check.record {
                one.insert("record".to_owned(), record.id.clone().into());
            }
            Value::Object(one)
        })
        .collect();
    let mut details = subject(target, resp);
    details.insert("reason".to_owned(), "checks_failed".into());
    details.insert("stage".to_owned(), word(&resp.stage));
    let (listed, omitted) = capped(failed);
    details.insert("failed".to_owned(), listed.into());
    if omitted > 0 {
        details.insert("failed_omitted".to_owned(), omitted.into());
    }
    // Only the removals the roll-up itself marks required.
    details.insert("removed".to_owned(), resp.removed_required.clone().into());
    error::error(
        ErrorCode::CheckFailed,
        format!("the required checks of {} for {target} failed", resp.tree),
    )
    .with_details(details)
    .with_hint(error::hint(status_line(target, resp)))
}

/// `E_CHECK_PENDING` `checks_pending`: a required result is missing, pending or expired, as the
/// roll-up `resp` says.
fn checks_pending(target: &str, resp: &CheckStatusResp) -> OpError {
    let waiting: Vec<Value> = (resp.checks.iter())
        .filter(|check| check.required && !is_final(check.state))
        .map(|check| {
            let mut one = Map::new();
            one.insert("name".to_owned(), check.name.clone().into());
            one.insert("state".to_owned(), word(&check.state));
            if let Some(note) = &check.note {
                one.insert("note".to_owned(), note.clone().into());
            }
            Value::Object(one)
        })
        .collect();
    let mut details = subject(target, resp);
    details.insert("reason".to_owned(), "checks_pending".into());
    details.insert("stage".to_owned(), word(&resp.stage));
    let (listed, omitted) = capped(waiting);
    details.insert("waiting".to_owned(), listed.into());
    if omitted > 0 {
        details.insert("waiting_omitted".to_owned(), omitted.into());
    }
    error::error(
        ErrorCode::CheckPending,
        format!(
            "the required checks of {} for {target} have no final passing result yet",
            resp.tree
        ),
    )
    .with_details(details)
    .with_hint(error::hint(format!(
        "record the results for the tree of your change merged onto {target}'s head, which \
         swarmops rebase <head> --onto {} makes as a changeset, then land again; {} lists what \
         is missing",
        error::shell_word(target),
        status_line(target, resp)
    )))
}

/// `E_POLICY_DENIED` `no_required_result`: the roll-up required nothing, which a valid rules file
/// cannot give, or gave a verdict this build does not know.
fn no_required_result(target: &str, resp: &CheckStatusResp) -> OpError {
    let message = format!("a land onto {target} was judged by no required result");
    let mut e = refused(ErrorCode::PolicyDenied, "no_required_result", message)
        .with_hint(error::hint(status_line(target, resp)));
    e.details.extend(subject(target, resp));
    e
}

/// `E_POLICY_DENIED` `checks_required`: `op`, a writer the landing gate does not judge, onto the
/// ref `target`, which the store's rules mark. The gate judges a land, a revert and the landing
/// queue's publish. The hint is the op's own way: a push goes to `refs/land/<target>` (a served
/// land is judged); a group lands its changes one by one, or queues them; a ref set, a commit
/// that advances or an import lands the change, or queues it; a ref delete, a ref transaction, a
/// sync, a clone and an undo name no change to land and have no step an agent can take, as the
/// rules file is the operator's.
pub(crate) fn checks_required(target: &str, op: &'static str) -> OpError {
    let message = format!(
        "{op} onto {target}: rules.toml requires recorded checks for it, and only a land, a \
         revert or the landing queue's publish is judged"
    );
    let hint = match op {
        "push" => format!(
            "push to refs/land/{target} instead: a served land is judged on the results \
             recorded for its tree"
        ),
        "land_group" => format!(
            "land the changes one by one with swarmops land, which is judged on the results \
             recorded for each tree, or queue them with swarmops queue enqueue {target} --head \
             <change>: each lands once the results recorded for its attempt's tree pass"
        ),
        "sync" | "clone" | "op_undo" | "ref_delete" | "ref_txn" => format!(
            "{target} is marked by the store's rules.toml; only an operator can change that, \
             by editing the file: there is no step for an agent to take"
        ),
        _ => format!(
            "land the change with swarmops land, which is judged on the results recorded for its \
             tree, or queue it with swarmops queue enqueue {target} --head <change>: it lands \
             once the results recorded for its attempt's tree pass"
        ),
    };
    let mut e =
        refused(ErrorCode::PolicyDenied, "checks_required", message).with_hint(error::hint(hint));
    e.details.insert("ref".to_owned(), target.into());
    e.details.insert("op".to_owned(), op.into());
    e
}

#[cfg(test)]
mod tests;
