//! `ws commit` (§4.5 of the M5 design): the changed files hashed, the blobs the store lacks
//! uploaded, one keyed commit on the workspace's head, then `workspace.json`.
//!
//! ```text
//!  lock → a base the target left (E_WS_STALE, nothing written) → scan → sizes (E_TOO_LARGE)
//!       → hashes, bounded → journal/pending.json {key} (WS1)
//!       → blob_has; what is missing inline up to INLINE_BYTES, blob_put past it
//!       → commit{parent: head, {blob: id} | {inline}…, key}
//!       → workspace.json head (WS2) → index → the pending record removed
//! ```
//!
//! A sparse workspace's commit stays under its prefixes: a path named outside them, or an edit
//! the scan meets outside them, is `E_WS_OUTSIDE_PREFIXES` (the M15 design §5); only
//! `ws materialize` widens the prefixes.
//!
//! A crash between the store's commit and `workspace.json` leaves the pending record: the next
//! commit takes its key, and the store replays the same changeset (a keyed commit takes its
//! key's time). A commit the store refuses outright takes the record with it, as does one that
//! finds nothing left to commit.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value};
use swarmops_api::{
    BlobHasReq, BlobPutReq, ChangeInput, ChangeOp, CommitReq, CommitResp, ContentInput, ErrorCode,
    FileKind, ModeInput, OpError, WsCommitReq, WsCommitResp,
};
use swarmops_core::ObjectId;
use swarmops_store::MAX_OBJECT_LEN;

use crate::hold::{self, Done, Op};
use crate::index::{Index, Row, UNCONFIRMED};
use crate::io_error::unknown_variant;
use crate::materialize;
use crate::pending::{self, Pending, PendingOp};
use crate::rebase;
use crate::scan::{self, Blob, Change, HASH_BYTES_IN_FLIGHT, HostFile, Keep, Want};
use crate::state::{self, State};
use crate::status;
use crate::workspace::{self, Locate, Workspace};
use crate::{Ctx, after};

/// The ids one `blob_has` asks about.
const HAS_BATCH: usize = 1000;

/// The most paths an `E_WS_OUTSIDE_PREFIXES` names.
const MAX_OUTSIDE: usize = 20;

/// The most content bytes, as sent (inline or base64 text), that one commit request carries:
/// the memory it holds. A missing blob past what is left goes by `blob_put` first. It stays
/// under the store's 1 GiB a commit's contents may hold.
const INLINE_BYTES: u64 = 64 << 20;

/// What a commit does with the edits a scan meets off a sparse workspace's prefixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OffPrefixes {
    /// Refused: `ws commit`.
    Refuse,
    /// Left as they are: the commit of `ws rebase -m` and `ws land -m`.
    Leave,
}

/// How a blob the store lacked reaches it.
enum Sent {
    /// Put alone before the commit; whether that wrote it.
    Put(bool),
    /// Carried in the commit request: the content, and how many entries have yet to take it.
    Inline(ContentInput, u64),
}

/// One path the commit writes or removes.
struct Entry {
    /// The repository path.
    path: String,
    /// What it holds now: its kind and blob; none for a removal.
    put: Option<(FileKind, Blob)>,
    /// The host's file there, when the commit reads it.
    host: Option<HostFile>,
}

/// `ws_commit` in the workspace `req` names.
pub fn commit(ctx: &Ctx<'_>, req: WsCommitReq) -> Result<WsCommitResp, OpError> {
    // 1. The request's paths and modes, then the workspace under its lock.
    let WsCommitReq {
        workspace,
        message,
        paths,
        modes,
        status_after,
        ..
    } = req;
    let named = materialize::normalize(paths)?;
    let modes = modes_of(modes)?;
    let (mut ws, _held) = workspace::open_locked(ctx, &Locate::Name(workspace))?;
    status::refuse_stale(ctx.store, &ws.file)?;
    let from = ws.file.head.clone();

    // 2. The commit, then the status after it.
    let mut done = commit_with(ctx, &mut ws, message, &named, &modes, OffPrefixes::Refuse)?;
    done.status_after = after::attach(ctx, &ws, status_after);

    // 3. The hold record, the lock still held.
    hold::renew(ctx, &ws, &Done::new(Op::Commit, &from).made(1));
    Ok(done)
}

