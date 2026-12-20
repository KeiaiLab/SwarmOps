//! The scan of `ws status` (§4.1 of the M5 design): one configured walk over the prefixes, on
//! `SCAN_THREADS` (8) threads, stats through `HostFs` each tracked row where it meets the row's
//! entry and finds the untracked additions beside them; the rows it does not meet are stat'd
//! apart; the files are hashed with at most [`HASH_BYTES_IN_FLIGHT`] bytes held at once (the
//! M19 design §8.1).
//!
//! ```text
//!  index.bin (or the head's tree, rebuilt) ──▶ rows
//!                                               │
//!  walker(root, prefixes) ──▶ a row's entry ────┴─▶ symlink_metadata ──┐
//!       │                 ──▶ a row it never met (ignored, gone) ──────┤
//!       │                                                              │ stat equal, mtime
//!       │                                                              │ before the index
//!       │                                                              ├──────────▶ unchanged
//!       │                                                              └─ else hashed ─▶ unchanged,
//!       │                                                                 row refreshed; or changed
//!       ├─▶ files the rows lack and no ignore file names ──▶ added
//!       └─▶ the topmost entries off the prefixes no ignore file names ──▶ outside
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};

use ignore::{WalkBuilder, WalkState};
use rayon::prelude::*;
use swarmops_api::{FileKind, OpError, StoreOps, WsChangeKind};
use swarmops_core::{ObjectId, ObjectKind};

use crate::hostfs::{HostFs, HostKind, HostMeta};
use crate::index::{self, Extent, Index, Row, UNCONFIRMED};
use crate::materialize::{self, Tree};
use crate::state::{SWARMWS_DIR, Volume};
use crate::volume::EXEC_BITS;
use crate::workspace::Workspace;
use crate::{Ctx, io_error};

/// The most bytes of file content the hasher holds at once: a file is read only when its size
/// fits what is left, else it waits; a larger file runs alone.
pub const HASH_BYTES_IN_FLIGHT: u64 = 1 << 30;

/// The threads of a scan's walk and of its stats apart: one bounded count in place of rayon's
/// global pool (a thread per core) and `ignore`'s default. 8 is the figure of the M14 profile's
/// lead for the parallel stat (the M19 design §8.1); a constant, not a setting.
const SCAN_THREADS: usize = 8;

/// The walks again a scan makes when a path the walk listed as a file or a symlink is another
/// kind when the scan looks at it (the M19 design §8.3): 3 more walks after the first, then
/// `E_IO_TRANSIENT` naming the path. A constant, not a setting.
const KIND_RETRIES: usize = 3;

/// The custom ignore file, read beside each `.gitignore`, in its syntax.
pub const SWARMIGNORE: &str = ".swarmignore";

/// A blob's id, as the index holds it.
pub(crate) type Blob = [u8; 32];

/// Where a walk's threads note the entries they met off the prefixes.
type Strays = Arc<Mutex<Vec<String>>>;

/// An untracked file a walk found, with its stat.
type Found = (String, HostMeta);

/// The names in one directory, as the host lists them; none for a directory that is not there.
type Names = Option<Arc<BTreeSet<String>>>;

/// The names in each directory a spelling check read ([`Pass::spelled`]), by the directory's
/// repository path (the root's is empty).
type Listings = Mutex<BTreeMap<String, Names>>;

/// What a scan looks at.
#[derive(Debug, Clone, Default)]
pub(crate) struct Want {
    /// Only these repository paths and what is below them; every path when empty.
    pub(crate) paths: Vec<String>,
    /// Hash every tracked file, trusting no stat.
    pub(crate) full: bool,
}

/// One changed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// The repository path.
    pub(crate) path: String,
    /// What changed.
    pub(crate) kind: WsChangeKind,
    /// What the head holds there, if anything.
    pub(crate) old: Option<(FileKind, Blob)>,
    /// What the host holds there, if anything.
    pub(crate) new: Option<HostFile>,
}

/// A file the host holds at a changed path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostFile {
    /// Its kind, as the workspace records it (§3.3: a symlink a volume cannot make is a file
    /// holding its target; the mode of a volume without the bit is the index's).
    pub(crate) kind: FileKind,
    /// Its stat, taken during the scan.
    pub(crate) meta: HostMeta,
    /// Its blob, when the scan hashed it.
    pub(crate) blob: Option<Blob>,
}

/// What a scan found: the changes in path order, and the index refreshed with what it learned.
pub(crate) struct Scanned {
    /// The changes, by path.
    pub(crate) changes: Vec<Change>,
    /// The rows, refreshed where a hash found a file unchanged.
    pub(crate) index: Index,
    /// Whether `index` differs from the one read (rebuilt or refreshed).
    pub(crate) refreshed: bool,
    /// The topmost entries off a sparse workspace's prefixes that no ignore file names, and
    /// those its tree holds there that are on disk or are ignore files the walk lacks
    /// ([`materialize::tree_outside`]), sorted: edits a commit of it refuses.
    pub(crate) outside: Vec<String>,
    /// The temp file the next index is written through; its mtime is `index.written_ns`. None
    /// where `.swarmws/` takes no file: the index is not written then.
    pub(crate) temp: Option<tempfile::NamedTempFile>,
}

impl Scanned {
    /// Writes the index, bound to `binding`, if it changed and can be written; a cache, so a
    /// failure leaves the next scan to rebuild it.
    pub(crate) fn keep(self, dir: &Path, binding: &str, force: Keep) -> Vec<Change> {
        let Scanned {
            changes,
            index,
            refreshed,
            temp,
            ..
        } = self;
        if let Some(temp) = temp
            && (refreshed || force == Keep::Always)
        {
            let _ = index::write(dir, temp, binding, &index);
        }
        changes
    }
}

/// Whether [`Scanned::keep`] writes an index that did not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// Only when it changed.
    IfChanged,
    /// Always: it stands for something new.
    Always,
}

/// The walker of the untracked additions below `root`, under `prefixes` (the whole tree when
/// empty): the one configuration `status`, `--full` and the tests share (§4.1 (2)). The tree's
/// `.gitignore` files apply with no `.git` anywhere, `.swarmignore` files beside them; dotfiles
/// are listed; nothing above `root`, no `.ignore` and no host-wide exclude is read; no link is
/// followed; `.swarmws` at the root and every `.git` directory are skipped.
pub fn walker(root: &Path, prefixes: &[String]) -> WalkBuilder {
    configured(root, prefixes, None)
}

