//! `ws rebase` (§5.3 of the M5 design): the store's `rebase`, then the files moved to its
//! result; on a conflict, the workspace rebasing with markers written.
//!
//! ```text
//!  start     lock → names onto's head holds that the files cannot (and those of the edits -m
//!            commits): E_WS_UNPORTABLE, nothing written but the scan's index cache
//!            → what the host holds in the way of onto's changes that the update does not
//!              carry (an ignored file, a file where a directory goes): E_WS_DIRTY, nothing
//!              written
//!            → a land cut short that the target does not hold: its record dropped
//!            → edits committed (-m), or else snapshotted: journal/pending.json {key,
//!              snapshot_key, edits, edits_key} (WS1) → S = commit{parent: head, edits}
//!              → pending.json {snapshot: S}; none: journal/pending.json {key} (WS1)
//!            → rebase{head, base, onto, key}
//!              ├─ H' → files from `materialized` to H' with workspace.json {head: H', base: T,
//!              │       onto: T} (WS2) → the pending record removed; with a snapshot, the edits
//!              │       carried per path (snapshot::carry) into S' = commit{parent: H'} and
//!              │       the files moved from S to S', standing for H' (the M19 design §4.1)
//!              └─ E_CONFLICT → conflicts.json, workspace.json rebasing{onto: T, against},
//!                              markers in the conflicting text files; nothing else moves;
//!                              a snapshot's record kept for the continue
//!  continue  onto still reached by the target (E_WS_STALE, nothing written), every conflict
//!            resolved (ws resolve) → rebase{…, resolutions{against, files}}
//!            → as start: H', or a new report (the target moved), still rebasing
//!  abort     the conflicting paths restored from the head → clean
//! ```
//!
//! A rebase cut short after the store's frame leaves its pending record: the same call again
//! takes its key, so the store replays that rebase while the target's head and the chain are as
//! they were, and makes a new one when they are not. The record of a land cut short is taken
//! over only when no land of its key is on the target (`status::landed`) and the names the
//! target holds are portable: its target left the base since, and `ws land` answers
//! `E_WS_STALE`; a land the target holds is finished by `ws land`.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use swarmops_api::{
    BlobPutReq, CommitReq, ConflictReport, ContentInput, DEFAULT_MAX_CONFLICT_BYTES, ErrorCode,
    ModeInput, OpError, RebaseReq, RebaseResp, ResolutionInput, ResolutionsInput, ResolveRevReq,
    Side, WsRebaseAction, WsRebaseReq, WsRebaseResp,
};
use swarmops_store::FsMethod;

use crate::hold::{self, Done, Op};
use crate::hostfs::HostKind;
use crate::land::REBASING;
use crate::materialize;
use crate::pending::{self, Pending, PendingOp};
use crate::resolve::{self, RESOLVED_JSON, Resolved};
use crate::scan::{Change, Want};
use crate::snapshot::{self, Found, Taken};
use crate::state::{self, SWARMWS_DIR, State};
use crate::status::{self, CONFLICTS_JSON, Landed};
use crate::volume::EXEC_BITS;
use crate::workspace::{self, Locate, Workspace};
use crate::{Ctx, after, commit, discard, io_error, markers};

/// The pending record's state of a rebase that starts.
const STARTING: &str = "starting";

/// The pending record's state of a rebase that continues with resolutions.
const CONTINUING: &str = "continuing";

/// The message of the changeset that carries an update's edits onto the rebased head.
const CARRIED: &str = "the workspace's edits, carried onto the rebased head";

/// The hint of a continue whose `onto` the target left: the rebase left, then the update.
const LEAVE_THEN_UPDATE: &str = "swarmops ws rebase --abort, then swarmops ws rebase";

/// `ws_rebase` in the workspace `req` names.
pub fn rebase(ctx: &Ctx<'_>, req: WsRebaseReq) -> Result<WsRebaseResp, OpError> {
    // 1. The workspace under its lock.
    let WsRebaseReq {
        workspace,
        onto,
        action,
        message,
        status_after,
        ..
    } = req;
    let (mut ws, _held) = workspace::open_locked(ctx, &Locate::Name(workspace))?;
    let from = ws.file.head.clone();

    // 2. The action; then the status after it.
    let mut made = 0;
    let mut done = match action {
        WsRebaseAction::Start => start(ctx, &mut ws, &onto, message, &mut made)?,
        WsRebaseAction::Continue => resume(ctx, &mut ws)?,
        WsRebaseAction::Abort => abort(ctx, &mut ws)?,
        _ => return Err(io_error::unknown_variant("WsRebaseAction")),
    };
    done.status_after = after::attach(ctx, &ws, status_after);

    // 3. The hold record, the lock still held: the commit `-m` made, the snapshot an update
    //    took.
    let mut renewed = Done::new(Op::Rebase, &from).made(made);
    if done.snapshot.is_some() {
        renewed = renewed.snapshot();
    }
    hold::renew(ctx, &ws, &renewed);
    Ok(done)
}