/// Commits the edits of workspace `ws`, whose lock the caller holds, under the `named` paths
/// (every path when empty) with `modes`: what `ws commit` does once it holds the lock, and what
/// `ws rebase -m` and `ws land -m` do first. A path named off a sparse workspace's prefixes is
/// refused; an edit the scan meets there is left. The response carries no status.
pub(crate) fn commit_in(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    message: String,
    named: &[String],
    modes: &BTreeMap<String, FileKind>,
) -> Result<WsCommitResp, OpError> {
    commit_with(ctx, ws, message, named, modes, OffPrefixes::Leave)
}

/// A workspace's edits, scanned and hashed, before anything is sent: what a commit takes, and
/// what `ws land -m` carries as its land's changes (the M16 design §4).
pub(crate) struct Edits {
    /// The paths written or removed, sorted.
    entries: Vec<Entry>,
    /// The scan that found them, whose index learns them once a changeset holds them.
    scanned: scan::Scanned,
}

impl Edits {
    /// The change list of the edits, the blobs the store lacks inline under the budget and put
    /// alone past it.
    pub(crate) fn changes(
        &self,
        ctx: &Ctx<'_>,
        ws: &Workspace,
    ) -> Result<Vec<ChangeInput>, OpError> {
        let mut sent = upload(ctx, ws, &self.entries, INLINE_BYTES)?;
        (self.entries.iter())
            .map(|entry| change_input(entry, &mut sent))
            .collect()
    }

    /// Workspace `ws` standing on `changeset`, which holds the edits on its head: `workspace.json`
    /// (WS2), then the index learns them.
    pub(crate) fn settle(
        self,
        ctx: &Ctx<'_>,
        ws: &mut Workspace,
        changeset: &str,
    ) -> Result<(), OpError> {
        let mut file = ws.file.clone();
        changeset.clone_into(&mut file.head);
        changeset.clone_into(&mut file.materialized);
        file.onto = None;
        state::replace(ctx.fs.as_ref(), &ws.dir, &file)?;
        ws.file = file;
        let Edits {
            entries,
            mut scanned,
        } = self;
        learn(&mut scanned.index, &entries);
        scanned.keep(&ws.dir, &scan::binding_of(ws), Keep::Always);
        Ok(())
    }
}

/// The edits of workspace `ws` that `ws land -m` lands, every path, those off a sparse
/// workspace's prefixes left as they are; `None` when there are none.
pub(crate) fn edits(ctx: &Ctx<'_>, ws: &Workspace) -> Result<Option<Edits>, OpError> {
    let edits = stage(ctx, ws, &[], &BTreeMap::new(), OffPrefixes::Leave)?;
    Ok((!edits.entries.is_empty()).then_some(edits))
}

/// [`commit_in`], doing with the edits the scan meets off the prefixes what `off` says.
fn commit_with(
    ctx: &Ctx<'_>,
    ws: &mut Workspace,
    message: String,
    named: &[String],
    modes: &BTreeMap<String, FileKind>,
    off: OffPrefixes,
) -> Result<WsCommitResp, OpError> {
    // 1. Steps 1 to 6: the edits, or nothing, an empty commit, and on a whole scan no commit
    //    cut short left to redo.
    let edits = stage(ctx, ws, named, modes, off)?;
    if edits.entries.is_empty() {
        if named.is_empty() {
            drop_cut_commit(ctx, ws)?;
        }
        return Err(OpError::new(
            ErrorCode::EmptyCommit,
            "the workspace has no change to commit",
        ));
    }

    // 7. The pending record, durable before the store hears of the commit (WS1).
    let key = pending_key(ctx, ws)?;

    // 8. The upload and the commit; a refusal wrote nothing, so its record has nothing to
    //    replay.
    let (done, puts) = match send(ctx, ws, &edits.entries, message, key) {
        Err(e) if refused(&e) => {
            pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;
            return Err(e);
        }
        sent => sent?,
    };
    let blobs_written = puts + done.blobs_written;

    // 10. The workspace stands on it (WS2); the index learns it; the record goes.
    let parent = ws.file.head.clone();
    edits.settle(ctx, ws, &done.changeset)?;
    pending::remove_pending(ctx.fs.as_ref(), &ws.dir)?;

    Ok(WsCommitResp::new(
        done.changeset,
        parent,
        done.files_changed,
        blobs_written,
        done.replayed,
    ))
}

