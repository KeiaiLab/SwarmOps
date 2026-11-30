//! `check status` (M32-3, M32-9, M32-13): the roll-up of a tree's checks for a stage, from the
//! check records the store holds.
//!
//! ```text
//!   rev | tree | git commit | head of --target ─▶ the tree ─▶ its check file ─▶ the checks of
//!                                                  the stage, each its key (needs first, once)
//!   --target ─▶ its head's check file ─▶ the checks of the stage the tree no longer has: removed
//!   one snapshot ─▶ the records under each key, and about the tree ─▶ each check's state:
//!       counted (the recorder is granted the check now) ─▶ the latest final one under the key,
//!       else the latest pending one of this tree, else a final of this tree under another key
//!       (a replaced definition), else missing ─▶ expired when too old, replaced or from the future
//!   the checks' states ─▶ the verdict: passed only when something is required and all of it passed
//! ```
//!
//! The answer is a read: the store's journal and features are not touched, no writer lock is
//! taken, and a store that holds no record yet (no `check` feature, a FORMAT below 3) answers
//! with every check `missing`. What a result is worth is decided here, at the time given to
//! [`status_at`] and nowhere else: expiry is never written.
//!
//! Which records count. A record is found by the check's key, on the tree or on any other with
//! the same key, for the stage; one recorded longer ago than the access file's `retention_days`
//! (by its own time, never its `completed_at`) is not looked at again. It counts only when its
//! recorder is granted the check now ([`Access::grants_check`]): the access file as it is at the
//! time of the read, so that a grant taken away uncounts what was recorded under it. Without a usable access file nothing counts,
//! and the answer says why (`uncounted_because`) instead of failing.

use std::collections::{BTreeMap, BTreeSet};

use swarmops_api::{
    CheckExpiredBy, CheckOutsideOut, CheckRecordState, CheckRequiredBy, CheckStage,
    CheckStatusCheckOut, CheckStatusRecordOut, CheckStatusReq, CheckStatusResp, CheckStatusState,
    CheckUncountedOut, CheckVerdict, CheckWaitsOn, ErrorCode, OpError, ResolveRevReq, RevKind,
    ShowReq, StoreOps,
};
use swarmops_core::{ChangesetId, ObjectId, TreeId};
use swarmops_repo::RepoRead;
use swarmops_repo::check::{CheckOrigin, CheckRecord, CheckState};
use swarmops_store::{FsObjectStore, SYSTEM_GIT};

use super::inputs::Tree;
use super::key::{keys_in, no_such_check, outside_key};
use super::record::{RepoTree, hex, invalid, state_out, tree_id};
use super::rules::Rules;
use super::{CLOCK_SKEW_S, Check, DEFAULT_RETENTION_DAYS, MAX_STATUS_OUTSIDE, Sources, read_from};
use crate::LocalOps;
use crate::error;
use crate::local::{Recording, Resolved, now_secs};
use crate::serve::access::Access;

/// The stage a request that names none rolls up.
const DEFAULT_STAGE: CheckStage = CheckStage::BeforeLand;

/// The ref whose head is rolled up when the request names nothing at all.
const DEFAULT_TARGET: &str = "main";

/// Seconds in a day, for retention.
const DAY_S: u64 = 86_400;

/// `check_status`, at the clock's time ([`now_secs`]).
pub(crate) fn status(ops: &Recording<'_>, req: CheckStatusReq) -> Result<CheckStatusResp, OpError> {
    status_in(ops, req, now_secs())
}

/// `check_status` at `now` (Unix seconds), on `ops`: the time a test gives.
pub fn status_at(
    ops: &LocalOps,
    req: CheckStatusReq,
    now: i64,
) -> Result<CheckStatusResp, OpError> {
    let resolved = Resolved::default();
    status_in(&ops.recording(&resolved), req, now)
}