/// Starts a rebase of workspace `ws` onto the head of ref `onto`, its edits committed first with
/// `message`, else refused; `made` counts that commit.
fn start(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    onto: &str,
    message: Option<String>,
    made: &mut u64,
) -> Result<WsRebaseResp, OpError> {
    // 1. Not in a rebase already.
    if let State::Rebasing { .. } = ws.file.state {
        return Err(
            OpError::new(ErrorCode::InvalidArg, "the workspace is rebasing already")
                .with_hint("swarmops ws rebase --continue, or swarmops ws rebase --abort"),
        );
    }

    // 2. The names onto's head holds that the files cannot, and those of the edits `-m`
    //    commits or the update snapshots, are refused before anything is dropped, settled or
    //    recorded. The check takes the edits' names, so the scan runs first: a refusal may
    //    leave the scan's index refreshed, which is a cache any scan rewrites, not state.
    let left = left_land(ctx, ws)?;
    let edits = unsettled(ctx, ws, message.as_deref(), PendingOp::Rebase, Rerun::Waits)?;
    let found = to_snapshot(ctx, ws, message.as_deref())?;
    let named = found
        .as_ref()
        .map_or(&edits[..], |found| &found.changes[..]);
    check_onto(ctx, ws, onto, named)?;
    check_way(ctx, ws, onto, message.as_deref(), found.as_ref())?;
    let landed_key = take_over(ctx, ws, left, onto)?;

    // 3. A rebase cut short: its key and its snapshot; else the edits `-m` commits first.
    let cut = cut_short(ctx, ws, PendingOp::Rebase, STARTING)?;
    if cut.is_none() && message.is_some() {
        let head = ws.file.head.clone();
        settle_edits(ctx, ws, message, &BTreeSet::new())?;
        *made = u64::from(ws.file.head != head);
    }

    // 4. The pending record, durable before the store calls (WS1); the snapshot first, if any:
    //    edits made since a cut record's snapshot take a new one.
    let key = (cut.as_ref().map(|cut| cut.key.clone()))
        .or(landed_key)
        .unwrap_or_else(new_key);
    let mut record = record(PendingOp::Rebase, &key, None, ws, onto, STARTING);
    let snap = match (found, cut.as_ref().and_then(Snap::of)) {
        (Some(found), _) => Some(snapshot_first(ctx, ws, &mut record, found, cut.as_ref())?),
        (None, Some(snap)) => Some(snap),
        (None, None) => {
            pending::write_pending(ctx.fs.as_ref(), &ws.dir, &record)?;
            None
        }
    };

    // 5. The call; the record goes once the workspace stands on its outcome.
    let done = rebase_with(ctx, ws, onto, &key, None, snap.as_ref(), &BTreeSet::new());
    let done = finish_with(ctx, ws, snap.as_ref(), &record, done)?;
    pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;
    Ok(response(&done))
}

/// What an update carries onto the rebased head: the snapshot of the edits on the old head, and
/// the keys and digest its pending record holds.
#[derive(Debug, Clone)]
struct Snap {
    /// The snapshot `S`.
    snapshot: String,
    /// The key of the commit that carries the edits onto `H'`.
    edits_key: String,
    /// The key `S` was recorded with.
    snapshot_key: Option<String>,
    /// The digest of the edits.
    edits: Option<String>,
}

impl Snap {
    /// The snapshot pending record `cut` names, if it names one.
    fn of(cut: &Pending) -> Option<Snap> {
        Some(Snap {
            snapshot: cut.snapshot.clone()?,
            edits_key: cut.edits_key.clone()?,
            snapshot_key: cut.snapshot_key.clone(),
            edits: cut.edits.clone(),
        })
    }

    /// `record` naming this snapshot.
    fn mark(&self, record: &mut Pending) {
        record.snapshot = Some(self.snapshot.clone());
        record.edits_key = Some(self.edits_key.clone());
        record.snapshot_key.clone_from(&self.snapshot_key);
        record.edits.clone_from(&self.edits);
    }
}

/// How a rebase moved the workspace: the store's answer and, with a snapshot, the paths whose
/// edits did not carry.
struct Rebased {
    /// The store's answer.
    done: RebaseResp,
    /// The snapshot and the dropped paths, when the update carried edits.
    carried: Option<(String, Vec<String>)>,
}

/// The edits an update of workspace `ws` without `message` snapshots: none with a message, on
/// files of another changeset (see [`settle_edits`]), when the scan finds none, or when a cut
/// record of this update names its snapshot of these same edits (it is taken from there). Edits
/// made since that snapshot are snapshotted again, so that the re-run carries them too (the M19
/// design §4.4).
fn to_snapshot(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    message: Option<&str>,
) -> Result<Option<Found>, OpError> {
    // 1. Not this update's to take; else the scan: none is today's path, which reads nothing
    //    more.
    if message.is_some() || ws.file.materialized != ws.file.head {
        return Ok(None);
    }
    let found = snapshot::scan(ctx, ws)?;
    if found.changes.is_empty() {
        return Ok(None);
    }

    // 2. A cut record of this update that names its snapshot of these edits: taken from there.
    let cut = pending::read_pending(ctx.fs.as_ref(), &ws.dir)?;
    let cut = cut.filter(|cut| cut.op == PendingOp::Rebase && cut.head == ws.file.head);
    let same = |cut: &Pending| cut.edits.as_deref() == Some(found.digest.as_str());
    if cut.is_some_and(|cut| cut.state == STARTING && Snap::of(&cut).is_some() && same(&cut)) {
        return Ok(None);
    }
    Ok(Some(found))
}

/// Snapshots the edits `found` of workspace `ws` before its update calls the store: their keys
/// and digest in `record`, made durable (WS1); the snapshot; the record naming it. A record
/// `cut` of the same edits gives its keys, so that the store replays its snapshot.
fn snapshot_first(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    record: &mut Pending,
    mut found: Found,
    cut: Option<&Pending>,
) -> Result<Snap, OpError> {
    // 1. The keys: those of a cut record of the same edits, else new; durable first.
    let same = cut.filter(|cut| cut.edits.as_deref() == Some(found.digest.as_str()));
    if let Some(key) = same.and_then(|cut| cut.snapshot_key.clone()) {
        found.key = key;
    }
    let edits_key = (same.and_then(|cut| cut.edits_key.clone())).unwrap_or_else(new_key);
    record.snapshot_key = Some(found.key.clone());
    record.edits = Some(found.digest.clone());
    record.edits_key = Some(edits_key.clone());
    pending::write_pending(ctx.fs.as_ref(), &ws.dir, record)?;

    // 2. The snapshot, then the record naming it.
    let snapshot = match snapshot::take(ctx, ws, &found)? {
        Taken::New(id) | Taken::Same(id) => id,
        Taken::Clean => {
            return Err(OpError::new(
                ErrorCode::Internal,
                "an update snapshotted edits that were not there",
            ));
        }
    };
    record.snapshot = Some(snapshot.clone());
    pending::write_pending(ctx.fs.as_ref(), &ws.dir, record)?;
    Ok(Snap {
        snapshot,
        edits_key,
        snapshot_key: record.snapshot_key.clone(),
        edits: record.edits.clone(),
    })
}