/// Records `changes`, the edits a scan of workspace `ws` found, as one keyed commit on its head
/// with `message` and `key`: hashed where the scan did not, the blobs the store lacks uploaded.
/// The changeset; nothing of the workspace moves (the snapshot of an update, the M19 design §4.2).
pub(crate) fn record(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    changes: &[Change],
    message: &str,
    key: &str,
) -> Result<String, OpError> {
    // 1. The entries, none past what an object holds, each hashed.
    let mut entries = entries_of(changes, &BTreeMap::new());
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(entry) =
        (entries.iter()).find(|e| e.host.is_some_and(|h| h.meta.size > MAX_OBJECT_LEN))
    {
        let size = entry.host.map_or(0, |host| host.meta.size);
        return Err(too_large(&entry.path, size));
    }
    hash_missing(ctx, ws, &mut entries)?;

    // 2. The upload and the commit.
    let (done, _) = send(ctx, ws, &entries, message.to_owned(), key.to_owned())?;
    Ok(done.changeset)
}

/// Hashes the files of `changes` (of workspace `ws`) whose bytes the scan did not hash, under
/// the budget: each change then names its blob.
pub(crate) fn hash_changes(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    changes: &mut [Change],
) -> Result<(), OpError> {
    // 1. The entries, hashed.
    let mut entries = entries_of(changes, &BTreeMap::new());
    hash_missing(ctx, ws, &mut entries)?;

    // 2. Each blob back on its change, in the same order.
    for (change, entry) in changes.iter_mut().zip(entries) {
        if let (Some(new), Some((_, blob))) = (change.new.as_mut(), entry.put) {
            new.blob = Some(blob);
        }
    }
    Ok(())
}

/// The blobs of `entries` the store lacks, inline under the budget and put alone past it, then
/// one commit of them on workspace `ws`'s head with `message` and `key`: the store's answer, and
/// how many blobs a put wrote first.
fn send(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    entries: &[Entry],
    message: String,
    key: String,
) -> Result<(CommitResp, u64), OpError> {
    // 1. The blobs the store lacks: inline under the budget, put alone past it.
    let mut sent = upload(ctx, ws, entries, INLINE_BYTES)?;
    let puts = (sent.values())
        .filter(|sent| matches!(sent, Sent::Put(true)))
        .count();

    // 2. The commit, by blob id or inline, on the head's full id.
    let changes = (entries.iter())
        .map(|entry| change_input(entry, &mut sent))
        .collect::<Result<_, _>>()?;
    let mut req = CommitReq::new(changes, message);
    req.parent = Some(ws.file.head.as_str().into());
    req.idempotency_key = Some(key);
    let done = ctx.store.commit(&ws.who, req)?;
    Ok((done, u64::try_from(puts).unwrap_or(u64::MAX)))
}

/// Steps 1 to 6 of [`commit_with`]: the edits under `named` (every path when empty) with
/// `modes`, scanned, checked and hashed; none sent.
fn stage(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    named: &[String],
    modes: &BTreeMap<String, FileKind>,
    off: OffPrefixes,
) -> Result<Edits, OpError> {
    // 1. Not rebasing; a mode only where the volume drops the bit.
    if let State::Rebasing { .. } = ws.file.state {
        return Err(OpError::new(
            ErrorCode::UnresolvedConflicts,
            "the workspace is rebasing: finish the rebase before committing",
        )
        .with_hint("swarmops ws rebase --continue, or swarmops ws rebase --abort"));
    }
    if !modes.is_empty() && ws.file.volume.exec_bit {
        return Err(OpError::new(
            ErrorCode::InvalidArg,
            "this workspace's volume keeps the executable bit: set it on the file instead",
        ));
    }

    // 2. No path named (or of a mode) outside the prefixes: refused before the scan.
    refuse_outside(outside(ws, named, modes))?;

    // 3. What changed, under the named paths (and those of the modes); for `ws commit`, no edit
    //    off the prefixes either.
    let mut filter = named.to_vec();
    if !named.is_empty() {
        filter.extend(modes.keys().cloned());
    }
    let want = Want {
        paths: filter,
        full: false,
    };
    let scanned = scan::scan(ctx, ws, &want)?;
    if off == OffPrefixes::Refuse {
        refuse_outside(scanned.outside.clone())?;
    }

    // 4. The entries: each change, and each mode asked for.
    let mut entries = entries_of(&scanned.changes, modes);
    entries.extend(mode_only(&scanned.index, &scanned.changes, modes));
    entries.sort_by(|a, b| a.path.cmp(&b.path));

    // 5. No file past what an object holds, before anything is read or sent.
    if let Some(entry) =
        (entries.iter()).find(|e| e.host.is_some_and(|h| h.meta.size > MAX_OBJECT_LEN))
    {
        let size = entry.host.map_or(0, |host| host.meta.size);
        return Err(too_large(&entry.path, size));
    }

    // 6. The bytes the scan did not hash, hashed under the budget.
    hash_missing(ctx, ws, &mut entries)?;
    Ok(Edits { entries, scanned })
}