/// The walker of [`walker`], noting in `strays`, when given, each entry it does not enter for
/// lying off the prefixes: only entries no ignore file names reach the filter, so these are the
/// topmost edits outside the prefixes (a directory's path, not what it holds).
fn configured(root: &Path, prefixes: &[String], strays: Option<Strays>) -> WalkBuilder {
    // 1. Away from the defaults, which are git's inside a repository.
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .git_ignore(true)
        .require_git(false)
        .add_custom_ignore_filename(SWARMIGNORE)
        .hidden(false)
        .parents(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false)
        .follow_links(false);

    // 2. The workspace's own state, nested repositories' state, and what lies off the prefixes.
    let root = root.to_path_buf();
    let prefixes = prefixes.to_vec();
    builder.filter_entry(move |entry| {
        let Some(rel) = relative(&root, entry.path()) else {
            return true;
        };
        let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
        if rel == SWARMWS_DIR || (is_dir && entry.file_name() == ".git") {
            return false;
        }
        if prefixes.is_empty() || materialize::covered(&rel, &prefixes) || leads_to(&rel, &prefixes)
        {
            return true;
        }

        // 3. Off the prefixes: noted, not entered.
        if let Some(strays) = &strays {
            strays.lock().expect("no walker panicked").push(rel);
        }
        false
    });
    builder
}

/// The topmost entries off the prefixes of sparse workspace `ws` that no ignore file names, and
/// those of [`materialize::tree_outside`], sorted; none for a workspace of the whole tree. Only
/// the directories above the prefixes are read: what `ws land` refuses before anything else.
pub(crate) fn outside(ctx: &Ctx<'_>, ws: &Workspace) -> Result<Vec<String>, OpError> {
    // 1. Nothing is off the prefixes of the whole tree.
    if ws.file.all {
        return Ok(Vec::new());
    }

    // 2. The walk, entering no directory under a prefix.
    let strays = Strays::default();
    let failed = Mutex::new(None);
    let prefixes = &ws.file.prefixes;
    configured(&ws.dir, prefixes, Some(Arc::clone(&strays)))
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        failed
                            .lock()
                            .expect("no walker panicked")
                            .get_or_insert(e.to_string());
                        return WalkState::Quit;
                    }
                };
                let under = relative(&ws.dir, entry.path())
                    .is_some_and(|rel| materialize::covered(&rel, prefixes));
                if under {
                    WalkState::Skip
                } else {
                    WalkState::Continue
                }
            })
        });
    walk_failed(failed)?;

    // 3. With what the tree holds there, in path order.
    let tree = materialize::tree_outside(ctx.store, ctx.host.as_ref(), ws)?;
    Ok(joined(sorted(&strays), tree))
}

/// Scans workspace `ws` as `want` says: its changes against its head, and its index refreshed.
pub(crate) fn scan(ctx: &Ctx<'_>, ws: &Workspace, want: &Want) -> Result<Scanned, OpError> {
    scan_on(ctx, ws, want, SCAN_THREADS)
}

/// [`scan`] on `threads` threads.
fn scan_on(ctx: &Ctx<'_>, ws: &Workspace, want: &Want, threads: usize) -> Result<Scanned, OpError> {
    // 1. The next index's temp first: its mtime is the filesystem's clock before any stat.
    let dir = &ws.dir;
    let temp = tempfile::Builder::new()
        .prefix("index.")
        .tempfile_in(dir.join(SWARMWS_DIR))
        .ok();
    let written_ns = temp.as_ref().and_then(stamp).unwrap_or(i64::MAX);

    // 2. The rows: the index, or the head's tree rebuilt.
    let binding = binding_of(ws);
    let (mut index, mut refreshed) = match index::read(dir, &binding) {
        Some(index) => (index, false),
        None => (rebuild(ctx.store, ws)?, true),
    };
    let stale_ns = if refreshed {
        i64::MIN
    } else {
        index.written_ns
    };
    index.written_ns = written_ns;

    // 3. The one walk: the wanted rows' stats and the untracked files; those rows whose stat
    //    says nothing, hashed.
    let wanted = |path: &str| want.paths.is_empty() || materialize::covered(path, &want.paths);
    let host = ctx.host.as_ref();
    let pass = Pass {
        host,
        ws,
        index: &index,
        stale_ns,
        want,
    };
    let Walked {
        looks,
        added,
        strays,
    } = pass.walk(threads)?;
    let to_hash: Vec<(String, HostFile)> = (looks.iter())
        .filter(|look| look.hash)
        .filter_map(|look| Some((index.rows[look.at].path.clone(), look.file?)))
        .collect();
    let blobs = hash_all(host, dir, &to_hash, HASH_BYTES_IN_FLIGHT)?;

    // 4. Each tracked row's change, if any; a row found unchanged by its hash refreshed, a
    //    changed racy one smudged.
    let mut changes = BTreeMap::new();
    let mut next_blob = blobs.into_iter();
    for look in looks {
        let blob = if look.hash {
            next_blob.next().flatten()
        } else {
            None
        };
        let row = &mut index.rows[look.at];
        let Some(change) = settle(row, look, blob, &mut refreshed) else {
            continue;
        };
        smudge(row, stale_ns);
        changes.insert(change.path.clone(), change);
    }

    // 5. The rows not looked at keep their stat; a racy one must stay racy under `written_ns`.
    for row in index.rows.iter_mut().filter(|row| !wanted(&row.path)) {
        smudge(row, stale_ns);
    }

    // 6. The untracked additions the walk found; what lies off the prefixes, noted, with the
    //    tree paths off them a walk does not see.
    let tree = materialize::tree_outside(ctx.store, ctx.host.as_ref(), ws)?;
    let outside = joined(strays, tree);
    for (path, meta) in added {
        if !wanted(&path) {
            continue;
        }
        let kind = host_kind(meta, None, ws.file.volume);
        let new = HostFile {
            kind,
            meta,
            blob: None,
        };
        changes.insert(
            path.clone(),
            Change {
                path,
                kind: WsChangeKind::Added,
                old: None,
                new: Some(new),
            },
        );
    }

    Ok(Scanned {
        changes: changes.into_values().collect(),
        index,
        refreshed,
        outside,
        temp,
    })
}