/// [`finish_call`] for a rebase that carries `snap`: a conflict keeps `record`, which names the
/// snapshot, for the continue, as a start's record, so that the continue makes its own key.
fn finish_with<T>(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    snap: Option<&Snap>,
    record: &Pending,
    done: Result<T, OpError>,
) -> Result<T, OpError> {
    match done {
        Err(e) if snap.is_some() && e.code == ErrorCode::Conflict.as_str() => {
            if record.state != STARTING {
                let mut kept = record.clone();
                STARTING.clone_into(&mut kept.state);
                pending::write_pending(ctx.fs.as_ref(), &ws.dir, &kept)?;
            }
            Err(e)
        }
        done => finish_call(ctx, ws, done),
    }
}

/// The `ws land` cut short on workspace `ws`'s head whose land the ref its record names does not
/// hold: no land of its key is on that history, so no re-run could finish it, and the record
/// only stands in the way. A land the ref holds is left to the land that finishes it, and one
/// not known to be missing stays.
fn left_land(ctx: &Ctx<'_>, ws: &Workspace) -> Result<Option<Pending>, OpError> {
    // 1. A land cut short on this head, and the ref it lands on.
    let Some(cut) = pending::read_pending(ctx.fs.as_ref(), &ws.dir)? else {
        return Ok(None);
    };
    if cut.op != PendingOp::Land || cut.head != ws.file.head {
        return Ok(None);
    }

    // 2. Held, or not known not to be: it stays.
    let target = cut.target.as_deref().unwrap_or(&ws.file.target);
    if status::landed(ctx.store, target, &cut.key, &cut.head)? != Landed::Absent {
        return Ok(None);
    }
    Ok(Some(cut))
}

/// Takes over the land `left` cut short, if any: its record goes, and the rebase key its attempt
/// made is returned when that attempt may have been written, onto `onto` the ref it landed on, so
/// that the store replays it while `onto`'s head and the chain are as they were.
fn take_over(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    left: Option<Pending>,
    onto: &str,
) -> Result<Option<String>, OpError> {
    let Some(cut) = left else {
        return Ok(None);
    };
    pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;
    let target = cut.target.as_deref().unwrap_or(&ws.file.target);
    Ok(cut
        .rebase_key
        .filter(|_| cut.state == REBASING && target == onto))
}

/// Refuses a rebase of workspace `ws` onto ref `onto` whose head holds names the files cannot,
/// with those of `edits` its call commits first, before the store rebases and before a pending
/// record is written: nothing is left to replay.
pub(crate) fn check_onto(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    onto: &str,
    edits: &[Change],
) -> Result<(), OpError> {
    let head = ctx.store.resolve_rev(ResolveRevReq::new(onto))?;
    materialize::preflight(ctx, ws, &head.id, edits)
}

/// Refuses an update of workspace `ws` onto ref `onto` where the host holds, at a path onto's
/// head changed, something the update does not carry (an ignored file, a file where a directory
/// goes), before any store call: nothing is recorded (the M19 design §4.3). `found` holds the
/// edits it snapshots; with `message`, it commits every edit; a cut record's snapshot holds
/// those it carries.
fn check_way(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    onto: &str,
    message: Option<&str>,
    found: Option<&Found>,
) -> Result<(), OpError> {
    // 1. Files of another changeset are left to the materialisation's own check.
    if ws.file.materialized != ws.file.head {
        return Ok(());
    }

    // 2. The paths the update carries.
    let carried: BTreeSet<String> = if let Some(found) = found {
        (found.changes.iter())
            .map(|change| change.path.clone())
            .collect()
    } else if message.is_some() {
        let edits = status::changes_of(ctx, ws, &Want::default())?;
        edits.into_iter().map(|change| change.path).collect()
    } else {
        let cut = pending::read_pending(ctx.fs.as_ref(), &ws.dir)?;
        let snap = cut
            .filter(|cut| cut.op == PendingOp::Rebase && cut.head == ws.file.head)
            .filter(|cut| cut.state == STARTING)
            .and_then(|cut| Snap::of(&cut));
        match snap {
            Some(snap) => snapshot::edited(ctx, &ws.file.head, &snap.snapshot)?
                .into_iter()
                .collect(),
            None => BTreeSet::new(),
        }
    };

    // 3. The rest of what onto's head changed, against the host.
    let head = ctx.store.resolve_rev(ResolveRevReq::new(onto))?;
    materialize::obstacles(ctx, ws, &head.id, &carried)
}

/// Continues workspace `ws`'s rebase with its resolutions: refused while a conflict is
/// unresolved.
fn resume(ctx: &Ctx<'_>, ws: &mut Workspace) -> Result<WsRebaseResp, OpError> {
    // 1. Rebasing, onto a head the target has not left, with every conflict resolved.
    let State::Rebasing { onto, against } = &ws.file.state else {
        return Err(not_rebasing());
    };
    if let Some(left) = status::stale(ctx.store, &ws.file)? {
        let refused = status::stale_error(&ws.file.target, onto, &left);
        return Err(refused.with_hint(LEAVE_THEN_UPDATE));
    }
    let against = against.clone();
    let report = resolve::conflicts(ctx, ws)?;
    if !report.files.is_empty() {
        let paths: Vec<Value> = (report.files.iter())
            .map(|file| Value::from(file.path.as_str()))
            .collect();
        return Err(OpError::new(
            ErrorCode::UnresolvedConflicts,
            format!("unresolved conflicts: {}", Value::from(paths.clone())),
        )
        .with_details(Map::from_iter([("paths".to_owned(), Value::from(paths))]))
        .with_hint("edit them, then swarmops ws resolve <path>…"));
    }

    // 2. The names the target holds that the files cannot: refused before anything is recorded.
    let target = ws.file.target.clone();
    check_onto(ctx, ws, &target, &[])?;

    // 3. A continue cut short: its key; else no edit beside the resolved paths, but those the
    //    update's snapshot holds.
    let resolved = resolve::read(ctx, ws)?;
    let conflicted: BTreeSet<String> = resolved.files.keys().cloned().collect();
    let snap = pending::read_pending(ctx.fs.as_ref(), &ws.dir)?
        .filter(|cut| cut.op == PendingOp::Rebase && cut.head == ws.file.head)
        .and_then(|cut| Snap::of(&cut));
    let cut = cut_short(ctx, ws, PendingOp::Rebase, CONTINUING)?;
    if cut.is_none() && snap.is_none() {
        settle_edits(ctx, ws, None, &conflicted)?;
    }

    // 4. The resolutions, the pending record (WS1), the call.
    let resolutions = resolutions(ctx, ws, &resolved, &against)?;
    let key = cut.map_or_else(new_key, |cut| cut.key);
    let mut record = record(PendingOp::Rebase, &key, None, ws, &target, CONTINUING);
    if let Some(snap) = &snap {
        snap.mark(&mut record);
    }
    pending::write_pending(ctx.fs.as_ref(), &ws.dir, &record)?;
    let done = rebase_with(
        ctx,
        ws,
        &target,
        &key,
        Some(resolutions),
        snap.as_ref(),
        &conflicted,
    );
    let done = finish_with(ctx, ws, snap.as_ref(), &record, done)?;
    pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;
    Ok(response(&done))
}