/// The modes asked for, by repository path: `exec` or `file` only.
fn modes_of(modes: BTreeMap<String, ModeInput>) -> Result<BTreeMap<String, FileKind>, OpError> {
    let mut out = BTreeMap::new();
    for (path, mode) in modes {
        let kind = match mode {
            ModeInput::File => FileKind::File,
            ModeInput::Exec => FileKind::Exec,
            ModeInput::Symlink => {
                return Err(OpError::new(
                    ErrorCode::InvalidArg,
                    format!("{path:?}: a mode is exec or file; a symlink is made on the host"),
                ));
            }
            _ => return Err(unknown_variant("ModeInput")),
        };
        let [path] = materialize::normalize(vec![path])?
            .try_into()
            .expect("one path in, one out");
        out.insert(path, kind);
    }
    Ok(out)
}

/// Whether the store refused a commit outright, nothing written: a rebase's refusals, or a
/// change list that changes nothing. The record has nothing left to redo: with an explicit
/// parent and no advance the store replays no key, and a redo of a commit it made makes that
/// changeset again (a keyed commit takes its key's time) instead of a refusal.
fn refused(e: &OpError) -> bool {
    rebase::refused(e) || e.code == ErrorCode::EmptyCommit.as_str()
}

/// Removes the record of a commit cut short in workspace `ws` once a whole scan finds nothing to
/// commit: a commit the store made leaves its edits unindexed, so none was made, or one never
/// answered whose edits are gone. An older build left such a record after a refusal.
fn drop_cut_commit(ctx: &Ctx<'_>, ws: &Workspace) -> Result<(), OpError> {
    let fs = ctx.fs.as_ref();
    match pending::read_pending(fs, &ws.dir)? {
        Some(cut) if cut.op == PendingOp::Commit => pending::remove_pending(fs, &ws.dir),
        _ => Ok(()),
    }
}

/// The `named` paths and those of `modes` outside workspace `ws`'s prefixes; none for a
/// workspace of the whole tree.
fn outside(ws: &Workspace, named: &[String], modes: &BTreeMap<String, FileKind>) -> Vec<String> {
    if ws.file.all {
        return Vec::new();
    }
    (named.iter())
        .chain(modes.keys())
        .filter(|path| !materialize::covered(path, &ws.file.prefixes))
        .cloned()
        .collect()
}

/// `E_WS_OUTSIDE_PREFIXES` naming `paths` (sorted, the first 20), when there are any: edits off
/// a sparse workspace's prefixes, which only `ws materialize` widens. Nothing was changed.
pub(crate) fn refuse_outside(mut paths: Vec<String>) -> Result<(), OpError> {
    // 1. None: nothing to refuse.
    paths.sort();
    paths.dedup();
    let Some(first) = paths.first().cloned() else {
        return Ok(());
    };

    // 2. The first 20, in the message and the details; the hint widens to the first.
    let named: Vec<Value> = (paths.iter())
        .take(MAX_OUTSIDE)
        .map(|path| Value::from(path.as_str()))
        .collect();
    Err(OpError::new(
        ErrorCode::WsOutsidePrefixes,
        format!(
            "the workspace holds edits outside its prefixes: {}",
            Value::from(named.clone())
        ),
    )
    .with_details(Map::from_iter([("paths".to_owned(), Value::from(named))]))
    .with_hint(format!("swarmops ws materialize {first}")))
}

/// The entries of `changes`, each put of the kind `modes` names for it, if any.
fn entries_of(changes: &[Change], modes: &BTreeMap<String, FileKind>) -> Vec<Entry> {
    (changes.iter())
        .map(|change| {
            let Some(host) = change.new else {
                return Entry {
                    path: change.path.clone(),
                    put: None,
                    host: None,
                };
            };
            let kind = match modes.get(&change.path) {
                Some(kind) if host.kind != FileKind::Symlink => *kind,
                _ => host.kind,
            };
            Entry {
                path: change.path.clone(),
                put: host.blob.map(|blob| (kind, blob)),
                host: Some(HostFile { kind, ..host }),
            }
        })
        .collect()
}