/// What an index of workspace `ws` stands for.
pub(crate) fn binding_of(ws: &Workspace) -> String {
    let extent = if ws.file.all {
        Extent::Whole
    } else {
        Extent::Prefixes
    };
    index::binding(&ws.file.head, &ws.file.prefixes, extent)
}

/// What a tracked row's stat said.
#[derive(Debug, Clone, Copy)]
struct Look {
    /// The row's place in the index.
    at: usize,
    /// The file there, as the workspace records it; none when nothing (or a directory, or
    /// something that is no file) is there.
    file: Option<HostFile>,
    /// Whether its kind is the row's: a symlink both, or a file (any mode) both.
    same_kind: bool,
    /// Whether its bytes must be hashed to know whether they changed.
    hash: bool,
}

/// The stat of `row`, the `at`-th of the index of workspace `ws`, written at `stale_ns` (the
/// racy rule): whether it is there, of the row's kind, and whether to hash it (always, when
/// `want` is full).
fn look(
    host: &dyn HostFs,
    ws: &Workspace,
    row: &Row,
    at: usize,
    stale_ns: i64,
    want: &Want,
) -> Result<Look, OpError> {
    let meta = host
        .symlink_metadata(&ws.dir.join(&row.path))
        .map_err(|e| materialize::host_failed(&row.path, &e))?;
    Ok(judged(ws, row, at, meta, stale_ns, want))
}

/// What stat `meta` of `row`, the `at`-th, says, as [`look`] does.
fn judged(
    ws: &Workspace,
    row: &Row,
    at: usize,
    meta: Option<HostMeta>,
    stale_ns: i64,
    want: &Want,
) -> Look {
    // 1. Nothing, a directory or no file at all reads as gone.
    let Some(meta) = meta.filter(|meta| matches!(meta.kind, HostKind::File | HostKind::Symlink))
    else {
        return Look {
            at,
            file: None,
            same_kind: false,
            hash: false,
        };
    };

    // 2. Its kind as recorded; another kind needs no hash to be a change, but a commit needs one.
    let kind = host_kind(meta, Some(row.mode), ws.file.volume);
    let same_kind = (kind == FileKind::Symlink) == (row.mode == FileKind::Symlink);
    let file = Some(HostFile {
        kind,
        meta,
        blob: None,
    });

    // 3. Unchanged by its stat only when the index saw this very stat before it was written.
    let known = row.mtime_ns != UNCONFIRMED
        && meta.size == row.size
        && meta.mtime_ns == row.mtime_ns
        && meta.inode == row.inode
        && meta.mtime_ns < stale_ns;
    let hash = same_kind && (want.full || !known);
    Look {
        at,
        file,
        same_kind,
        hash,
    }
}

/// Forgets the stat of `row`, unconfirmed by this scan, when it is at or after `stale_ns`, the
/// time the index it came from was written: the file may have changed within that tick, and the
/// index written now, later, would trust it (racy-git's smudge). Rows hashed unchanged here are
/// confirmed, and rows before `stale_ns` stay trusted.
fn smudge(row: &mut Row, stale_ns: i64) {
    if row.mtime_ns >= stale_ns {
        row.mtime_ns = UNCONFIRMED;
    }
}

/// The change at `row` that `look` and its `blob` (when hashed) show, if any; the row's stat
/// refreshed when the hash finds its bytes unchanged.
fn settle(row: &mut Row, look: Look, blob: Option<Blob>, refreshed: &mut bool) -> Option<Change> {
    // 1. Gone, or another kind.
    let change = |row: &Row, kind, new| {
        Some(Change {
            path: row.path.clone(),
            kind,
            old: Some((row.mode, row.blob)),
            new,
        })
    };
    let Some(mut file) = look.file else {
        return change(row, WsChangeKind::Deleted, None);
    };
    if !look.same_kind {
        return change(row, WsChangeKind::TypeChanged, Some(file));
    }

    // 2. The bytes: changed, or the same as the row's (then its stat is the one to trust).
    if look.hash {
        file.blob = blob;
        if blob != Some(row.blob) {
            return change(row, WsChangeKind::Modified, Some(file));
        }
        let seen = (file.meta.size, file.meta.mtime_ns, file.meta.inode);
        if (row.size, row.mtime_ns, row.inode) != seen {
            (row.size, row.mtime_ns, row.inode) = seen;
            *refreshed = true;
        }
    } else {
        file.blob = Some(row.blob);
    }

    // 3. The same bytes: the mode alone may differ.
    if file.kind != row.mode {
        return change(row, WsChangeKind::ModeChanged, Some(file));
    }
    None
}

/// The kind the workspace records for a host file of `meta`, at a path whose row (if any) has
/// kind `row`, on a volume that holds `volume` (§3.3).
pub(crate) fn host_kind(meta: HostMeta, row: Option<FileKind>, volume: Volume) -> FileKind {
    // 1. A symlink is one; a file standing for a symlink where the volume makes none is one too.
    if meta.kind == HostKind::Symlink {
        return FileKind::Symlink;
    }
    if row == Some(FileKind::Symlink) && !volume.symlinks {
        return FileKind::Symlink;
    }

    // 2. A file: its bit where the volume keeps it, else the index's mode.
    if volume.exec_bit {
        return if meta.mode & EXEC_BITS == 0 {
            FileKind::File
        } else {
            FileKind::Exec
        };
    }
    match row {
        Some(FileKind::Exec) => FileKind::Exec,
        _ => FileKind::File,
    }
}

/// The rows of workspace `ws` rebuilt from its head's tree under its prefixes, none confirmed:
/// each is hashed against the head's blob.
fn rebuild(store: &dyn StoreOps, ws: &Workspace) -> Result<Index, OpError> {
    // 1. The head's files under the prefixes.
    let tree = Tree::new(store, &ws.file.head);
    let mut items = Vec::new();
    if ws.file.all {
        items.extend(materialize::items_under(store, &tree, None)?.unwrap_or_default());
    } else {
        for prefix in &ws.file.prefixes {
            items.extend(materialize::items_under(store, &tree, Some(prefix))?.unwrap_or_default());
        }
    }

    // 2. One row each, sorted.
    let mut rows = items
        .into_iter()
        .map(|item| unconfirmed(&item.path, item.kind, &item.blob))
        .collect::<Result<Vec<_>, _>>()?;
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    rows.dedup_by(|a, b| a.path == b.path);
    Ok(Index {
        written_ns: 0,
        rows,
    })
}