/// `check_status` at `now`. The refusals, all the caller's (`E_INVALID_ARG`, `details.reason`):
/// more than one of the revision, the tree and the git commit (`subject`); a tree that is no full
/// id (`tree`); a git commit that is no full oid (`git_commit`); a check asked for that is
/// neither a check of the stage in the tree's file nor one removed (`no_such_check`). A git
/// commit the store holds no faithful changeset for is `E_REV_NOT_FOUND` (`git_commit_unknown`,
/// `git_commit_lossy`). A check file that does not read, or a need no key can be made of, is
/// `E_CHECK_FILE`, for the tree's file and the target's alike.
fn status_in(
    ops: &Recording<'_>,
    req: CheckStatusReq,
    now: i64,
) -> Result<CheckStatusResp, OpError> {
    // With a target, the store's rules: a file that does not read refuses the call.
    let rules = match &req.target {
        Some(_) => Rules::load(ops.ops)?,
        None => None,
    };
    let given = Given {
        rules: rules.as_ref(),
        onto: None,
    };
    status_given(ops, req, now, &given)
}

/// What a caller that judges a land read before it asks for the roll-up, so that the roll-up reads
/// none of it again ([`status_given`]).
pub(crate) struct Given<'g> {
    /// The store's rules as the caller read them, once: `None` for no file. Only read with a target.
    pub(crate) rules: Option<&'g Rules>,
    /// The changeset whose check file stands for the target's, in place of what the target's ref
    /// names now: the head a land merged onto, which it publishes onto or not at all.
    pub(crate) onto: Option<ChangesetId>,
}

/// [`status_in`] with the rules `given` holds, as read once by its caller, never read again here;
/// with `given.onto`, the target's check file is that changeset's. The refusals are
/// [`status_in`]'s.
pub(crate) fn status_given(
    ops: &Recording<'_>,
    req: CheckStatusReq,
    now: i64,
    given: &Given<'_>,
) -> Result<CheckStatusResp, OpError> {
    let stage = req.stage.unwrap_or(DEFAULT_STAGE);

    // 0. A rule that names the target for this stage gives the required list.
    let rules = given.rules.filter(|_| req.target.is_some());
    // With a rules file a target is a ref: a changeset id, a prefix or `main~0` would match no
    // rule, and read as "no rule" instead of as a request that cannot be judged.
    if let (Some(_), Some(target)) = (&rules, &req.target) {
        let store: &dyn StoreOps = ops;
        if store.resolve_rev(ResolveRevReq::new(target.as_str()))?.kind != RevKind::Ref {
            return Err(invalid(
                "target_not_a_ref",
                format!("target {target:?} is not a ref's name, and the store has a rules.toml"),
            )
            .with_hint("name a ref, such as main or release/1, not a changeset id, a prefix or a ~N revision"));
        }
    }
    let require = (rules.zip(req.target.as_deref()))
        .and_then(|(rules, target)| rules.rule(target))
        .filter(|rule| rule.stage == stage)
        .map(|rule| rule.require.as_slice());

    // 1. The tree and the changeset it came from, then one snapshot of the store.
    let subject = subject_of(ops, &req)?;
    let repo = &ops.ops.repo;
    let read = repo.snapshot().map_err(error::op)?;
    read.tree(subject.root).map_err(error::op)?;
    let files = RepoTree {
        read: &read,
        root: subject.root,
    };

    // 2. The tree's check file, and with a target the file of its head.
    let (file, version, checks) = read_from(&Sources::tree(&files))?;
    let at_target = match &req.target {
        Some(target) => {
            let head = match given.onto {
                Some(onto) => changeset_tree(ops, onto.to_string())?,
                None => changeset_of(ops, target)?,
            };
            read.tree(head.root).map_err(error::op)?;
            let target_files = RepoTree {
                read: &read,
                root: head.root,
            };
            Some(read_from(&Sources::tree(&target_files))?.2)
        }
        None => None,
    };

    // 3. Who counts, and for how long: the access file as it is now.
    let (access, retention_days, off) = match Access::load(ops.ops) {
        Ok(access) => {
            let days = access.retention_days();
            (Some(access), days, None)
        }
        Err(refusal) => {
            let reason = refusal
                .details
                .get("reason")
                .and_then(|reason| reason.as_str());
            let off = match reason {
                Some(reason @ ("no_access_file" | "access_file_invalid")) => {
                    CheckUncountedOut::new(reason, refusal.message.clone())
                }
                _ => return Err(refusal),
            };
            (None, DEFAULT_RETENTION_DAYS, Some(off))
        }
    };
    let counts = |actor: &str, name: &str| {
        access
            .as_ref()
            .is_some_and(|access| access.grants_check(actor, name))
    };

    // 4. The roll-up.
    let held = Held { read: &read };
    let asked = Asked {
        tree: &files,
        root: subject.root,
        checks: &checks,
        target: at_target.as_deref(),
        require,
        stage,
        held: &held,
        counts: &counts,
        retention_days,
        now,
    };
    let rolled = roll_up(&asked)?;

    // 5. What was asked to be listed: the verdict and the count are those of everything required.
    let mut resp = CheckStatusResp::new(
        subject.root.to_string(),
        stage,
        rolled.verdict,
        rolled.required_count,
        rolled.checks,
    );
    resp.required_by = rolled.required_by;
    resp.changeset = subject.changeset;
    resp.target = req.target;
    resp.file = file.map(str::to_owned);
    resp.version = version;
    resp.removed = rolled.removed;
    resp.removed_required = rolled.removed_required;
    resp.outside = rolled.outside;
    resp.outside_omitted = rolled.outside_omitted;
    resp.retention_days = retention_days;
    resp.uncounted_because = off;
    narrow(resp, &req.checks)
}