/// The entries of the modes asked for at paths the scan found unchanged: the head's blob, the
/// mode asked for, where it is not the head's already.
fn mode_only(index: &Index, changes: &[Change], modes: &BTreeMap<String, FileKind>) -> Vec<Entry> {
    let found: BTreeSet<&str> = changes.iter().map(|change| change.path.as_str()).collect();
    (modes.iter())
        .filter(|(path, _)| !found.contains(path.as_str()))
        .filter_map(|(path, kind)| {
            let at = index.rows.binary_search_by(|row| row.path.cmp(path)).ok()?;
            let row = &index.rows[at];
            (row.mode != FileKind::Symlink && row.mode != *kind).then(|| Entry {
                path: path.clone(),
                put: Some((*kind, row.blob)),
                host: None,
            })
        })
        .collect()
}

/// Hashes the entries whose bytes the scan did not hash, at most [`HASH_BYTES_IN_FLIGHT`] bytes
/// at once; one gone since the scan is `E_IO_TRANSIENT`, to run again.
fn hash_missing(ctx: &Ctx<'_>, ws: &Workspace, entries: &mut [Entry]) -> Result<(), OpError> {
    // 1. Those to hash.
    let todo: Vec<(usize, (String, HostFile))> = (entries.iter().enumerate())
        .filter(|(_, entry)| entry.put.is_none())
        .filter_map(|(at, entry)| Some((at, (entry.path.clone(), entry.host?))))
        .collect();
    let files: Vec<(String, HostFile)> = todo.iter().map(|(_, file)| file.clone()).collect();

    // 2. Hashed in parallel, under the budget.
    let blobs = scan::hash_all(ctx.host.as_ref(), &ws.dir, &files, HASH_BYTES_IN_FLIGHT)?;
    for ((at, (path, host)), blob) in todo.into_iter().zip(blobs) {
        let Some(blob) = blob else {
            return Err(changed_meanwhile(&path));
        };
        entries[at].put = Some((host.kind, blob));
    }
    Ok(())
}

/// The key of this commit: the pending record's, when a commit on this head was cut short;
/// else a new uuid v7, recorded durably first.
fn pending_key(ctx: &Ctx<'_>, ws: &Workspace) -> Result<String, OpError> {
    // 1. A commit cut short on this head: its key, to replay it.
    let fs = ctx.fs.as_ref();
    match pending::read_pending(fs, &ws.dir)? {
        Some(cut) if cut.op == PendingOp::Commit && cut.head == ws.file.head => return Ok(cut.key),
        Some(cut) if cut.op != PendingOp::Commit => {
            return Err(OpError::new(
                ErrorCode::InvalidArg,
                format!(
                    "a ws {} of this workspace was cut short: run it again first",
                    serde_json::to_value(cut.op).map_or_else(|_| "?".to_owned(), |v| v.to_string())
                ),
            ));
        }
        _ => {}
    }

    // 2. A new key, durable before the store call.
    let key = uuid::Uuid::now_v7().to_string();
    let record = Pending {
        op: PendingOp::Commit,
        key: key.clone(),
        rebase_key: None,
        head: ws.file.head.clone(),
        target: None,
        attempt: 1,
        state: "committing".to_owned(),
        snapshot_key: None,
        edits: None,
        snapshot: None,
        edits_key: None,
    };
    pending::write_pending(fs, &ws.dir, &record)?;
    Ok(key)
}