/// A row for `path` holding blob `blob` (hex) of `kind`, its stat unconfirmed.
fn unconfirmed(path: &str, kind: FileKind, blob: &str) -> Result<Row, OpError> {
    Ok(Row {
        path: path.to_owned(),
        size: 0,
        mtime_ns: UNCONFIRMED,
        inode: 0,
        mode: kind,
        blob: blob_of(blob)?,
    })
}

/// Blob id `hex` as the index holds it.
pub(crate) fn blob_of(hex: &str) -> Result<Blob, OpError> {
    ObjectId::from_hex(hex).map(|id| id.0).map_err(|e| {
        OpError::new(
            swarmops_api::ErrorCode::Internal,
            format!("the store gave {hex:?} as a blob id: {e}"),
        )
    })
}

/// What one walk of a scan found.
struct Walked {
    /// The stat of each wanted tracked row, in row order.
    looks: Vec<Look>,
    /// The files and symlinks no row names and no ignore file names, with their stat, by path.
    added: Vec<Found>,
    /// The topmost entries off the prefixes no ignore file names, sorted.
    strays: Vec<String>,
}

/// What an entry of the walk is to the scan.
enum Met {
    /// A wanted tracked row's, stat'd.
    Row(Look),
    /// An untracked file's, with its stat.
    Added(Found),
    /// Neither: a directory, an unwanted row, a file gone since the walk listed it.
    Nothing,
    /// Another kind than the walk listed (a file become a directory): this path, walked again.
    Swapped(String),
}

/// How one walk of a scan ended.
enum Walk {
    /// Every entry met as the walk listed it.
    Done(Walked),
    /// The first path met as another kind than listed.
    Swapped(String),
}

/// One scan's walk over workspace `ws` and the rows of `index`, written at `stale_ns`.
struct Pass<'a> {
    /// The host layer every stat goes through.
    host: &'a dyn HostFs,
    /// The workspace scanned.
    ws: &'a Workspace,
    /// Its rows.
    index: &'a Index,
    /// When the index the rows came from was written (the racy rule).
    stale_ns: i64,
    /// What the scan looks at.
    want: &'a Want,
}