/// Leaves workspace `ws`'s rebase: each conflicting path restored from the head, the workspace
/// clean on it.
fn abort(ctx: &Ctx<'_>, ws: &mut Workspace) -> Result<WsRebaseResp, OpError> {
    // 1. Rebasing; its conflicting paths, resolved or not, that the workspace holds.
    let State::Rebasing { onto, .. } = &ws.file.state else {
        return Err(not_rebasing());
    };
    let onto = onto.clone();
    let paths = conflicted(ctx, ws)?;

    // 2. The head's files back, then the state clean, then the rebase's records gone.
    let head = ws.file.head.clone();
    discard::restore(ctx, ws, &head, &paths)?;
    ws.file.state = State::Clean;
    state::replace(ctx.fs.as_ref(), &ws.dir, &ws.file)?;
    remove_record(ctx, ws, CONFLICTS_JSON)?;
    remove_record(ctx, ws, RESOLVED_JSON)?;
    let cut = pending::read_pending(ctx.fs.as_ref(), &ws.dir)?;
    let cut = cut.filter(|cut| cut.op == PendingOp::Rebase);
    if cut.is_some() {
        pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;
    }

    // 3. The update's snapshot, if it took one: the edits stay on disk, and it holds them.
    let mut out = WsRebaseResp::new(head, onto);
    out.snapshot = cut.and_then(|cut| cut.snapshot);
    Ok(out)
}

/// Rebases workspace `ws`'s chain onto the head of ref `onto` with `key` and `resolutions`, and
/// moves the workspace with it: to `H'` (files, then `workspace.json`), or, on a conflict,
/// into `rebasing` with the report and markers written, the conflict returned. The caller holds
/// the lock and has made its pending record durable.
pub(crate) fn rebase_in(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    onto: &str,
    key: &str,
    resolutions: Option<ResolutionsInput>,
) -> Result<RebaseResp, OpError> {
    let none = BTreeSet::new();
    rebase_with(ctx, ws, onto, key, resolutions, None, &none).map(|rebased| rebased.done)
}

/// [`rebase_in`], carrying the edits of `snap`, if any, onto `H'`: the paths in `except` (those
/// a continue resolved) take `H'`'s.
fn rebase_with(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    onto: &str,
    key: &str,
    resolutions: Option<ResolutionsInput>,
    snap: Option<&Snap>,
    except: &BTreeSet<String>,
) -> Result<Rebased, OpError> {
    // 1. The store's rebase of the chain from the base.
    let mut req = RebaseReq::new(ws.file.head.as_str());
    req.base = Some(ws.file.base.as_str().into());
    onto.clone_into(&mut req.onto);
    req.idempotency_key = Some(key.to_owned());
    req.max_conflict_bytes = DEFAULT_MAX_CONFLICT_BYTES;
    req.resolutions = resolutions;
    let done = match ctx.store.rebase(&ws.who, req) {
        Ok(done) => done,
        Err(e) if e.code == ErrorCode::Conflict.as_str() => {
            enter(ctx, ws, onto, &report_of(&e)?)?;
            return Err(e);
        }
        Err(e) => return Err(e),
    };

    // 2. The workspace moved to it, its base the target's head with the operation that put it
    //    there: files and state in one replace of workspace.json (WS2).
    let base_op = status::base_op(ctx.store, onto, &done.onto)?;
    let rebasing = matches!(ws.file.state, State::Rebasing { .. });
    let head = ws.file.head.clone();
    ws.file.head.clone_from(&done.changeset);
    ws.file.base.clone_from(&done.onto);
    ws.file.base_op = base_op;
    ws.file.onto = Some(done.onto.clone());
    onto.clone_into(&mut ws.file.target);
    ws.file.state = State::Clean;

    // 3. The files: with the snapshot's edits carried when the head moved, else to H'.
    let carried = match snap {
        Some(snap) if done.changeset != head => {
            Some(carry_onto(ctx, ws, &head, snap, &done.changeset, except)?)
        }
        _ => {
            move_to(ctx, ws, &done.changeset)?;
            snap.map(|snap| (snap.snapshot.clone(), Vec::new()))
        }
    };

    // 4. A rebase in progress is over: its records go.
    if rebasing {
        remove_record(ctx, ws, CONFLICTS_JSON)?;
        remove_record(ctx, ws, RESOLVED_JSON)?;
    }
    Ok(Rebased { done, carried })
}

/// Carries the edits snapshot `snap` holds on `head` onto `h2`, workspace `ws`'s new head, whose
/// state the caller has set in memory: per path from the three trees, the paths of `except`
/// taking `h2`'s; `S'` committed on `h2` by its key (`h2` itself when nothing carries); the files
/// moved from `S` to `S'`, standing for `h2`; `snapshot.json` naming `S'`. The snapshot and the
/// paths dropped.
fn carry_onto(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    head: &str,
    snap: &Snap,
    h2: &str,
    except: &BTreeSet<String>,
) -> Result<(String, Vec<String>), OpError> {
    // 1. What carries: decided from the trees, the resolved paths aside.
    let edits = snapshot::edited(ctx, head, &snap.snapshot)?;
    let (resolved, edits): (Vec<String>, Vec<String>) =
        edits.into_iter().partition(|path| except.contains(path));
    let mut carried = snapshot::carry(ctx, head, &snap.snapshot, h2, &edits)?;
    carried.dropped.extend(resolved);
    carried.dropped.sort();

    // 2. S' on H' by its key; H' itself when no edit carries a change.
    let digest = snapshot::digest_of(&carried.changes)?;
    let to = if carried.changes.is_empty() {
        h2.to_owned()
    } else {
        let mut req = CommitReq::new(carried.changes, CARRIED.to_owned());
        req.parent = Some(h2.into());
        req.idempotency_key = Some(snap.edits_key.clone());
        ctx.store.commit(&ws.who, req)?.changeset
    };

    // 3. The files from S to S', standing for H' (a re-run whose files stand for it already
    //    replaces the state alone, as `move_to` does); then the latest snapshot is S'.
    let moves = ws.file.materialized != h2;
    materialize::update_as(ctx, ws, &snap.snapshot, &to, h2)?;
    if !moves {
        state::replace(ctx.fs.as_ref(), &ws.dir, &ws.file)?;
    }
    if to != h2 {
        snapshot::write_latest(ctx, ws, h2, &to, &digest)?;
    }
    Ok((snap.snapshot.clone(), carried.dropped))
}