/// The blobs of `entries` the store lacks, asked in batches, each read from its file, which
/// must still hold it: carried inline while their text, once per entry holding it, fits in
/// `budget` bytes; past that, put alone. By blob id.
fn upload(
    ctx: &Ctx<'_>,
    ws: &Workspace,
    entries: &[Entry],
    budget: u64,
) -> Result<HashMap<String, Sent>, OpError> {
    // 1. Each blob once, with the first file that holds it and how many entries hold it.
    let mut wanted: HashMap<String, (&Entry, u64)> = HashMap::new();
    for entry in entries {
        if let (Some((_, blob)), Some(_)) = (entry.put, entry.host) {
            let held = wanted
                .entry(ObjectId::new(blob).to_hex())
                .or_insert((entry, 0));
            held.1 += 1;
        }
    }
    let mut ids: Vec<String> = wanted.keys().cloned().collect();
    ids.sort_by(|a, b| wanted[a].0.path.cmp(&wanted[b].0.path));

    // 2. Those the store lacks, asked in batches.
    let mut missing = Vec::new();
    for batch in ids.chunks(HAS_BATCH) {
        let present = ctx.store.blob_has(BlobHasReq::new(batch.to_vec()))?;
        let present: BTreeSet<String> = present.present.into_iter().collect();
        missing.extend(batch.iter().filter(|id| !present.contains(*id)).cloned());
    }

    // 3. Each read from its file, which must still hold it, then inline or put.
    let mut sent = HashMap::new();
    let mut left = budget;
    for id in missing {
        let (entry, held) = wanted[&id];
        let host = entry
            .host
            .expect("only entries read from the host are uploaded");
        let abs = ws.dir.join(&entry.path);
        let bytes = scan::content(ctx.host.as_ref(), &abs, host.meta.kind)
            .map_err(|e| materialize::host_failed(&entry.path, &e))?;
        if ObjectId::new(scan::blob_id(&bytes)).to_hex() != id {
            return Err(changed_meanwhile(&entry.path));
        }
        let (content, len) = match String::from_utf8(bytes) {
            Ok(text) => {
                let len = text.len();
                (ContentInput::Inline(text), len)
            }
            Err(e) => {
                let text = STANDARD.encode(e.into_bytes());
                let len = text.len();
                (ContentInput::Base64(text), len)
            }
        };

        // 4. Inline while it fits, once per entry holding it; else put alone.
        let cost = u64::try_from(len).unwrap_or(u64::MAX).saturating_mul(held);
        if cost <= left {
            left -= cost;
            sent.insert(id, Sent::Inline(content, held));
            continue;
        }
        let put = ctx.store.blob_put(&ws.who, BlobPutReq::new(content))?;
        sent.insert(id, Sent::Put(put.written));
    }
    Ok(sent)
}

/// The change list's line of `entry`: a put in its kind, of the content `sent` carries inline
/// for its blob (taken from `sent`) or else by blob id, or a delete. `E_INTERNAL` for a kind
/// this build does not know.
fn change_input(entry: &Entry, sent: &mut HashMap<String, Sent>) -> Result<ChangeInput, OpError> {
    let Some((kind, blob)) = entry.put else {
        return Ok(ChangeInput::new(entry.path.clone(), ChangeOp::Delete));
    };
    let mode = match kind {
        FileKind::File => ModeInput::File,
        FileKind::Exec => ModeInput::Exec,
        FileKind::Symlink => ModeInput::Symlink,
        _ => return Err(unknown_variant("FileKind")),
    };
    let id = ObjectId::new(blob).to_hex();
    let inline = if entry.host.is_some() {
        take_inline(sent, &id)
    } else {
        None
    };
    let content = inline.unwrap_or(ContentInput::Blob(id));
    let mut out = ChangeInput::new(entry.path.clone(), ChangeOp::Put);
    out.content = Some(content);
    out.mode = Some(mode);
    Ok(out)
}

/// The content `sent` carries inline for blob `id`, for one of the entries holding it: moved
/// out for the last of them, so that a request holds each text once per entry and `sent` keeps
/// no second copy. None when the blob is not inline.
fn take_inline(sent: &mut HashMap<String, Sent>, id: &str) -> Option<ContentInput> {
    // 1. An entry before the last: a copy, which the budget counted.
    let Some(Sent::Inline(content, left)) = sent.get_mut(id) else {
        return None;
    };
    if *left > 1 {
        *left -= 1;
        return Some(content.clone());
    }

    // 2. The last: the text itself.
    match sent.remove(id) {
        Some(Sent::Inline(content, _)) => Some(content),
        _ => None,
    }
}

/// The index's rows after the commit of `entries`: a removal's row gone, a put's row its kind
/// and blob, with the stat the scan took of its file (hashed again if it moved since).
fn learn(index: &mut Index, entries: &[Entry]) {
    for entry in entries {
        // 1. Where its row is, or goes.
        let found = (index.rows).binary_search_by(|row| row.path.as_str().cmp(&entry.path));

        // 2. Removed, or written.
        let Some((kind, blob)) = entry.put else {
            if let Ok(at) = found {
                index.rows.remove(at);
            }
            continue;
        };
        let old = found.ok().map(|at| &index.rows[at]);
        let (size, mtime_ns, inode) = match (entry.host, old) {
            (Some(host), _) => (host.meta.size, host.meta.mtime_ns, host.meta.inode),
            (None, Some(old)) => (old.size, old.mtime_ns, old.inode),
            (None, None) => (0, UNCONFIRMED, 0),
        };
        let row = Row {
            path: entry.path.clone(),
            size,
            mtime_ns,
            inode,
            mode: kind,
            blob,
        };
        match found {
            Ok(at) => index.rows[at] = row,
            Err(at) => index.rows.insert(at, row),
        }
    }
}