impl Pass<'_> {
    /// Whether the scan looks at repository path `path`.
    fn wanted(&self, path: &str) -> bool {
        self.want.paths.is_empty() || materialize::covered(path, &self.want.paths)
    }

    /// The stat of the `at`-th row, which the walk did not meet. On a volume that folds case a
    /// stat answers for any spelling of the row's path, so a file there counts only when its
    /// directories list the row's own spelling (`listings`): a file renamed by case alone is
    /// gone under its old name, and the walk found it under its new one.
    fn look_at(&self, at: usize, listings: &Listings) -> Result<Look, OpError> {
        let row = &self.index.rows[at];
        let look = look(self.host, self.ws, row, at, self.stale_ns, self.want)?;
        if look.file.is_none()
            || !self.ws.file.volume.case_insensitive
            || self.spelled(&row.path, listings)?
        {
            return Ok(look);
        }
        Ok(Look {
            at,
            file: None,
            same_kind: false,
            hash: false,
        })
    }

    /// Whether the host spells repository path `path` so: each directory above it lists the
    /// path's next component by this very name, byte for byte. Each directory is read once
    /// (`listings`), whole, its ignored entries too: one listing for each distinct directory
    /// above the rows asked about, the workspace's root among them. Two threads that ask for
    /// one directory at once may each read it, to the same names.
    fn spelled(&self, path: &str, listings: &Listings) -> Result<bool, OpError> {
        let mut end = 0;
        for component in path.split('/') {
            // 1. The directory this component is in, and its names: kept, or read now.
            let dir = path[..end].trim_end_matches('/');
            let kept = (listings.lock().expect("no scan thread panicked"))
                .get(dir)
                .cloned();
            let names = if let Some(names) = kept {
                names
            } else {
                let names = self.names_in(dir)?;
                (listings.lock().expect("no scan thread panicked"))
                    .insert(dir.to_owned(), names.clone());
                names
            };

            // 2. Another spelling, or nothing there since the stat: not this path.
            if !names.is_some_and(|names| names.contains(component)) {
                return Ok(false);
            }
            end += component.len() + 1;
        }
        Ok(true)
    }

    /// The names the host lists in the directory at repository path `dir`; none when no
    /// directory is there.
    fn names_in(&self, dir: &str) -> Result<Names, OpError> {
        match self.host.read_dir(&self.ws.dir.join(dir)) {
            Ok(names) => Ok(Some(Arc::new(names.into_iter().collect()))),
            Err(e)
                if [io::ErrorKind::NotFound, io::ErrorKind::NotADirectory].contains(&e.kind()) =>
            {
                Ok(None)
            }
            Err(e) => Err(materialize::host_failed(dir, &e)),
        }
    }

    /// [`Pass::walk_once`], walked again while a path changes kind under it, up to
    /// [`KIND_RETRIES`] times; then `E_IO_TRANSIENT` naming that path.
    fn walk(&self, threads: usize) -> Result<Walked, OpError> {
        let mut swapped = String::new();
        for _ in 0..=KIND_RETRIES {
            match self.walk_once(threads)? {
                Walk::Done(walked) => return Ok(walked),
                Walk::Swapped(path) => swapped = path,
            }
        }
        Err(kind_changed(&swapped))
    }

    /// The walk below the workspace's root, under its prefixes, on `threads` threads: each
    /// wanted row stat'd where the walk meets its entry, else apart; each file no row names and
    /// no ignore file names, with its stat; the topmost entries off the prefixes. Paths that are
    /// not UTF-8 are passed over (a repository path is UTF-8). A directory it cannot read is
    /// `E_IO` naming it; a path met as another kind than listed ends it as [`Walk::Swapped`].
    fn walk_once(&self, threads: usize) -> Result<Walk, OpError> {
        // 1. The walk, in parallel, noting what lies off the prefixes.
        let ws = self.ws;
        let prefixes = if ws.file.all {
            Vec::new()
        } else {
            ws.file.prefixes.clone()
        };
        let strays = Strays::default();
        let met = Mutex::new(Vec::new());
        let found = Mutex::new(Vec::new());
        let failed = Mutex::new(None);
        let refused = Mutex::new(None);
        let swapped = Mutex::new(None);
        let mut walk = configured(&ws.dir, &prefixes, Some(Arc::clone(&strays)));
        walk.threads(threads);
        walk.build_parallel().run(|| {
            Box::new(|entry| {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        failed.lock().expect("no walker panicked").get_or_insert(e);
                        return WalkState::Quit;
                    }
                };
                match self.meet(&entry) {
                    Ok(Met::Row(look)) => met.lock().expect("no walker panicked").push(look),
                    Ok(Met::Added(file)) => found.lock().expect("no walker panicked").push(file),
                    Ok(Met::Nothing) => {}
                    Ok(Met::Swapped(path)) => {
                        swapped
                            .lock()
                            .expect("no walker panicked")
                            .get_or_insert(path);
                        return WalkState::Quit;
                    }
                    Err(e) => {
                        refused.lock().expect("no walker panicked").get_or_insert(e);
                        return WalkState::Quit;
                    }
                }
                WalkState::Continue
            })
        });
        if let Some(e) = refused.into_inner().expect("no walker panicked") {
            return Err(e);
        }
        if let Some(path) = swapped.into_inner().expect("no walker panicked") {
            return Ok(Walk::Swapped(path));
        }

        // 2. A directory it could not read, named, before its rows are stat'd apart.
        if let Some(e) = failed.into_inner().expect("no walker panicked") {
            return Err(unwalked(&ws.dir, &e));
        }

        // 3. The wanted rows it did not meet: under an ignored directory, named by an ignore
        //    rule, gone or no longer a file. Stat'd apart, on as many threads.
        let mut looks = met.into_inner().expect("no walker panicked");
        let rows = &self.index.rows;
        let mut seen = vec![false; rows.len()];
        for look in &looks {
            seen[look.at] = true;
        }
        let apart: Vec<usize> = (0..rows.len())
            .filter(|&at| !seen[at] && self.wanted(&rows[at].path))
            .collect();
        looks.extend(self.look_apart(&apart, threads)?);
        looks.sort_by_key(|look| look.at);

        // 4. In path order.
        let mut added: Vec<Found> = found.into_inner().expect("no walker panicked");
        added.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Walk::Done(Walked {
            looks,
            added,
            strays: sorted(&strays),
        }))
    }

    /// What the walk makes of `entry`: a wanted row's stat, an untracked file's, nothing, or a
    /// path swapped for another kind since the walk listed it.
    fn meet(&self, entry: &ignore::DirEntry) -> Result<Met, OpError> {
        // 1. Files and symlinks below the root alone.
        let listed = match entry.file_type() {
            Some(kind) if kind.is_symlink() => HostKind::Symlink,
            Some(kind) if kind.is_file() => HostKind::File,
            _ => return Ok(Met::Nothing),
        };
        let Some(rel) = relative(&self.ws.dir, entry.path()) else {
            return Ok(Met::Nothing);
        };

        // 2. A tracked row the scan does not want is not looked at.
        let row = self.index.find(&rel);
        if row.is_some() && !self.wanted(&rel) {
            return Ok(Met::Nothing);
        }

        // 3. The look, through the host layer: another kind than listed is walked again.
        let meta = (self.host)
            .symlink_metadata(&self.ws.dir.join(&rel))
            .map_err(|e| materialize::host_failed(&rel, &e))?;
        if meta.is_some_and(|meta| meta.kind != listed) {
            return Ok(Met::Swapped(rel));
        }

        // 4. A tracked row's change, or an untracked file; one gone since is not there.
        if let Some(at) = row {
            let row = &self.index.rows[at];
            let look = judged(self.ws, row, at, meta, self.stale_ns, self.want);
            return Ok(Met::Row(look));
        }
        Ok(meta.map_or(Met::Nothing, |meta| Met::Added((rel, meta))))
    }

    /// The stats of rows `apart`, on a pool of `threads` threads; none for no rows.
    fn look_apart(&self, apart: &[usize], threads: usize) -> Result<Vec<Look>, OpError> {
        // 1. Usually none: every row the walk met.
        if apart.is_empty() {
            return Ok(Vec::new());
        }

        // 2. The bounded pool, then the stats on it.
        let pool = (rayon::ThreadPoolBuilder::new())
            .num_threads(threads)
            .build()
            .map_err(|e| {
                OpError::new(
                    swarmops_api::ErrorCode::Internal,
                    format!("the scan's {threads} threads did not start: {e}"),
                )
            })?;
        let listings = Listings::default();
        pool.install(|| {
            (apart.par_iter())
                .map(|&at| self.look_at(at, &listings))
                .collect::<Result<_, _>>()
        })
    }
}

/// `E_IO` for the first error a walk met, if any (`failed`, as its threads left it).
fn walk_failed(failed: Mutex<Option<String>>) -> Result<(), OpError> {
    let Some(e) = failed.into_inner().expect("no walker panicked") else {
        return Ok(());
    };
    Err(io_error::io_failed(
        swarmops_store::FsMethod::Read,
        ".",
        &io::Error::other(e),
    ))
}

/// `E_IO` for error `e` of a walk below `root`: `details.file` names the directory (or file) it
/// could not read, `.` for the root or an error naming no path.
fn unwalked(root: &Path, e: &ignore::Error) -> OpError {
    let file = failed_path(e)
        .and_then(|path| relative(root, path))
        .unwrap_or_else(|| ".".to_owned());
    let method = swarmops_store::FsMethod::Read;
    if let Some(io) = e.io_error() {
        return io_error::io_failed(method, &file, io);
    }

    // Not an I/O error: its display would hold the host's path.
    io_error::io_failed(
        method,
        &file,
        &io::Error::other("the walk could not read it"),
    )
}

/// The path walk error `e` names, below its wrappings.
fn failed_path(e: &ignore::Error) -> Option<&std::path::Path> {
    match e {
        ignore::Error::WithPath { path, .. } => Some(path),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            failed_path(err)
        }
        ignore::Error::Partial(errs) => errs.iter().find_map(failed_path),
        _ => None,
    }
}