/// Moves the files of workspace `ws`, whose state the caller has set in memory, to changeset
/// `to`, and replaces `workspace.json` with that state: by the materialisation when the files
/// move, else directly.
pub(crate) fn move_to(ctx: &Ctx<'_>, ws: &mut Workspace, to: &str) -> Result<(), OpError> {
    let moves = ws.file.materialized != to;
    materialize::update(ctx, ws, to)?;
    if !moves {
        state::replace(ctx.fs.as_ref(), &ws.dir, &ws.file)?;
    }
    Ok(())
}

/// What a rebase's store call `done` leaves: a conflict, which moved the workspace into
/// `rebasing`, takes the pending record with it; any other failure keeps it for a re-run.
pub(crate) fn finish_call<T>(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    done: Result<T, OpError>,
) -> Result<T, OpError> {
    match done {
        Err(e) if refused(&e) => {
            pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;
            Err(e)
        }
        done => done,
    }
}

/// Whether the store refused a call outright, nothing written: its pending record has nothing
/// to replay. A failure that may have come after the store's frame (an I/O error, a kill) is
/// not.
pub(crate) fn refused(e: &OpError) -> bool {
    [
        ErrorCode::Conflict,
        ErrorCode::CasMismatch,
        ErrorCode::CasRetryExhausted,
        ErrorCode::InvalidArg,
        ErrorCode::RevNotFound,
        ErrorCode::NothingToLand,
        ErrorCode::CheckFailed,
    ]
    .iter()
    .any(|code| e.code == code.as_str())
}

/// Workspace `ws` entering `rebasing` on `report`, the conflict of a rebase onto ref `onto`:
/// the report kept, the state replaced, then the files: what an earlier round of resolutions
/// left where a path conflicts again or went stale, back to the head, and the markers.
fn enter(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    onto: &str,
    report: &ConflictReport,
) -> Result<(), OpError> {
    // 1. A rebase continued: the resolutions that still hold, and the paths of the last round.
    let again: BTreeSet<String> = (report.files.iter())
        .map(|file| file.path.clone())
        .chain(report.stale.iter().cloned())
        .collect();
    let continued = matches!(ws.file.state, State::Rebasing { .. });
    let (mut kept, earlier) = if continued {
        (resolve::read(ctx, ws)?, conflicted(ctx, ws)?)
    } else {
        (Resolved::default(), Vec::new())
    };
    kept.files.retain(|path, _| !again.contains(path));

    // 2. The report and the resolutions kept; the state rebasing onto the report's theirs.
    write_record(ctx, ws, CONFLICTS_JSON, report)?;
    resolve::write(ctx, ws, &kept)?;
    ws.file.state = State::Rebasing {
        onto: report.theirs.clone(),
        against: report.theirs.clone(),
    };
    onto.clone_into(&mut ws.file.target);
    state::replace(ctx.fs.as_ref(), &ws.dir, &ws.file)?;

    // 3. The files: after an earlier round, its paths to decide again back from the head (a
    //    first round finds the head's files there); then the markers.
    if continued {
        let back: BTreeSet<String> = (earlier.into_iter().chain(again))
            .filter(|path| !kept.files.contains_key(path))
            .filter(|path| ws.file.all || materialize::covered(path, &ws.file.prefixes))
            .collect();
        let back: Vec<String> = back.into_iter().collect();
        let head = ws.file.head.clone();
        discard::restore(ctx, ws, &head, &back)?;
    }
    markers::write(ctx, ws, report)?;
    Ok(())
}

/// Every conflicting path of workspace `ws`'s rebase, resolved or not, that the workspace holds.
fn conflicted(ctx: &Ctx<'_>, ws: &Workspace) -> Result<Vec<String>, OpError> {
    let report: Option<ConflictReport> = read_record(ctx, ws, CONFLICTS_JSON)?;
    let resolved = resolve::read(ctx, ws)?;
    let paths: BTreeSet<String> = (report.iter())
        .flat_map(|report| report.files.iter().map(|file| file.path.clone()))
        .chain(resolved.files.into_keys())
        .filter(|path| ws.file.all || materialize::covered(path, &ws.file.prefixes))
        .collect();
    Ok(paths.into_iter().collect())
}

/// The resolutions of `resolved`, decided against `against`: a side as it is, a path resolved
/// by its file as that file's content (uploaded, sent by blob id) or its removal.
fn resolutions(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    resolved: &Resolved,
    against: &str,
) -> Result<ResolutionsInput, OpError> {
    let mut files = BTreeMap::new();
    for (path, take) in &resolved.files {
        let resolution = match take {
            Some(side) => taken(*side),
            None => content_of(ctx, ws, path)?,
        };
        files.insert(path.clone(), resolution);
    }
    Ok(ResolutionsInput::new(against, files))
}

/// The resolution that takes `side`.
fn taken(side: Side) -> ResolutionInput {
    let mut out = ResolutionInput::default();
    out.take = Some(side);
    out
}