/// `resp` listing only the checks `names` name (all of them when `names` is empty), `narrowed` set
/// then: the verdict, the count, `removed` and the rest stay those of every required check. A
/// name that is neither a check of `resp` nor one removed is `E_INVALID_ARG` (`no_such_check`).
/// `check wait` narrows its answer through this too.
pub fn narrow(mut resp: CheckStatusResp, names: &[String]) -> Result<CheckStatusResp, OpError> {
    let wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    if let Some(unknown) = wanted.iter().find(|name| {
        !(resp.checks.iter().any(|check| check.name == **name)
            || resp.removed.iter().any(|removed| removed == **name))
    }) {
        return Err(no_such_check(unknown));
    }
    if !wanted.is_empty() {
        resp.checks
            .retain(|check| wanted.contains(check.name.as_str()));
        resp.narrowed = true;
    }
    Ok(resp)
}

/// The tree a request names, and the changeset it was read from when it names one.
struct Subject {
    /// The tree's root.
    root: TreeId,
    /// The changeset, by its full id.
    changeset: Option<String>,
}

/// The tree `req` names: its revision, its tree, its git commit, or the head of its target (of
/// `main` with none), and at most one of the first three.
fn subject_of(ops: &Recording<'_>, req: &CheckStatusReq) -> Result<Subject, OpError> {
    let given = usize::from(req.rev.is_some())
        + usize::from(req.tree.is_some())
        + usize::from(req.git_commit.is_some());
    if given > 1 {
        return Err(invalid(
            "subject",
            "give one of the revision, --tree and --git-commit, not several".to_owned(),
        ));
    }
    if let Some(tree) = &req.tree {
        let root = tree_id(tree).map_err(|_| {
            invalid(
                "tree",
                format!("tree {tree:?} is not a full id of 64 hex digits"),
            )
        })?;
        return Ok(Subject {
            root,
            changeset: None,
        });
    }
    if let Some(commit) = &req.git_commit {
        return git_commit(ops, commit);
    }
    let rev = match (&req.rev, &req.target) {
        (Some(rev), _) => rev.to_string(),
        (None, Some(target)) => target.clone(),
        (None, None) => DEFAULT_TARGET.to_owned(),
    };
    changeset_of(ops, &rev)
}

/// The changeset `rev` names, once, and its root tree.
fn changeset_of(ops: &Recording<'_>, rev: &str) -> Result<Subject, OpError> {
    let store: &dyn StoreOps = ops;
    let id = store.resolve_rev(ResolveRevReq::new(rev))?.id;
    changeset_tree(store, id)
}

/// The root tree of the changeset `id`.
fn changeset_tree(store: &dyn StoreOps, id: String) -> Result<Subject, OpError> {
    let mut show = ShowReq::new(id.as_str());
    show.max_changes = 1;
    let root = tree_id(&store.show(show)?.root)?;
    Ok(Subject {
        root,
        changeset: Some(id),
    })
}