/// `E_IO_TRANSIENT` for `path`, another kind at every look than the walk listed.
fn kind_changed(path: &str) -> OpError {
    OpError::new(
        swarmops_api::ErrorCode::IoTransient,
        format!("{path} changed kind while the scan walked it: run the command again"),
    )
    .with_details(serde_json::Map::from_iter([(
        "path".to_owned(),
        serde_json::Value::from(path),
    )]))
}

/// The entries a walk noted in `strays`, in path order.
fn sorted(strays: &Strays) -> Vec<String> {
    let mut paths = strays.lock().expect("no walker panicked").clone();
    paths.sort();
    paths
}

/// `walked` and `tree` as one list, sorted, without repeats.
fn joined(mut walked: Vec<String>, tree: Vec<String>) -> Vec<String> {
    walked.extend(tree);
    walked.sort();
    walked.dedup();
    walked
}

/// `path` below `root` as a repository path (`/`-separated); none for `root` itself or a path
/// that is not UTF-8 or not below it.
fn relative(root: &Path, path: &std::path::Path) -> Option<String> {
    let rest = path.strip_prefix(root).ok()?;
    let parts = (rest.components())
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<&str>>>()?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Whether `dir` is a directory above one of `prefixes`, which a walk must enter to reach it.
fn leads_to(dir: &str, prefixes: &[String]) -> bool {
    (prefixes.iter()).any(|prefix| {
        prefix
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// The mtime of `temp`, just made: the filesystem's clock now, in Unix nanoseconds.
fn stamp(temp: &tempfile::NamedTempFile) -> Option<i64> {
    let modified = temp.as_file().metadata().ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_nanos()).ok()
}

/// The blob ids of `files`, each a repository path below `dir` with what the host holds there,
/// hashed in parallel with at most `budget` bytes read and not yet hashed at once (a file larger
/// than the budget alone runs alone); none for a file gone since its stat.
pub(crate) fn hash_all(
    host: &dyn HostFs,
    dir: &Path,
    files: &[(String, HostFile)],
    budget: u64,
) -> Result<Vec<Option<Blob>>, OpError> {
    let held = Budget::new(budget);
    (files.par_iter())
        .map(|(path, file)| {
            let size = file.meta.size;
            held.acquire(size);
            let blob = hash_one(host, &dir.join(path), file.meta.kind);
            held.release(size);
            match blob {
                Ok(blob) => Ok(Some(blob)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(materialize::host_failed(path, &e)),
            }
        })
        .collect()
}

/// The blob id of what the host holds at `abs`: a file's bytes, or a symlink's target.
fn hash_one(host: &dyn HostFs, abs: &Path, kind: HostKind) -> io::Result<Blob> {
    let bytes = content(host, abs, kind)?;
    Ok(blob_id(&bytes))
}

/// The id of the blob holding `bytes`.
pub(crate) fn blob_id(bytes: &[u8]) -> Blob {
    swarmops_core::hash_object(ObjectKind::Blob, bytes).0
}

/// What the host holds at `abs`, as a blob holds it: a file's bytes, or a symlink's target.
pub(crate) fn content(host: &dyn HostFs, abs: &Path, kind: HostKind) -> io::Result<Vec<u8>> {
    if kind == HostKind::Symlink {
        return host.read_link(abs).map(String::into_bytes);
    }
    host.read_file(abs)
}

/// The bytes the hasher holds, bounded.
struct Budget {
    /// The most bytes held at once.
    limit: u64,
    /// The bytes held now.
    used: Mutex<u64>,
    /// Signalled whenever bytes are let go.
    freed: Condvar,
}

impl Budget {
    /// A budget of `limit` bytes.
    fn new(limit: u64) -> Budget {
        Budget {
            limit,
            used: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    /// Takes `size` bytes, waiting until they fit; with nothing held, any size fits.
    fn acquire(&self, size: u64) {
        let mut used = self.used.lock().expect("no hasher panicked");
        while *used > 0 && used.saturating_add(size) > self.limit {
            used = self.freed.wait(used).expect("no hasher panicked");
        }
        *used += size;
    }

    /// Lets `size` bytes go.
    fn release(&self, size: u64) {
        let mut used = self.used.lock().expect("no hasher panicked");
        *used -= size;
        self.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::hostfs::{HostResult, RealHost};

    use swarmops_store::utf8_path;

    /// A host that reads slowly and records the most bytes being read at once.
    #[derive(Default)]
    struct SlowReads {
        /// The bytes being read now.
        now: AtomicU64,
        /// The most at once.
        peak: AtomicU64,
    }

    impl HostFs for SlowReads {
        fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
            RealHost.write_file(root, rel, bytes)
        }
        fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()> {
            RealHost.symlink(root, rel, target)
        }
        fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>> {
            RealHost.symlink_metadata(path)
        }
        fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
            let size = std::fs::metadata(path)?.len();
            let now = self.now.fetch_add(size, Ordering::SeqCst) + size;
            self.peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            let bytes = RealHost.read_file(path);
            self.now.fetch_sub(size, Ordering::SeqCst);
            bytes
        }
        fn read_dir(&self, path: &Path) -> io::Result<Vec<String>> {
            RealHost.read_dir(path)
        }
        fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()> {
            RealHost.remove_file(root, rel)
        }
        fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool> {
            RealHost.remove_dir_if_empty(root, rel)
        }
        fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()> {
            RealHost.create_dir_all(root, rel)
        }
        fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()> {
            RealHost.rename(root, from, to)
        }
        fn read_link(&self, path: &Path) -> io::Result<String> {
            RealHost.read_link(path)
        }
        fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()> {
            RealHost.set_mode(root, rel, mode)
        }
    }

    /// The real host as a volume that folds case shows it: a stat of a path nothing is spelled
    /// as finds the file another ASCII case of it names. A directory lists its names as they
    /// are.
    struct FoldingStat;

    impl FoldingStat {
        /// The path on the real host that `path` names under any ASCII case, if there is one.
        fn spelling(path: &Path) -> io::Result<Option<PathBuf>> {
            // 1. Spelled so, or the root, which is spelled in one way only.
            if RealHost.symlink_metadata(path)?.is_some() {
                return Ok(Some(path.to_owned()));
            }
            let (Some(parent), Some(name)) = (path.parent(), utf8_path::file_name(path)) else {
                return Ok(None);
            };

            // 2. Else its directory, found the same way, lists another case of its name.
            let Some(parent) = FoldingStat::spelling(parent)? else {
                return Ok(None);
            };
            let names = match RealHost.read_dir(&parent) {
                Ok(names) => names,
                Err(e) if e.kind() == io::ErrorKind::NotADirectory => return Ok(None),
                Err(e) => return Err(e),
            };
            let other = names.iter().find(|other| other.eq_ignore_ascii_case(name));
            Ok(other.map(|other| parent.join(other)))
        }
    }

    impl HostFs for FoldingStat {
        fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
            RealHost.write_file(root, rel, bytes)
        }
        fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()> {
            RealHost.symlink(root, rel, target)
        }
        fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>> {
            match FoldingStat::spelling(path)? {
                Some(spelled) => RealHost.symlink_metadata(&spelled),
                None => Ok(None),
            }
        }
        fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
            RealHost.read_file(path)
        }
        fn read_dir(&self, path: &Path) -> io::Result<Vec<String>> {
            RealHost.read_dir(path)
        }
        fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()> {
            RealHost.remove_file(root, rel)
        }
        fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool> {
            RealHost.remove_dir_if_empty(root, rel)
        }
        fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()> {
            RealHost.create_dir_all(root, rel)
        }
        fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()> {
            RealHost.rename(root, from, to)
        }
        fn read_link(&self, path: &Path) -> io::Result<String> {
            RealHost.read_link(path)
        }
        fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()> {
            RealHost.set_mode(root, rel, mode)
        }
    }

    /// On a volume that folds case, a row whose stat finds a file under another spelling is
    /// gone: a file renamed by case alone, one whose directory was, and an ignored one, which
    /// the walk meets under neither name. A row under its own spelling is still there. The
    /// folding is the stand-in's, so this is the same test on a host that keeps case apart.
    #[test]
    fn a_row_the_host_spells_otherwise_is_gone() {
        use swarmops_api::{
            ChangeInput, ChangeOp, CommitReq, ContentInput, Identity, StatusAfter, WsCreateReq,
        };
        use swarmops_ops::LocalOps;

        use crate::workspace::Locate;
        use crate::{RealFs, create};

        // A function, not a closure: the Rattle build infers no lifetime for a closure that
        // returns a borrow of what it captures.
        fn ctx_on<'a>(
            ops: &'a LocalOps,
            root: &std::path::Path,
            who: &Identity,
            host: Arc<dyn HostFs>,
        ) -> Ctx<'a> {
            let fs = Arc::new(RealFs::new());
            Ctx::new(ops, root.to_path_buf(), Some(who.clone()), fs, host)
        }

        // 1. A workspace of five files, two of them ignored, made on the host as it is.
        let tmp = tempfile::tempdir().unwrap();
        let root = utf8_path::from_path(tmp.path()).unwrap().join("store");
        let (ops, _) = LocalOps::init(&root, "acme").unwrap();
        let who = Identity::parse("agent/tester").unwrap();
        let files = [
            (".gitignore", "*.gen\n"),
            ("docs/readme", "r\n"),
            ("out/Old.gen", "old\n"),
            ("src/Lib/a.rs", "x\n"),
            ("src/a.gen", "generated\n"),
        ];
        let puts = (files.iter())
            .map(|(path, text)| {
                let mut put = ChangeInput::new((*path).to_owned(), ChangeOp::Put);
                put.content = Some(ContentInput::Inline((*text).to_owned()));
                put
            })
            .collect();
        let base = ops.commit(&who, CommitReq::new(puts, "seed")).unwrap();
        let real = ctx_on(&ops, &root, &who, Arc::new(RealHost));
        let dir = root.parent().unwrap().join("w");
        let mut req = WsCreateReq::new("w".to_owned());
        req.path = Some(dir.display().to_string());
        req.base = base.changeset.as_str().into();
        req.status_after = StatusAfter::None;
        create(&real, req).unwrap();

        // 2. Scanned through a stat that folds case, as on a volume recorded as folding it.
        let folding = ctx_on(&ops, &root, &who, Arc::new(FoldingStat));
        let mut ws = Workspace::open(&real, Locate::Name("w".to_owned())).unwrap();
        ws.file.volume.case_insensitive = true;
        let found = |want: &Want, threads: usize| -> Vec<(String, WsChangeKind)> {
            let scanned = scan_on(&folding, &ws, want, threads).unwrap();
            (scanned.changes.iter())
                .map(|change| (change.path.clone(), change.kind))
                .collect()
        };
        let full = Want {
            paths: Vec::new(),
            full: true,
        };
        assert_eq!(found(&Want::default(), SCAN_THREADS), []);

        // 3. Renamed by case alone: a file, an ignored file, and a directory with its file.
        //    The stat of each old name finds the file; no directory lists the old name.
        std::fs::rename(dir.join("docs/readme"), dir.join("docs/README")).unwrap();
        std::fs::rename(dir.join("out/Old.gen"), dir.join("out/old.gen")).unwrap();
        std::fs::rename(dir.join("src/Lib"), dir.join("src/lib")).unwrap();
        for old in ["docs/readme", "out/Old.gen", "src/Lib/a.rs"] {
            assert!(
                FoldingStat
                    .symlink_metadata(&dir.join(old))
                    .unwrap()
                    .is_some(),
                "{old}"
            );
        }

        // 4. Each old name is deleted and each new one the walk meets is added; the ignored
        //    file under its own spelling is neither. On one thread and on the scan's, by the
        //    index and by hashing.
        let expected = [
            ("docs/README".to_owned(), WsChangeKind::Added),
            ("docs/readme".to_owned(), WsChangeKind::Deleted),
            ("out/Old.gen".to_owned(), WsChangeKind::Deleted),
            ("src/Lib/a.rs".to_owned(), WsChangeKind::Deleted),
            ("src/lib/a.rs".to_owned(), WsChangeKind::Added),
        ];
        for want in [Want::default(), full] {
            for threads in [1, SCAN_THREADS] {
                assert_eq!(found(&want, threads), expected, "{want:?} on {threads}");
            }
        }
    }

    /// The files of the threads test's tree, in directories of 100.
    const FILES: usize = 5_000;

    /// The scan on [`SCAN_THREADS`] threads finds what a single-thread run finds on a tree of
    /// 5,000 files with every kind of change (the M19 design §8.1): the same changes, the same
    /// outside entries, the same rows; for every file, for some paths, and hashing every file.
    #[test]
    fn the_scan_on_its_threads_equals_one_thread() {
        use swarmops_api::{
            ChangeInput, ChangeOp, CommitReq, ContentInput, Identity, StatusAfter, WsCreateReq,
        };
        use swarmops_ops::LocalOps;

        use crate::workspace::Locate;
        use crate::{RealFs, create};

        // 1. A store of 5,000 files, an ignore file among them, and a workspace of all of it.
        let tmp = tempfile::tempdir().unwrap();
        let root = utf8_path::from_path(tmp.path()).unwrap().join("store");
        let (ops, _) = LocalOps::init(&root, "acme").unwrap();
        let who = Identity::parse("agent/tester").unwrap();
        let mut puts: Vec<ChangeInput> = (0..FILES)
            .map(|n| {
                let mut put = ChangeInput::new(format!("d{:02}/f{n}", n / 100), ChangeOp::Put);
                put.content = Some(ContentInput::Inline(format!("{n}\n")));
                put
            })
            .collect();
        let mut ignore = ChangeInput::new(".gitignore".to_owned(), ChangeOp::Put);
        ignore.content = Some(ContentInput::Inline("d07/\n*.log\n".to_owned()));
        puts.push(ignore);
        let base = ops.commit(&who, CommitReq::new(puts, "seed")).unwrap();
        let ctx = Ctx::new(
            &ops,
            root.clone(),
            Some(who),
            Arc::new(RealFs::new()),
            Arc::new(RealHost),
        );
        let dir = root.parent().unwrap().join("w");
        let mut req = WsCreateReq::new("w".to_owned());
        req.path = Some(dir.display().to_string());
        req.base = base.changeset.as_str().into();
        req.status_after = StatusAfter::None;
        create(&ctx, req).unwrap();

        // 2. Edits: rewritten, removed, a directory where a file was, untracked and ignored
        //    additions, and an edit of a tracked file under the ignored directory.
        std::fs::write(dir.join("d01/f100"), "edited\n").unwrap();
        std::fs::remove_file(dir.join("d02/f200")).unwrap();
        std::fs::remove_file(dir.join("d03/f300")).unwrap();
        std::fs::create_dir(dir.join("d03/f300")).unwrap();
        std::fs::write(dir.join("d04/new"), "new\n").unwrap();
        std::fs::write(dir.join("d05/x.log"), "log\n").unwrap();
        std::fs::write(dir.join("d07/f700"), "under the ignored\n").unwrap();
        std::fs::create_dir_all(dir.join("added/deep")).unwrap();
        std::fs::write(dir.join("added/deep/file"), "added\n").unwrap();

        // 3. Each want, on one thread and on the scan's threads: the same answer.
        let ws = Workspace::open(&ctx, Locate::Name("w".to_owned())).unwrap();
        let wants = [
            Want::default(),
            Want {
                paths: vec!["d01".to_owned(), "d07".to_owned(), "added".to_owned()],
                full: false,
            },
            Want {
                paths: Vec::new(),
                full: true,
            },
        ];
        for want in wants {
            let one = scan_on(&ctx, &ws, &want, 1).unwrap();
            let many = scan_on(&ctx, &ws, &want, SCAN_THREADS).unwrap();
            assert_eq!(one.changes, many.changes, "{want:?}");
            assert_eq!(one.outside, many.outside, "{want:?}");
            assert_eq!(one.index.rows, many.index.rows, "{want:?}");
            assert_eq!(one.refreshed, many.refreshed, "{want:?}");
        }

        // 4. And the answer is the edits.
        let found = scan_on(&ctx, &ws, &Want::default(), SCAN_THREADS).unwrap();
        let paths: Vec<(&str, WsChangeKind)> = (found.changes.iter())
            .map(|change| (change.path.as_str(), change.kind))
            .collect();
        assert_eq!(
            paths,
            [
                ("added/deep/file", WsChangeKind::Added),
                ("d01/f100", WsChangeKind::Modified),
                ("d02/f200", WsChangeKind::Deleted),
                ("d03/f300", WsChangeKind::Deleted),
                ("d04/new", WsChangeKind::Added),
                ("d07/f700", WsChangeKind::Modified),
            ]
        );
    }

    /// The hasher reads no more than its budget at once, however many files there are and
    /// however many threads could read them; a file larger than the budget is read alone. Each
    /// file still gets its blob's id.
    #[test]
    fn hashing_holds_at_most_hash_bytes_in_flight() {
        // 1. Eight files of 40 bytes and one of 150, summing well past a budget of 100.
        let tmp = tempfile::tempdir().unwrap();
        let dir = utf8_path::from_path(tmp.path()).unwrap();
        let mut files = Vec::new();
        for n in 0..9u8 {
            let size = if n == 8 { 150 } else { 40 };
            let path = format!("f{n}");
            std::fs::write(dir.join(&path), vec![n; size]).unwrap();
            let meta = RealHost
                .symlink_metadata(&dir.join(&path))
                .unwrap()
                .unwrap();
            let file = HostFile {
                kind: FileKind::File,
                meta,
                blob: None,
            };
            files.push((path, file));
        }

        // 2. Hashed under the budget: at most 100 bytes read at once, but the big file's 150.
        let host = SlowReads::default();
        let blobs = hash_all(&host, dir, &files, 100).unwrap();
        let peak = host.peak.load(Ordering::SeqCst);
        assert!(peak == 150 || peak <= 100, "{peak} bytes read at once");
        let small = SlowReads::default();
        hash_all(&small, dir, &files[..8], 100).unwrap();
        assert!(small.peak.load(Ordering::SeqCst) <= 100);

        // 3. Each blob is its file's.
        for ((path, _), blob) in files.iter().zip(blobs) {
            let bytes = std::fs::read(dir.join(path)).unwrap();
            assert_eq!(
                blob,
                Some(swarmops_core::hash_object(ObjectKind::Blob, &bytes).0)
            );
        }
    }
}