/// The resolution of `path` by what workspace `ws` holds there: its content, in its kind where
/// the volume tells it, or nothing.
fn content_of(ctx: &Ctx<'_>, ws: &Workspace, path: &str) -> Result<ResolutionInput, OpError> {
    // 1. What is there: nothing is a removal; a directory is no file.
    let abs = ws.dir.join(path);
    let host = ctx.host.as_ref();
    let meta = (host.symlink_metadata(&abs)).map_err(|e| materialize::host_failed(path, &e))?;
    let Some(meta) = meta else {
        let mut out = ResolutionInput::default();
        out.delete = true;
        return Ok(out);
    };

    // 2. Its bytes and kind: a symlink's target, or a file's bytes and bit.
    let (bytes, mode) = match meta.kind {
        HostKind::Symlink => {
            let target = (host.read_link(&abs)).map_err(|e| materialize::host_failed(path, &e))?;
            (target.into_bytes(), Some(ModeInput::Symlink))
        }
        HostKind::File => {
            let bytes = (host.read_file(&abs)).map_err(|e| materialize::host_failed(path, &e))?;
            let kind = if meta.mode & EXEC_BITS == 0 {
                ModeInput::File
            } else {
                ModeInput::Exec
            };
            let mode = ws.file.volume.exec_bit.then_some(kind);
            (bytes, mode)
        }
        HostKind::Dir | HostKind::Other => {
            return Err(OpError::new(
                ErrorCode::InvalidArg,
                format!("{path:?} is resolved, but no file is there: resolve it with --take"),
            ));
        }
    };

    // 3. Uploaded, and named by its blob id.
    let content = match String::from_utf8(bytes) {
        Ok(text) => ContentInput::Inline(text),
        Err(e) => ContentInput::Base64(STANDARD.encode(e.into_bytes())),
    };
    let put = ctx.store.blob_put(&ws.who, BlobPutReq::new(content))?;
    let mut out = ResolutionInput::default();
    out.content = Some(ContentInput::Blob(put.blob));
    out.mode = mode;
    Ok(out)
}

/// Settles the edits of workspace `ws` before a rebase or a land: none (but at `except`, the
/// paths a rebase resolves) is fine; with `message` they are committed; else `E_WS_DIRTY`. A
/// workspace whose files stand for another changeset than its head (a call cut short) is left
/// to the materialisation's own check.
pub(crate) fn settle_edits(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    message: Option<String>,
    except: &BTreeSet<String>,
) -> Result<(), OpError> {
    // 1. The edits, but those at the excepted paths.
    if ws.file.materialized != ws.file.head {
        return Ok(());
    }
    let changes = status::changes_of(ctx, ws, &Want::default())?;
    let paths: Vec<String> = (changes.into_iter())
        .map(|change| change.path)
        .filter(|path| !except.contains(path))
        .collect();
    if paths.is_empty() {
        return Ok(());
    }

    // 2. Committed with the message, else refused.
    match message {
        Some(message) if except.is_empty() => {
            commit::commit_in(ctx, ws, message, &[], &BTreeMap::new()).map(|_| ())
        }
        _ => Err(materialize::dirty(paths)),
    }
}

/// What the re-run of a call's own cut record does with the workspace's edits ([`unsettled`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rerun {
    /// Settles none: they wait for the next call.
    Waits,
    /// Carries them: a `ws land -m` without a check sends them as its land's changes.
    Carries,
}

/// The edits of workspace `ws` that a call `op` with `message` commits, or carries, before it
/// moves the workspace, where their names are judged: a volume that folds case. None when the
/// call has no message, the files stand for another changeset (see [`settle_edits`]), or its own
/// cut record is there to re-run instead and `rerun` says the re-run settles none.
pub(crate) fn unsettled(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    message: Option<&str>,
    op: PendingOp,
    rerun: Rerun,
) -> Result<Vec<Change>, OpError> {
    // 1. Nothing is committed without a message, on files of another changeset, or where case
    //    is not folded.
    if message.is_none() || ws.file.materialized != ws.file.head || !ws.file.volume.case_insensitive
    {
        return Ok(Vec::new());
    }

    // 2. Nor when the call's own record is re-run, unless that re-run carries them.
    let cut = pending::read_pending(ctx.fs.as_ref(), &ws.dir)?;
    if rerun == Rerun::Waits && cut.is_some_and(|cut| cut.op == op && cut.head == ws.file.head) {
        return Ok(Vec::new());
    }

    // 3. The edits a commit takes.
    status::changes_of(ctx, ws, &Want::default())
}

/// The pending record of a call `op` in state `state` that was cut short on workspace `ws`'s
/// head, to re-run with its keys. A record of an older head is stale (`workspace.json` holds
/// its outcome) and goes, as does one of the same call in another state; one of another call on
/// this head is that call's to finish: `E_INVALID_ARG`.
pub(crate) fn cut_short(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    op: PendingOp,
    state: &str,
) -> Result<Option<Pending>, OpError> {
    let fs = ctx.fs.as_ref();
    let Some(cut) = pending::read_pending(fs, &ws.dir)? else {
        return Ok(None);
    };
    if cut.head == ws.file.head && cut.op == op && cut.state == state {
        return Ok(Some(cut));
    }
    if cut.head == ws.file.head && cut.op != op {
        let name = serde_json::to_value(cut.op).map_or_else(|_| "?".to_owned(), |v| v.to_string());
        return Err(OpError::new(
            ErrorCode::InvalidArg,
            format!("a ws {name} of this workspace was cut short: run it again first"),
        ));
    }
    pending::remove_pending(fs, &ws.dir)?;
    Ok(None)
}

/// The pending record of call `op` with `key` (and `rebase_key`) from workspace `ws`'s head,
/// onto or landing on `target`, in `state`.
pub(crate) fn record(
    op: PendingOp,
    key: &str,
    rebase_key: Option<&str>,
    ws: &Workspace,
    target: &str,
    state: &str,
) -> Pending {
    Pending {
        op,
        key: key.to_owned(),
        rebase_key: rebase_key.map(str::to_owned),
        head: ws.file.head.clone(),
        target: Some(target.to_owned()),
        attempt: 1,
        state: state.to_owned(),
        snapshot_key: None,
        edits: None,
        snapshot: None,
        edits_key: None,
    }
}

/// A new key for a store call: a uuid v7.
pub(crate) fn new_key() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// The conflict report `e`, an `E_CONFLICT`, carries.
fn report_of(e: &OpError) -> Result<ConflictReport, OpError> {
    let report = e.details.get("report").cloned().unwrap_or_default();
    serde_json::from_value(report).map_err(|parse| {
        OpError::new(
            ErrorCode::Internal,
            format!("the store's E_CONFLICT carries no report this build reads: {parse}"),
        )
    })
}