/// The changeset of the git commit `oid`, through the store's external id index: a commit the
/// store imported or exported, and holds faithfully.
fn git_commit(ops: &Recording<'_>, oid: &str) -> Result<Subject, OpError> {
    let bytes = oid_bytes(oid).ok_or_else(|| {
        invalid(
            "git_commit",
            format!("git commit {oid:?} is not a full oid of 40 hex digits"),
        )
    })?;
    let entry = ops
        .ops
        .repo
        .external_id(SYSTEM_GIT, &bytes)
        .map_err(error::op)?;
    let refuse = |reason: &str, message: String, hint: &str| {
        error::error(ErrorCode::RevNotFound, message)
            .with_hint(hint)
            .with_details(error::details([
                ("reason", reason.into()),
                ("git_commit", oid.to_ascii_lowercase().into()),
            ]))
    };
    let Some(entry) = entry else {
        return Err(refuse(
            "git_commit_unknown",
            format!("the store holds no changeset for git commit {oid}"),
            "the store knows only commits it imported or exported: run so fetch",
        ));
    };
    if !entry.faithful {
        return Err(refuse(
            "git_commit_lossy",
            format!(
                "the store holds git commit {oid} only lossily: its changeset is not the commit"
            ),
            "the store knows only commits it imported or exported faithfully: roll up by revision or tree",
        ));
    }
    changeset_tree(ops, entry.changeset.to_string())
}

/// The 20 bytes of a full git oid of 40 hex digits (either case).
fn oid_bytes(oid: &str) -> Option<[u8; 20]> {
    if oid.len() != 40 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0u8; 20];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&oid[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// The records of the store the roll-up reads: those under a check key and those about a tree,
/// each in journal order. A seam, so that the roll-up is tested without a store.
pub(crate) trait Records {
    /// The check records under `key`.
    fn by_key(&self, key: [u8; 32]) -> Result<Vec<CheckRecord>, OpError>;

    /// The check records about `tree`.
    fn by_tree(&self, tree: TreeId) -> Result<Vec<CheckRecord>, OpError>;
}

/// One snapshot of the store's records.
struct Held<'r> {
    /// The snapshot.
    read: &'r RepoRead<'r, FsObjectStore>,
}

impl Records for Held<'_> {
    fn by_key(&self, key: [u8; 32]) -> Result<Vec<CheckRecord>, OpError> {
        self.read.check_records_by_key(key).map_err(error::op)
    }

    fn by_tree(&self, tree: TreeId) -> Result<Vec<CheckRecord>, OpError> {
        self.read.check_records_by_tree(tree).map_err(error::op)
    }
}

/// What a roll-up is made from: everything but the store's own reads.
pub(crate) struct Asked<'a> {
    /// The tree's directories, for the inputs of the keys.
    pub(crate) tree: &'a dyn Tree,
    /// Its root.
    pub(crate) root: TreeId,
    /// The checks of its file.
    pub(crate) checks: &'a [Check],
    /// The checks of the target's file, when a target is compared with.
    pub(crate) target: Option<&'a [Check]>,
    /// The names the store's rules require for the target and stage, when they name any: each
    /// required, and the stage's other checks listed, not required.
    pub(crate) require: Option<&'a [String]>,
    /// The stage.
    pub(crate) stage: CheckStage,
    /// The records.
    pub(crate) held: &'a dyn Records,
    /// Whether a record by this actor (first) for this check (second) counts: the one question the
    /// access file answers.
    pub(crate) counts: &'a dyn Fn(&str, &str) -> bool,
    /// The days results stay.
    pub(crate) retention_days: u32,
    /// The time the roll-up is made at, in Unix seconds.
    pub(crate) now: i64,
}

/// The roll-up, before what was asked to be listed narrows it.
pub(crate) struct Rolled {
    /// What makes a check required.
    pub(crate) required_by: CheckRequiredBy,
    /// How many checks are required, whatever `checks` lists.
    pub(crate) required_count: u64,
    /// Every check listed, by name: the required ones, and with rules the stage's others.
    pub(crate) checks: Vec<CheckStatusCheckOut>,
    /// The checks of the stage the target defines and the tree does not, by name.
    pub(crate) removed: Vec<String>,
    /// The names of `removed` that are required: the only removals that fail the verdict.
    pub(crate) removed_required: Vec<String>,
    /// The results under names no file defines, by name, bounded.
    pub(crate) outside: Vec<CheckOutsideOut>,
    /// The names past the bound.
    pub(crate) outside_omitted: u64,
    /// The verdict.
    pub(crate) verdict: CheckVerdict,
}