/// `E_TOO_LARGE` for the file at `path`, of `size` bytes.
fn too_large(path: &str, size: u64) -> OpError {
    OpError::new(
        ErrorCode::TooLarge,
        format!("{path} holds {size} bytes, past the {MAX_OBJECT_LEN} an object holds"),
    )
    .with_details(Map::from_iter([
        ("path".to_owned(), Value::from(path)),
        ("size".to_owned(), Value::from(size)),
        ("max".to_owned(), Value::from(MAX_OBJECT_LEN)),
    ]))
}

/// `E_IO_TRANSIENT` for a file that changed while the commit read it.
fn changed_meanwhile(path: &str) -> OpError {
    OpError::new(
        ErrorCode::IoTransient,
        format!("{path} changed while the commit read it: run the commit again"),
    )
    .with_details(Map::from_iter([("path".to_owned(), Value::from(path))]))
}

// Opens a store through `swarmops-ops`, which the Rattle build does not hold yet: Cargo's alone.
#[cfg(all(test, panic = "unwind"))]
mod tests {

    use std::sync::Arc;

    use swarmops_api::{Identity, StatusAfter, StoreOps, WsCreateReq};
    use swarmops_ops::LocalOps;

    use super::*;
    use crate::hostfs::RealHost;
    use crate::{RealFs, create};

    /// The budget the test passes in place of [`INLINE_BYTES`].
    const SMALL_BUDGET: u64 = 1024;

    /// Under a 1 KiB budget, the missing blob past it is put alone and the two that fit stay
    /// inline: the store then holds the one put and neither inline one.
    #[test]
    fn a_blob_past_the_inline_budget_is_put_alone() {
        // 1. A store, a workspace of it, two small new files and one of 2 KiB.
        let tmp = tempfile::tempdir().unwrap();
        let root = swarmops_store::utf8_path::from_path(tmp.path())
            .unwrap()
            .join("store");
        let (ops, _) = LocalOps::init(&root, "acme").unwrap();
        let who = Identity::parse("agent/tester").unwrap();
        let mut seed = ChangeInput::new("src/a.txt".to_owned(), ChangeOp::Put);
        seed.content = Some(ContentInput::Inline("a\n".to_owned()));
        let base = ops
            .commit(&who, CommitReq::new(vec![seed], "seed"))
            .unwrap();
        let ctx = Ctx::new(
            &ops,
            root.clone(),
            Some(who),
            Arc::new(RealFs::new()),
            Arc::new(RealHost::default()),
        );
        let dir = root.parent().unwrap().join("w");
        let mut req = WsCreateReq::new("w".to_owned());
        req.path = Some(dir.display().to_string());
        req.base = base.changeset.as_str().into();
        req.prefixes = vec!["src".to_owned()];
        req.status_after = StatusAfter::None;
        create(&ctx, req).unwrap();
        let big = "b".repeat(2048);
        for (path, text) in [
            ("src/one.txt", "one\n"),
            ("src/two.txt", "two\n"),
            ("src/big.txt", &big),
        ] {
            std::fs::write(dir.join(path), text).unwrap();
        }

        // 2. The entries a commit makes of them, hashed.
        let ws = Workspace::open(&ctx, Locate::Name("w".to_owned())).unwrap();
        let want = Want {
            paths: Vec::new(),
            full: false,
        };
        let scanned = scan::scan(&ctx, &ws, &want).unwrap();
        let mut entries = entries_of(&scanned.changes, &BTreeMap::new());
        hash_missing(&ctx, &ws, &mut entries).unwrap();

        // 3. Sent under the small budget: the big one put, the small ones inline.
        let sent = upload(&ctx, &ws, &entries, SMALL_BUDGET).unwrap();
        let id_of = |text: &str| ObjectId::new(scan::blob_id(text.as_bytes())).to_hex();
        assert!(matches!(sent[&id_of(&big)], Sent::Put(true)));
        for text in ["one\n", "two\n"] {
            assert!(matches!(
                sent[&id_of(text)],
                Sent::Inline(ContentInput::Inline(_), 1)
            ));
        }

        // 4. The store holds the one put, not yet the inline ones.
        let ids = vec![id_of(&big), id_of("one\n"), id_of("two\n")];
        let present = ops.blob_has(BlobHasReq::new(ids)).unwrap().present;
        assert_eq!(present, [id_of(&big)]);
    }