/// The response of a rebase that ended with `rebased`: with its snapshot, and the snapshot
/// again as `kept` when some of its edits were dropped.
fn response(rebased: &Rebased) -> WsRebaseResp {
    let done = &rebased.done;
    let mut out = WsRebaseResp::new(done.changeset.clone(), done.onto.clone());
    out.status = Some(done.status);
    if let Some((snapshot, dropped)) = &rebased.carried {
        out.snapshot = Some(snapshot.clone());
        out.kept = (!dropped.is_empty()).then(|| snapshot.clone());
        out.dropped.clone_from(dropped);
    }
    out
}

/// `E_INVALID_ARG` for a continue or an abort with no rebase in progress.
fn not_rebasing() -> OpError {
    OpError::new(
        ErrorCode::InvalidArg,
        "the workspace is not rebasing: there is nothing to continue or abort",
    )
}

/// Record `name` of workspace `ws`, in `.swarmws/`, parsed, if it is there.
pub(crate) fn read_record<T: DeserializeOwned>(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    name: &str,
) -> Result<Option<T>, OpError> {
    // 1. The bytes, if any.
    let file = format!("{SWARMWS_DIR}/{name}");
    let path = ws.dir.join(&file);
    let bytes = (ctx.fs.read(&path)).map_err(|e| io_error::io_failed(FsMethod::Read, &file, &e))?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };

    // 2. Parsed; a record this build cannot read is named.
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!("{file} is not a record this build reads: {e}"),
        )
    })
}

/// Writes `value` as record `name` of workspace `ws`, in `.swarmws/`, whole and durably.
pub(crate) fn write_record<T: Serialize>(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    name: &str,
    value: &T,
) -> Result<(), OpError> {
    let file = format!("{SWARMWS_DIR}/{name}");
    let bytes = serde_json::to_vec(value).expect("a workspace record serializes");
    (ctx.fs.atomic_replace(&ws.dir.join(&file), &bytes))
        .map_err(|e| io_error::io_failed(FsMethod::AtomicReplace, &file, &e))
}

/// Removes record `name` of workspace `ws`, in `.swarmws/`: an unlink, then a directory sync;
/// none there is removed already.
pub(crate) fn remove_record(ctx: &Ctx<'_>, ws: &Workspace, name: &str) -> Result<(), OpError> {
    // 1. The unlink.
    let file = format!("{SWARMWS_DIR}/{name}");
    match ctx.fs.remove(&ws.dir.join(&file)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error::io_failed(FsMethod::Remove, &file, &e)),
    }

    // 2. The removal made durable.
    let dir = ws.dir.join(SWARMWS_DIR);
    (ctx.fs.fsync_dir(&dir)).map_err(|e| io_error::io_failed(FsMethod::FsyncDir, &file, &e))
}