/// A record of the store, with what the roll-up decides about it.
struct Seen<'r> {
    /// The record.
    record: &'r CheckRecord,
    /// How old it is, in seconds.
    age: u64,
    /// Whether its recorder is granted its check.
    counted: bool,
}

/// The roll-up of `asked`: each check's state, the removed, the outside results, and the verdict.
/// The keys of the checks are made once each, in one call.
///
/// Which checks are required: every check of the stage in the tree's file, or, when `asked.require`
/// names them (the store's rules for the target), exactly those names. Then the stage's other
/// checks are listed, not required, and a required name the tree's file lacks is `removed` when
/// the target's file defines it, else judged as an outside result under its outside key.
pub(crate) fn roll_up(asked: &Asked<'_>) -> Result<Rolled, OpError> {
    let stage = asked.stage.as_str();
    let of_stage = |check: &&Check| check.is_of(asked.stage);
    let wanted_by_rules: Option<BTreeSet<&str>> = asked
        .require
        .map(|names| names.iter().map(String::as_str).collect());
    let is_required = |name: &str| {
        wanted_by_rules
            .as_ref()
            .is_none_or(|set| set.contains(name))
    };

    // 1. The checks of the stage in the tree's file, and what the target defines that the tree no
    // longer does.
    let in_file: Vec<&Check> = asked.checks.iter().filter(of_stage).collect();
    let mut removed: Vec<String> = (asked.target.into_iter().flatten())
        .filter(of_stage)
        .filter(|old| !in_file.iter().any(|check| check.name == old.name))
        .map(|old| old.name.clone())
        .collect();
    removed.sort();

    // 2. Their keys, each once, the needs among them.
    let wanted: Vec<&str> = in_file.iter().map(|check| check.name.as_str()).collect();
    let keys = keys_in(asked.tree, asked.root.0.0, asked.checks, &wanted)?;

    // 3. The records about the tree, read once: the other keys' results, and the outside ones.
    let about_tree = asked.held.by_tree(asked.root)?;

    // 4. Each check of the file.
    let mut checks = Vec::with_capacity(in_file.len());
    for check in &in_file {
        let Some(keyed) = keys.get(&check.name) else {
            return Err(no_such_check(&check.name));
        };
        let under_key = asked.held.by_key(keyed.key)?;
        let here: Vec<Seen<'_>> = (under_key.iter())
            .filter(|record| record.stage == stage && record.name == check.name)
            .filter_map(|record| seen_of(asked, record))
            .collect();
        let elsewhere: Vec<Seen<'_>> = (about_tree.iter())
            .filter(|record| {
                record.stage == stage && record.name == check.name && record.key != keyed.key
            })
            .filter_map(|record| seen_of(asked, record))
            .collect();
        let mut judged = judge(asked, check, keyed.key, &here, &elsewhere)?;
        judged.required = is_required(&check.name);
        checks.push(judged);
    }

    // 5. With rules, each required name the tree's file lacks: removed, or an outside result.
    if let Some(names) = asked.require {
        for name in names {
            let in_tree = in_file.iter().any(|check| check.name == *name);
            if in_tree || removed.contains(name) {
                continue;
            }
            let key = outside_key(asked.root.0.0, name)?;
            let under_key = asked.held.by_key(key)?;
            let here: Vec<Seen<'_>> = (under_key.iter())
                .filter(|record| record.stage == stage && record.name == *name)
                .filter_map(|record| seen_of(asked, record))
                .collect();
            let mut out = judge_outside(asked, name, key, &here)?;
            // A name no file defines for any stage has no check to record a result for.
            let defined_somewhere = (asked.checks.iter())
                .chain(asked.target.into_iter().flatten())
                .any(|check| check.name == *name);
            if !defined_somewhere {
                out.note = Some(format!(
                    "{name} is defined in no check file; results for it cannot be recorded yet"
                ));
            }
            checks.push(out);
        }
        checks.sort_by(|a, b| a.name.cmp(&b.name));
    }

    // 6. What the tree holds under names no file defines, those the rules require left out.
    let defined: BTreeSet<&str> = (asked.checks.iter())
        .chain(asked.target.into_iter().flatten())
        .map(|check| check.name.as_str())
        .chain(asked.require.into_iter().flatten().map(String::as_str))
        .collect();
    let (outside, outside_omitted) = outside_of(asked, &about_tree, &defined)?;

    // 7. The verdict: a removed name fails it only when it is required.
    let removed_required: Vec<String> = (removed.iter())
        .filter(|name| is_required(name.as_str()))
        .cloned()
        .collect();
    let verdict = verdict_of(&checks, !removed_required.is_empty());
    let required_count = match asked.require {
        Some(names) => names.len(),
        None => checks.len(),
    };
    Ok(Rolled {
        required_by: match asked.require {
            Some(_) => CheckRequiredBy::Rules,
            None => CheckRequiredBy::Stage,
        },
        required_count: u64::try_from(required_count).unwrap_or(u64::MAX),
        checks,
        removed,
        removed_required,
        outside,
        outside_omitted,
        verdict,
    })
}