    /// Content carried inline moves into the change list: the last entry holding a blob takes
    /// the text that was read, so the request is the only copy; an entry before it takes a
    /// copy, which the budget counted.
    #[test]
    fn inline_content_moves_into_the_changes() {
        // 1. `a` and `b` hold one blob, `c` another; all three read from the host.
        let meta = crate::hostfs::HostMeta {
            kind: crate::hostfs::HostKind::File,
            size: 7,
            mtime_ns: 15,
            inode: 7,
            mode: 0o644,
        };
        let entry = |path: &str, fill| Entry {
            path: path.to_owned(),
            put: Some((FileKind::File, [fill; 32])),
            host: Some(HostFile {
                kind: FileKind::File,
                meta,
                blob: None,
            }),
        };
        let entries = [entry("a", 1), entry("b", 1), entry("c", 2)];

        // 2. Both blobs inline, as an upload leaves them; where their text is.
        let shared = "shared\n".to_owned();
        let alone = "alone\n".to_owned();
        let read = [shared.as_ptr(), alone.as_ptr()];
        let id_of = |fill| ObjectId::new([fill; 32]).to_hex();
        let mut sent = HashMap::from([
            (id_of(1), Sent::Inline(ContentInput::Inline(shared), 2)),
            (id_of(2), Sent::Inline(ContentInput::Inline(alone), 1)),
        ]);

        // 3. The change list: every entry inline.
        let changes: Vec<ChangeInput> = (entries.iter())
            .map(|entry| change_input(entry, &mut sent).unwrap())
            .collect();
        let text_of = |change: &ChangeInput| match &change.content {
            Some(ContentInput::Inline(text)) => (text.clone(), text.as_ptr()),
            other => panic!("{} is not inline: {other:?}", change.path),
        };
        let texts: Vec<(String, *const u8)> = changes.iter().map(text_of).collect();
        let held: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(held, ["shared\n", "shared\n", "alone\n"]);

        // 4. The last holder of each blob has the text that was read; nothing is left behind.
        assert_ne!(texts[0].1, read[0], "the first holder takes a copy");
        assert_eq!(texts[1].1, read[0], "the last holder takes the text read");
        assert_eq!(texts[2].1, read[1], "the only holder takes the text read");
        assert!(sent.is_empty(), "no inline content is left behind");
    }

    /// A put's row takes the scan's stat of its file; a removal's row goes; a mode-only put
    /// keeps the row's stat.
    #[test]
    fn the_index_learns_what_a_commit_wrote() {
        // 1. Two rows.
        let row = |path: &str, fill| Row {
            path: path.to_owned(),
            size: 1,
            mtime_ns: 10,
            inode: 5,
            mode: FileKind::File,
            blob: [fill; 32],
        };
        let mut index = Index {
            written_ns: 20,
            rows: vec![row("a", 1), row("b", 2)],
        };

        // 2. `a` removed, `b` made executable in place, `c` added.
        let meta = crate::hostfs::HostMeta {
            kind: crate::hostfs::HostKind::File,
            size: 9,
            mtime_ns: 15,
            inode: 7,
            mode: 0o644,
        };
        let entries = [
            Entry {
                path: "a".to_owned(),
                put: None,
                host: None,
            },
            Entry {
                path: "b".to_owned(),
                put: Some((FileKind::Exec, [2; 32])),
                host: None,
            },
            Entry {
                path: "c".to_owned(),
                put: Some((FileKind::File, [3; 32])),
                host: Some(HostFile {
                    kind: FileKind::File,
                    meta,
                    blob: None,
                }),
            },
        ];
        learn(&mut index, &entries);

        // 3. Two rows: `b` with its stat, `c` with the scan's.
        let shown: Vec<(&str, u64, i64, FileKind)> = (index.rows.iter())
            .map(|r| (r.path.as_str(), r.size, r.mtime_ns, r.mode))
            .collect();
        assert_eq!(
            shown,
            [("b", 1, 10, FileKind::Exec), ("c", 9, 15, FileKind::File)]
        );
        assert_eq!(index.rows[1].blob, [3; 32]);
    }
}