// Opens a store through `swarmops-ops`, which the Rattle build does not hold yet: Cargo's alone.
#[cfg(all(test, panic = "unwind"))]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use swarmops_api::{
        ChangeInput, ChangeOp, Identity, StatusAfter, StoreOps, WsCommitReq, WsCreateReq,
        WsResolveReq,
    };
    use swarmops_ops::LocalOps;
    use tempfile::TempDir;

    use super::*;
    use crate::hostfs::RealHost;
    use crate::materialize::Tree;
    use crate::{RealFs, create};

    /// A store whose workspace `w` an update left with a record naming its snapshot, cut short
    /// or stopped by a conflict: its directory, the store, the snapshot.
    struct Cut {
        /// Holds the store and the workspace.
        _tmp: TempDir,
        /// The store's root.
        root: PathBuf,
        /// The store.
        ops: LocalOps,
        /// The workspace's directory.
        dir: PathBuf,
        /// The snapshot the update's record names.
        snapshot: String,
    }

    impl Cut {
        /// What the workspace operations run with, as the test's agent.
        fn ctx(&self) -> Ctx<'_> {
            Ctx::new(
                &self.ops,
                self.root.clone(),
                Some(Identity::parse("agent/tester").unwrap()),
                Arc::new(RealFs::new()),
                Arc::new(RealHost::default()),
            )
        }

        /// The text changeset `id` holds at `path`.
        fn text_at(&self, id: &str, path: &str) -> String {
            let entry = Tree::new(&self.ops, id).entry(path).unwrap().unwrap();
            let got = materialize::fetch(&self.ops, vec![entry.id.as_str()]).unwrap();
            String::from_utf8(got[&entry.id].clone()).unwrap()
        }

        /// Writes `text` at `path` in the workspace.
        fn write(&self, path: &str, text: &str) {
            std::fs::write(self.dir.join(path), text).unwrap();
        }

        /// The text the workspace holds at `path`.
        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.dir.join(path)).unwrap()
        }
    }

    /// Commits `puts` on `parent` and moves `main` to it.
    fn commit_main(ops: &LocalOps, parent: Option<&str>, puts: &[(&str, &str)]) -> String {
        let changes = (puts.iter())
            .map(|(path, text)| {
                let mut out = ChangeInput::new((*path).to_owned(), ChangeOp::Put);
                out.content = Some(ContentInput::Inline((*text).to_owned()));
                out
            })
            .collect();
        let mut req = CommitReq::new(changes, "test");
        req.parent = parent.map(Into::into);
        req.advance = Some("main".to_owned());
        let who = Identity::parse("agent/tester").unwrap();
        ops.commit(&who, req).unwrap().changeset
    }

    /// Workspace `w` of a base of `a.txt`, `b.txt` and `d.txt`, `main` then moved on `b.txt`;
    /// `a.txt` edited, and an update cut right after its record named the snapshot of that edit
    /// (the M19 design §4.4, "the record naming S").
    fn cut_after_snapshot() -> Cut {
        // 1. A workspace on its base, `main` moved on.
        let (mut cut, base) = on_base();
        commit_main(&cut.ops, Some(&base), &[("b.txt", "1\n2\nthree\n")]);

        // 2. The edit, snapshotted behind the update's record, which then names it: the cut.
        cut.write("a.txt", "mine\n");
        let ctx = cut.ctx();
        let ws = Workspace::open(&ctx, Locate::Name("w".to_owned())).unwrap();
        let found = snapshot::scan(&ctx, &ws).unwrap();
        let mut record = record(PendingOp::Rebase, &new_key(), None, &ws, "main", STARTING);
        let snap = snapshot_first(&ctx, &ws, &mut record, found, None).unwrap();
        cut.snapshot = snap.snapshot;
        cut
    }

    /// A store and its workspace `w` of a base of `a.txt`, `b.txt` and `d.txt`, no snapshot
    /// named yet; the base.
    fn on_base() -> (Cut, String) {
        let tmp = tempfile::tempdir().unwrap();
        let root = swarmops_store::utf8_path::from_path(tmp.path())
            .unwrap()
            .join("store");
        let (ops, _) = LocalOps::init(&root, "acme").unwrap();
        let base = commit_main(
            &ops,
            None,
            &[("a.txt", "a\n"), ("b.txt", "1\n2\n3\n"), ("d.txt", "d\n")],
        );
        let dir = root.parent().unwrap().join("w");
        let cut = Cut {
            _tmp: tmp,
            root,
            ops,
            dir,
            snapshot: String::new(),
        };
        let mut req = WsCreateReq::new("w".to_owned());
        req.path = Some(cut.dir.display().to_string());
        req.base = base.as_str().into();
        req.all = true;
        req.status_after = StatusAfter::None;
        create(&cut.ctx(), req).unwrap();
        (cut, base)
    }

    /// Workspace `w` with line 2 of `b.txt` committed one way and `main` moved on it another;
    /// `a.txt` and line 1 of `b.txt` edited, and an update stopped by the conflict on `b.txt`,
    /// its record naming the snapshot of both edits.
    fn conflict_after_snapshot() -> Cut {
        // 1. The workspace's commit and `main`'s, of the same line.
        let (mut cut, base) = on_base();
        cut.write("b.txt", "1\nmine\n3\n");
        let mut req = WsCommitReq::new("w".to_owned(), "mine".to_owned());
        req.status_after = StatusAfter::None;
        commit::commit(&cut.ctx(), req).unwrap();
        commit_main(&cut.ops, Some(&base), &[("b.txt", "1\ntheirs\n3\n")]);

        // 2. The edits, then the update: a conflict, the record kept with its snapshot.
        cut.write("a.txt", "mine\n");
        cut.write("b.txt", "one\nmine\n3\n");
        let refused = update(&cut.ctx()).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict.as_str(), "{refused:?}");
        let record = pending::read_pending(&RealFs::new(), &cut.dir).unwrap();
        cut.snapshot = record.and_then(|record| record.snapshot).unwrap();
        cut
    }

    /// The update of workspace `w` onto `main`, started.
    fn update(ctx: &Ctx<'_>) -> Result<WsRebaseResp, OpError> {
        let mut req = WsRebaseReq::new("w".to_owned());
        req.action = WsRebaseAction::Start;
        req.status_after = StatusAfter::None;
        rebase(ctx, req)
    }

    /// An edit after the cut at a path the new head changed: the re-run snapshots it too and
    /// carries it (the M19 design §4.4, "Concurrent edits"), where every re-run used to refuse
    /// it as `E_WS_DIRTY` until it was discarded.
    #[test]
    fn rerun_after_snapshot_takes_the_new_edit() {
        // 1. The cut, then an edit of another line of the file `main` changed.
        let cut = cut_after_snapshot();
        cut.write("b.txt", "one\n2\n3\n");

        // 2. The re-run: a new snapshot holding it, merged onto the new head.
        let done = update(&cut.ctx()).unwrap();
        let snapshot = done.snapshot.expect("a snapshot");
        assert_ne!(snapshot, cut.snapshot);
        assert_eq!(cut.text_at(&snapshot, "b.txt"), "one\n2\n3\n");
        assert_eq!(cut.read("b.txt"), "one\n2\nthree\n");
        assert_eq!(cut.read("a.txt"), "mine\n");
    }

    /// Edits after the cut, of the snapshotted path and of another: the re-run's snapshot holds
    /// both as they are now, and the files keep them.
    #[test]
    fn rerun_loses_no_edit() {
        // 1. The cut, then the snapshotted path edited again and another path edited.
        let cut = cut_after_snapshot();
        cut.write("a.txt", "mine again\n");
        cut.write("d.txt", "d2\n");

        // 2. The re-run's snapshot holds both edits as they are now; the files too.
        let done = update(&cut.ctx()).unwrap();
        let snapshot = done.snapshot.expect("a snapshot");
        assert_eq!(cut.text_at(&snapshot, "a.txt"), "mine again\n");
        assert_eq!(cut.text_at(&snapshot, "d.txt"), "d2\n");
        assert_eq!(cut.read("a.txt"), "mine again\n");
        assert_eq!(cut.read("d.txt"), "d2\n");
        assert_eq!(cut.read("b.txt"), "1\n2\nthree\n");
    }

    /// A continue names what its resolutions replaced (the M19 design §4.4): the snapshot's edit
    /// of a path the continue resolved is in `dropped`, the snapshot is `kept` and holds that
    /// edit, the file holds the resolution, and the edit of another path is carried.
    #[test]
    fn continue_reports_resolved_paths() {
        // 1. The conflict, resolved by hand.
        let cut = conflict_after_snapshot();
        let ctx = cut.ctx();
        cut.write("b.txt", "1\nboth\n3\n");
        let mut req = WsResolveReq::new("w".to_owned());
        req.paths = vec!["b.txt".to_owned()];
        req.status_after = StatusAfter::None;
        resolve::resolve(&ctx, req).unwrap();

        // 2. Continued: the resolved path dropped, its edit kept by the snapshot.
        let mut req = WsRebaseReq::new("w".to_owned());
        req.action = WsRebaseAction::Continue;
        req.status_after = StatusAfter::None;
        let done = rebase(&ctx, req).unwrap();
        assert_eq!(done.snapshot.as_deref(), Some(&*cut.snapshot));
        assert_eq!(done.kept.as_deref(), Some(&*cut.snapshot));
        assert_eq!(done.dropped, ["b.txt"]);
        assert_eq!(cut.text_at(&cut.snapshot, "b.txt"), "one\nmine\n3\n");

        // 3. The files: the resolution at the dropped path, the other edit carried.
        assert_eq!(cut.read("b.txt"), "1\nboth\n3\n");
        assert_eq!(cut.read("a.txt"), "mine\n");
    }
}