/// The state of `check`, whose key is `key`: `here` are the records under the key for the stage
/// and `elsewhere` those about the tree under other keys, past retention left out of both, in
/// journal order.
///
/// 1. The latest counted final record under the key, whatever tree: its state, or `expired`.
/// 2. Without one, the latest counted `pending` one of this tree.
/// 3. Without one, a counted final record of this tree under another key: `expired`, the
///    definition replaced.
/// 4. Otherwise `missing`.
///
/// With a target, the maximum age is the stricter of the tree's and the target's for the same
/// check of the stage, and `definition_changed` says the two definitions differ (the verdict does
/// not change for it), or, under rules, that the check is required and only the tree defines it.
fn judge(
    asked: &Asked<'_>,
    check: &Check,
    key: [u8; 32],
    here: &[Seen<'_>],
    elsewhere: &[Seen<'_>],
) -> Result<CheckStatusCheckOut, OpError> {
    let digest = check.definition_digest();
    let current = ObjectId::from_hex(&digest)
        .map_err(|e| error::error(ErrorCode::Internal, format!("a definition digest: {e}")))?
        .0;
    // With a target, the same check of its file bounds the tree's: a change cannot loosen its own
    // gate through `max_age_s`, and a definition that differs is flagged.
    let before = (asked.target.into_iter().flatten())
        .find(|old| old.name == check.name && old.is_of(asked.stage));
    let max_age_s = match (check.max_age_s, before.and_then(|old| old.max_age_s)) {
        (Some(own), Some(theirs)) => Some(own.min(theirs)),
        (own, theirs) => own.or(theirs),
    };
    // A required check the target does not define and the tree does is a definition the change
    // wrote itself: it counts as changed, so that a gate that refuses changed definitions of
    // required checks refuses it too. Only under rules: the stage's own checks are all required
    // by the file that defines them.
    let introduced = before.is_none()
        && asked.target.is_some()
        && (asked.require.into_iter().flatten()).any(|name| *name == check.name);
    let definition_changed =
        introduced || before.is_some_and(|old| old.definition_digest() != digest);
    let mut out = CheckStatusCheckOut::new(
        check.name.clone(),
        CheckStatusState::Missing,
        hex(&key),
        digest,
    );
    out.max_age_s = max_age_s;
    out.definition_changed = definition_changed;
    out.uncounted =
        u64::try_from(here.iter().filter(|seen| !seen.counted).count()).unwrap_or(u64::MAX);
    let counted = || here.iter().filter(|seen| seen.counted);

    if let Some(last) = counted().rfind(|seen| seen.record.state.is_final()) {
        // 1. The latest final result: its state, unless it is not to be trusted any more.
        let record = last.record;
        let expired = if record.ts > asked.now.saturating_add(CLOCK_SKEW_S) {
            Some(CheckExpiredBy::Clock)
        } else if record.definition != Some(current) {
            Some(CheckExpiredBy::DefinitionReplaced)
        } else if record.state == CheckState::Passed && max_age_s.is_some_and(|max| last.age > max)
        {
            Some(CheckExpiredBy::MaxAge)
        } else {
            None
        };
        out.state = match expired {
            Some(_) => CheckStatusState::Expired,
            None => final_state(record.state)?,
        };
        out.expired_by = expired;
        out.reused = record.tree != asked.root;
        out.record = Some(record_out(last)?);
    } else if let Some(pending) = counted().rfind(|seen| seen.record.tree == asked.root) {
        // 2. No final result under the key: this tree's pending one.
        out.state = CheckStatusState::Pending;
        out.waiting_s = Some(pending.age);
        out.record = Some(record_out(pending)?);
    } else if let Some(old) = (elsewhere.iter())
        .filter(|seen| seen.counted)
        .rfind(|seen| seen.record.state.is_final())
    {
        // 3. A result of this tree under a definition that has been replaced.
        out.state = CheckStatusState::Expired;
        out.expired_by = Some(CheckExpiredBy::DefinitionReplaced);
        out.record = Some(record_out(old)?);
    }
    if matches!(
        out.state,
        CheckStatusState::Missing | CheckStatusState::Pending | CheckStatusState::Expired
    ) {
        out.waits_on = Some(CheckWaitsOn::Record);
    }
    Ok(out)
}

/// The state of the required name `name` that no check file defines, whose outside key on the tree
/// is `key`: `here` are the records under the key for the stage, past retention left out, in
/// journal order. It has no definition and no maximum age, and its key names one tree, so it is
/// never `reused`.
///
/// 1. The latest counted final record: its state, or `expired` (`clock`) when recorded in the
///    future.
/// 2. Without one, the latest counted `pending` record.
/// 3. Otherwise `missing`.
fn judge_outside(
    asked: &Asked<'_>,
    name: &str,
    key: [u8; 32],
    here: &[Seen<'_>],
) -> Result<CheckStatusCheckOut, OpError> {
    let mut out =
        CheckStatusCheckOut::new(name, CheckStatusState::Missing, hex(&key), String::new());
    out.outside = true;
    out.uncounted =
        u64::try_from(here.iter().filter(|seen| !seen.counted).count()).unwrap_or(u64::MAX);
    let counted = || here.iter().filter(|seen| seen.counted);

    if let Some(last) = counted().rfind(|seen| seen.record.state.is_final()) {
        let expired = last.record.ts > asked.now.saturating_add(CLOCK_SKEW_S);
        out.state = if expired {
            CheckStatusState::Expired
        } else {
            final_state(last.record.state)?
        };
        out.expired_by = expired.then_some(CheckExpiredBy::Clock);
        out.record = Some(record_out(last)?);
    } else if let Some(pending) = counted().next_back() {
        out.state = CheckStatusState::Pending;
        out.waiting_s = Some(pending.age);
        out.record = Some(record_out(pending)?);
    }
    if matches!(
        out.state,
        CheckStatusState::Missing | CheckStatusState::Pending | CheckStatusState::Expired
    ) {
        out.waits_on = Some(CheckWaitsOn::Record);
    }
    Ok(out)
}

/// The state of a final result: never `pending`, which is no final one.
fn final_state(state: CheckState) -> Result<CheckStatusState, OpError> {
    Ok(match state {
        CheckState::Passed => CheckStatusState::Passed,
        CheckState::Failed => CheckStatusState::Failed,
        CheckState::TimedOut => CheckStatusState::TimedOut,
        CheckState::Cancelled => CheckStatusState::Cancelled,
        CheckState::Error => CheckStatusState::Error,
        CheckState::Neutral => CheckStatusState::Neutral,
        CheckState::Pending => CheckStatusState::Pending,
        other => {
            return Err(error::error(
                ErrorCode::Internal,
                format!("the stored state {other:?} has no status"),
            ));
        }
    })
}

/// The counted results of the tree for the stage under names no file defines, the latest final
/// one of a name (else its latest pending one), by name, at most [`MAX_STATUS_OUTSIDE`] of them,
/// and how many names were left out.
fn outside_of<'r>(
    asked: &Asked<'_>,
    about_tree: &'r [CheckRecord],
    defined: &BTreeSet<&str>,
) -> Result<(Vec<CheckOutsideOut>, u64), OpError> {
    let stage = asked.stage.as_str();
    let mut latest: BTreeMap<&str, (Option<Seen<'r>>, Option<Seen<'r>>)> = BTreeMap::new();
    for record in about_tree {
        if record.stage != stage || defined.contains(record.name.as_str()) {
            continue;
        }
        let Some(seen) = seen_of(asked, record).filter(|seen| seen.counted) else {
            continue;
        };
        let slot = latest.entry(record.name.as_str()).or_default();
        if record.state.is_final() {
            slot.0 = Some(seen);
        } else {
            slot.1 = Some(seen);
        }
    }
    let total = latest.len();
    let mut outside = Vec::with_capacity(total.min(MAX_STATUS_OUTSIDE));
    for (name, (last_final, last_pending)) in latest.into_iter().take(MAX_STATUS_OUTSIDE) {
        let Some(seen) = last_final.or(last_pending) else {
            continue;
        };
        outside.push(CheckOutsideOut::new(name, record_out(&seen)?));
    }
    let omitted = total.saturating_sub(MAX_STATUS_OUTSIDE);
    Ok((outside, u64::try_from(omitted).unwrap_or(u64::MAX)))
}

/// The verdict: `failed` when a required check was removed from the tree (`removal_fails`) or a
/// required check's latest counted result is final and not a pass; else `none` when nothing is
/// required (never `passed`); else `passed` when every required check passed; else `pending`. A
/// check listed and not required never moves it.
fn verdict_of(checks: &[CheckStatusCheckOut], removal_fails: bool) -> CheckVerdict {
    let failing = |state: CheckStatusState| {
        matches!(
            state,
            CheckStatusState::Failed
                | CheckStatusState::TimedOut
                | CheckStatusState::Cancelled
                | CheckStatusState::Error
                | CheckStatusState::Neutral
        )
    };
    let mut required = checks.iter().filter(|check| check.required).peekable();
    if removal_fails || checks.iter().any(|c| c.required && failing(c.state)) {
        CheckVerdict::Failed
    } else if required.peek().is_none() {
        CheckVerdict::None
    } else if required.all(|check| check.state == CheckStatusState::Passed) {
        CheckVerdict::Passed
    } else {
        CheckVerdict::Pending
    }
}

/// `record` as the roll-up sees it, or `None` when it is past retention: recorded longer ago than
/// the access file's `retention_days`, which takes it out of the roll-up, `uncounted` included.
/// Retention is by the record's own time, never by `completed_at`, which the recorder supplies.
fn seen_of<'r>(asked: &Asked<'_>, record: &'r CheckRecord) -> Option<Seen<'r>> {
    let held = u64::try_from(asked.now.saturating_sub(record.ts)).unwrap_or(0);
    if held > u64::from(asked.retention_days) * DAY_S {
        return None;
    }
    Some(Seen {
        record,
        age: age_s(record, asked.now),
        counted: (asked.counts)(&record.actor, &record.name),
    })
}

/// How old `record` is at `now`, in seconds: from when the check completed if it says (never
/// later than the record's own time), else from the record's time; a time past `now` is 0.
fn age_s(record: &CheckRecord, now: i64) -> u64 {
    let effective = if record.completed_at == 0 {
        record.ts
    } else {
        record.completed_at.min(record.ts)
    };
    u64::try_from(now.saturating_sub(effective)).unwrap_or(0)
}

/// The record as the roll-up shows it.
fn record_out(seen: &Seen<'_>) -> Result<CheckStatusRecordOut, OpError> {
    let record = seen.record;
    let state: CheckRecordState = state_out(record.state)?;
    let mut out = CheckStatusRecordOut::new(
        hex(&record.record),
        record.tree.to_string(),
        state,
        record.stage.clone(),
        record.actor.clone(),
        record.ts,
        seen.age,
    );
    let origin = match record.origin() {
        CheckOrigin::Local => "local",
        CheckOrigin::Serve => "serve",
        CheckOrigin::Forge => "forge",
        _ => "unknown",
    };
    origin.clone_into(&mut out.origin);
    out.completed_at = record.completed_at;
    out.summary.clone_from(&record.summary);
    out.report = record.report.map(|blob| blob.to_string());
    Ok(out)
}

#[cfg(test)]
mod tests;
