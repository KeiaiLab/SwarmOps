//! The store's git mirror (M13): a bare repository SwarmOps owns at `<store>/git/mirror.git`,
//! which git fetches into and pushes from, and which the import reads and the export writes
//! (storage spec §2, §7).
//!
//! ```text
//! <store>/git/
//!   MIRROR                              "swarmops-git-mirror 1\n": the layout's version
//!   lock                                one fetch, push, sync or clone at a time
//!   mirror.git/                         bare, SHA-1, never written by people
//!     refs/incoming/<remote>/heads/<b>  what git fetch wrote of each remote branch, unchecked
//!     refs/incoming/<remote>/tags/<t>   and of each tag
//!     refs/remotes/<remote>/<branch>    what the last fetch saw of each remote branch, checked
//!     refs/remote-tags/<remote>/<tag>   the remote's tags, never imported
//!     refs/heads/push/<remote>/<branch> the branch a push's export writes
//!     refs/published/<remote>/<branch>  the commit main was last matched to: the sync's floor
//!     hooks-none/                       empty: git runs no hook here
//! ```
//!
//! A fetch writes the incoming refs only; the tracking refs and tags move to them
//! ([`Mirror::promote`]) after the transport's closure check found every object they reach and,
//! when the followed branch has an incoming ref, the import took its commits from it; a fetch
//! that brought no such ref imports nothing and promotes all the same.
//!
//! The mirror is a cache: it holds nothing the store and the remote cannot give again, except
//! `refs/published/<remote>/<branch>`, a hint that lowers the sync's floor to its base when lost
//! (the M16 design §3); one that is missing, of an unknown version or that gix cannot open is
//! set aside and made again by the next fetch. Its lock is taken once per command and passed
//! down by reference ([`MirrorLock`]): it is not re-entrant, and a held lock is refused at once,
//! never waited for.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use camino::{Utf8Path, Utf8PathBuf};
use swarmops_store::Layout;

use crate::gix_sink::{self, GixSink};
use crate::oid::GitOid;
use crate::sink::{BranchUpdate, SinkError};
use crate::source::SourceError;

/// The mirror's directory in a store: `<store>/git`.
const GIT: &str = "git";

/// The marker file, in `git/`, and what it holds for this layout.
const MARKER_FILE: &str = "MIRROR";
const MARKER: &[u8] = b"swarmops-git-mirror 1\n";

/// The lock file, in `git/`.
const LOCK_FILE: &str = "lock";

/// The bare repository, in `git/`, and the prefix of the name a broken one is set aside as.
const MIRROR_GIT: &str = "mirror.git";
const BROKEN: &str = "mirror.git.broken-";

/// Where a remote's refs are in `mirror.git`: its branches as the last fetch saw them, its tags,
/// and the staging branches a push's export writes (under `refs/heads/`, a branch to the export).
const TRACKING: &str = "refs/remotes";
const REMOTE_TAGS: &str = "refs/remote-tags";
const STAGING: &str = "push";

/// Where the commit `main` was last matched to on each remote branch is: written by a sync and
/// by a push of `main`, never by a fetch.
const PUBLISHED: &str = "refs/published";

/// Where a fetch writes a remote's refs before they are checked: `refs/incoming/<remote>/`,
/// its branches under `heads/`, its tags under `tags/`.
const INCOMING: &str = "refs/incoming";
const INCOMING_HEADS: &str = "heads/";
const INCOMING_TAGS: &str = "tags/";

/// How old a git lock file in the mirror must be, by its mtime, before a run takes it for a dead
/// process's and removes it: younger, it may belong to a git child still writing.
pub const STALE_LOCK_AGE: Duration = Duration::from_mins(10);

/// A store's mirror: `<store>/git/`.
#[derive(Debug)]
#[non_exhaustive]
pub struct Mirror {
    /// `<store>/git/mirror.git`, absolute: git runs in it, so a relative path would name it
    /// again from inside itself.
    git_dir: PathBuf,
}

/// The mirror's lock, `git/lock`, held until dropped: the proof a step runs under it.
#[derive(Debug)]
#[non_exhaustive]
pub struct MirrorLock {
    /// The open lock file, which holds the lock.
    _file: File,
}

/// What [`Mirror::promote`] did: how many tracking refs and tags it moved (or made), and how
/// many it deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Promoted {
    /// Refs moved to, or made at, their incoming value.
    pub moved: u64,
    /// Refs deleted: the remote no longer has them.
    pub deleted: u64,
}

/// What [`Mirror::ensure`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Rebuilt {
    /// The mirror was there and sound.
    Kept,
    /// There was none: it was made.
    Created,
    /// The one there was unsound: it was renamed aside, and an empty one made.
    SetAside {
        /// The name it was renamed to: `mirror.git.broken-<unix ms>`.
        name: String,
    },
}

/// Why the mirror failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum MirrorError {
    /// Another command holds the mirror's lock (`E_BUSY`, `lock: "git_mirror"`).
    Busy,
    /// A git lock file younger than [`STALE_LOCK_AGE`] is in the mirror (`E_BUSY`, `lock:
    /// "git_mirror_file"`).
    GitLockBusy {
        /// The lock file, relative to `mirror.git`.
        file: String,
    },
    /// The filesystem refused an operation on the mirror.
    Io(io::Error),
    /// Writing the mirror failed.
    Sink(SinkError),
    /// Reading the mirror failed.
    Source(SourceError),
}

impl fmt::Display for MirrorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("another command holds the mirror's lock"),
            Self::GitLockBusy { file } => {
                write!(f, "{file} is held: a git process may still be writing it")
            }
            Self::Io(field0) => write!(f, "the mirror: {field0}"),
            Self::Sink(field0) => fmt::Display::fmt(field0, f),
            Self::Source(field0) => fmt::Display::fmt(field0, f),
        }
    }
}

impl std::error::Error for MirrorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(source) => Some(source),
            Self::Sink(source) => std::error::Error::source(source),
            Self::Source(source) => std::error::Error::source(source),
            _ => None,
        }
    }
}

impl From<io::Error> for MirrorError {
    fn from(source: io::Error) -> Self {
        Self::Io(source)
    }
}

impl From<SinkError> for MirrorError {
    fn from(source: SinkError) -> Self {
        Self::Sink(source)
    }
}

impl From<SourceError> for MirrorError {
    fn from(source: SourceError) -> Self {
        Self::Source(source)
    }
}

impl Mirror {
    /// The mirror of the store at `store_root`: makes `git/` and `git/lock`, and writes `MIRROR`
    /// when it is absent; never `mirror.git`, which [`Mirror::ensure`] makes under the lock. A
    /// `MIRROR` that is there, known or not, is left for `ensure`. A relative `store_root` is
    /// read from the working directory.
    pub fn open(store_root: &Utf8Path) -> Result<Mirror, MirrorError> {
        let root = store_root.as_std_path();
        let git = root.join(GIT);

        // 1. `git/`, durable in the store's root.
        if make_dir(&git)? {
            sync_dir(root)?;
        }

        // 2. The lock file and the marker, each durable in `git/` when made.
        let mut made = false;
        let lock = git.join(LOCK_FILE);
        if !exists(&lock)? {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock)?;
            made = true;
        }
        if !exists(&git.join(MARKER_FILE))? {
            write_marker(&git)?;
            made = true;
        }
        if made {
            sync_dir(&git)?;
        }
        Ok(Mirror {
            git_dir: std::path::absolute(git.join(MIRROR_GIT))?,
        })
    }

    /// Takes the mirror's lock, or fails at once with [`MirrorError::Busy`].
    pub fn lock(&self) -> Result<MirrorLock, MirrorError> {
        let path = self.git().join(LOCK_FILE);
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(MirrorLock { _file: file }),
            Err(TryLockError::WouldBlock) => Err(MirrorError::Busy),
            Err(TryLockError::Error(error)) => Err(MirrorError::Io(error)),
        }
    }

    /// Makes `mirror.git`, or rebuilds it, under the lock: one that is there, under the known
    /// marker, and that gix opens is kept; one under a missing or unknown marker, or that gix
    /// cannot open, is renamed aside as `mirror.git.broken-<unix ms>` (never deleted), and an
    /// empty one is made, then the marker written.
    pub fn ensure(&self, _lock: &MirrorLock) -> Result<Rebuilt, MirrorError> {
        let git = self.git();
        let marked = holds_marker(&git.join(MARKER_FILE), MARKER)?;
        let there = exists(&self.git_dir)?;

        // 1. Kept: marked, there, and gix opens it.
        if marked && there && GixSink::open(&self.git_dir).is_ok() {
            return Ok(Rebuilt::Kept);
        }

        // 2. Set aside, or absent.
        let rebuilt = if there {
            self.set_aside()?
        } else {
            Rebuilt::Created
        };

        // 3. Made again, then marked: a crash before the marker leaves one the next run sets
        // aside again.
        GixSink::create_bare(&self.git_dir)?;
        if !marked {
            write_marker(git)?;
            sync_dir(git)?;
        }
        Ok(rebuilt)
    }

    /// Removes the git lock files older than [`STALE_LOCK_AGE`], and gives their names as
    /// warnings; a younger one is [`MirrorError::GitLockBusy`], and then none is removed.
    pub fn sweep_git_locks(&self, _lock: &MirrorLock) -> Result<Vec<String>, MirrorError> {
        if !exists(&self.git_dir)? {
            return Ok(Vec::new());
        }
        match gix_sink::remove_stale_locks(&self.git_dir, STALE_LOCK_AGE) {
            Ok(removed) => Ok(removed),
            Err(SinkError::RefLocked { lock }) => Err(MirrorError::GitLockBusy { file: lock }),
            Err(error) => Err(error.into()),
        }
    }

    /// `mirror.git`, the directory every git command runs in, as an absolute path.
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// What the last fetch saw of `remote`'s `branch`: `refs/remotes/<remote>/<branch>`.
    pub fn tracking(&self, remote: &str, branch: &str) -> Result<Option<GitOid>, MirrorError> {
        let sink = GixSink::open(&self.git_dir)?;
        Ok(sink.reference(&tracking_ref(remote, branch))?)
    }

    /// What the last fetch saw of each of `remote`'s branches: `refs/remotes/<remote>/*`, by
    /// the branch's short name.
    pub fn branches(&self, remote: &str) -> Result<BTreeMap<String, GitOid>, MirrorError> {
        self.refs_under(&format!("{TRACKING}/{remote}/"))
    }

    /// `remote`'s tags as the last fetch saw them: `refs/remote-tags/<remote>/*`, by the tag's
    /// short name.
    pub fn tags(&self, remote: &str) -> Result<BTreeMap<String, GitOid>, MirrorError> {
        self.refs_under(&format!("{REMOTE_TAGS}/{remote}/"))
    }

    /// What the last fetch wrote of `remote`, unchecked: `refs/incoming/<remote>/*`, by the name
    /// under it (`heads/<branch>`, `tags/<tag>`). Its values are the tips the closure check takes.
    pub fn incoming(&self, remote: &str) -> Result<BTreeMap<String, GitOid>, MirrorError> {
        self.refs_under(&format!("{INCOMING}/{remote}/"))
    }

    /// Moves `remote`'s tracking refs and tags to its incoming refs, each by compare-and-swap
    /// from what the caller read before the fetch (`branches`, `tags`): one with an incoming
    /// value moves to it, one without is deleted; the incoming refs stay. A ref that names
    /// something else than was read is [`SinkError::Write`], and those after it stay. Run again,
    /// it moves nothing: a crash between two moves is finished by the next fetch.
    pub fn promote(
        &self,
        remote: &str,
        branches: &BTreeMap<String, GitOid>,
        tags: &BTreeMap<String, GitOid>,
    ) -> Result<Promoted, MirrorError> {
        let incoming = self.incoming(remote)?;
        let mut sink = GixSink::open(&self.git_dir)?;
        let mut promoted = Promoted::default();

        // 1. Each namespace: its incoming values against what was read.
        let spaces = [
            (INCOMING_HEADS, TRACKING, branches),
            (INCOMING_TAGS, REMOTE_TAGS, tags),
        ];
        for (space, target, seen) in spaces {
            let wanted: BTreeMap<&str, GitOid> = incoming
                .iter()
                .filter_map(|(name, oid)| Some((name.strip_prefix(space)?, *oid)))
                .collect();
            let names = wanted
                .keys()
                .copied()
                .chain(seen.keys().map(String::as_str));
            let names: BTreeSet<&str> = names.collect();

            // 2. Each ref moved, made or deleted from its read value.
            for name in names {
                let old = seen.get(name).copied();
                let new = wanted.get(name).copied();
                if old == new {
                    continue;
                }
                let full = format!("{target}/{remote}/{name}");
                if let BranchUpdate::Mismatch { actual } = sink.cas_ref(&full, old, new)? {
                    return Err(moved(full, old, actual));
                }
                match new {
                    Some(_) => promoted.moved += 1,
                    None => promoted.deleted += 1,
                }
            }
        }
        Ok(promoted)
    }

    /// Moves `refs/remotes/<remote>/<branch>` from `old` to `new` by compare-and-swap. A ref that
    /// names something else is left as it is, and is [`SinkError::Write`]: under the mirror's lock
    /// nothing else moves it.
    pub fn set_tracking(
        &self,
        remote: &str,
        branch: &str,
        old: Option<GitOid>,
        new: GitOid,
    ) -> Result<(), MirrorError> {
        let full = tracking_ref(remote, branch);
        let mut sink = GixSink::open(&self.git_dir)?;
        match sink.cas_ref(&full, old, Some(new))? {
            BranchUpdate::Applied => Ok(()),
            BranchUpdate::Mismatch { actual } => Err(moved(full, old, actual)),
        }
    }

    /// The commit `main` was last matched to on `remote`'s `branch`, by a sync or a push of
    /// `main`: `refs/published/<remote>/<branch>`.
    pub fn published(&self, remote: &str, branch: &str) -> Result<Option<GitOid>, MirrorError> {
        let sink = GixSink::open(&self.git_dir)?;
        Ok(sink.reference(&published_ref(remote, branch))?)
    }

    /// Moves `refs/published/<remote>/<branch>` from `old` to `new` by compare-and-swap, as
    /// [`Mirror::set_tracking`] moves a tracking ref.
    pub fn set_published(
        &self,
        remote: &str,
        branch: &str,
        old: Option<GitOid>,
        new: GitOid,
    ) -> Result<(), MirrorError> {
        let full = published_ref(remote, branch);
        let mut sink = GixSink::open(&self.git_dir)?;
        match sink.cas_ref(&full, old, Some(new))? {
            BranchUpdate::Applied => Ok(()),
            BranchUpdate::Mismatch { actual } => Err(moved(full, old, actual)),
        }
    }

    /// Sets the staging branch `refs/heads/push/<remote>/<branch>` to `to`, or deletes it when
    /// `to` is `None`, durably; gives the branch's short name.
    pub fn seed_staging(
        &self,
        remote: &str,
        branch: &str,
        to: Option<GitOid>,
    ) -> Result<String, MirrorError> {
        let name = format!("{STAGING}/{remote}/{branch}");
        let full = format!("refs/heads/{name}");
        let mut sink = GixSink::open(&self.git_dir)?;

        // Under the mirror's lock the branch is ours: moved from whatever it names.
        let actual = sink.reference(&full)?;
        if actual == to {
            return Ok(name);
        }
        match sink.cas_ref(&full, actual, to)? {
            BranchUpdate::Applied => Ok(name),
            BranchUpdate::Mismatch { actual: now } => Err(moved(full, actual, now)),
        }
    }

    /// Removes the mirror's refs of `remote` (its tracking refs, its tags and its staging
    /// branches), and gives how many; its incoming refs (a fetch's scratch) and its published
    /// refs go too, uncounted.
    pub fn remove_remote(&self, remote: &str) -> Result<u64, MirrorError> {
        let mut sink = GixSink::open(&self.git_dir)?;
        let prefixes = [
            (format!("{TRACKING}/{remote}/"), 1),
            (format!("{REMOTE_TAGS}/{remote}/"), 1),
            (format!("refs/heads/{STAGING}/{remote}/"), 1),
            (format!("{INCOMING}/{remote}/"), 0),
            (format!("{PUBLISHED}/{remote}/"), 0),
        ];

        // Each ref under the five prefixes, deleted from the value it names.
        let mut removed = 0;
        for (prefix, counted) in &prefixes {
            for (full, oid) in sink.references_under(prefix)? {
                match sink.cas_ref(&full, Some(oid), None)? {
                    BranchUpdate::Applied => removed += counted,
                    BranchUpdate::Mismatch { actual } => {
                        return Err(moved(full, Some(oid), actual));
                    }
                }
            }
        }
        Ok(removed)
    }

    /// The refs under `prefix` (which ends with `/`), each by its name without the prefix.
    fn refs_under(&self, prefix: &str) -> Result<BTreeMap<String, GitOid>, MirrorError> {
        let sink = GixSink::open(&self.git_dir)?;
        let listed = sink.references_under(prefix)?;
        let short = listed.into_iter().filter_map(|(full, oid)| {
            let name = full.strip_prefix(prefix)?;
            Some((name.to_owned(), oid))
        });
        Ok(short.collect())
    }

    /// `git/`, which holds the marker, the lock and `mirror.git`.
    fn git(&self) -> &Path {
        self.git_dir.parent().expect("mirror.git is in git/")
    }

    /// Renames `mirror.git` aside as `mirror.git.broken-<unix ms>`, a name not yet taken.
    fn set_aside(&self) -> Result<Rebuilt, MirrorError> {
        let git = self.git();
        let name = aside_name(git, BROKEN)?;
        fs::rename(&self.git_dir, git.join(&name))?;
        sync_dir(git)?;
        Ok(Rebuilt::SetAside { name })
    }
}

/// Whether `path` is inside a store's `git/` directory, the mirror's, which only the remote
/// commands write under the mirror's lock: one of its ancestors (`path` itself included, after
/// symlinks are resolved) is a directory named `git` whose parent holds a store's `FORMAT`. A
/// path that does not resolve (it does not exist) is not.
pub fn inside_store_git(path: &Path) -> bool {
    let Ok(resolved) = fs::canonicalize(path) else {
        return false;
    };
    resolved.ancestors().any(|dir| {
        let named_git = dir.file_name().is_some_and(|name| name == GIT);
        let store = dir
            .parent()
            .map(Path::to_owned)
            .map(Utf8PathBuf::from_path_buf);
        match (named_git, store) {
            (true, Some(Ok(store))) => Layout::new(store).format_file().is_file(),
            _ => false,
        }
    })
}

/// `refs/remotes/<remote>/<branch>`.
fn tracking_ref(remote: &str, branch: &str) -> String {
    format!("{TRACKING}/{remote}/{branch}")
}

/// `refs/published/<remote>/<branch>`.
fn published_ref(remote: &str, branch: &str) -> String {
    format!("{PUBLISHED}/{remote}/{branch}")
}

/// The error for a ref `full` of the mirror that named `actual` where `expected` was.
fn moved(full: String, expected: Option<GitOid>, actual: Option<GitOid>) -> MirrorError {
    let show =
        |oid: Option<GitOid>| oid.map_or_else(|| "nothing".to_owned(), |oid| oid.to_string());
    MirrorError::Sink(SinkError::Write {
        reason: format!(
            "it names {}, not {}: something other than SwarmOps moved it",
            show(actual),
            show(expected)
        ),
        what: full,
    })
}

/// The first name `<prefix><unix ms>` not yet taken in `git`, from now on: what a broken
/// repository is set aside as.
pub(crate) fn aside_name(git: &Path, prefix: &str) -> io::Result<String> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    let mut ms = since.as_millis();

    let mut name = format!("{prefix}{ms}");
    while exists(&git.join(&name))? {
        ms += 1;
        name = format!("{prefix}{ms}");
    }
    Ok(name)
}

/// Whether `path` is there (a symlink is not followed).
pub(crate) fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Makes the directory `path`; whether it made it.
pub(crate) fn make_dir(path: &Path) -> io::Result<bool> {
    match fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(false),
        Err(error) => Err(error),
    }
}

/// Whether the file `path` holds `marker`, a layout's; a missing one does not.
pub(crate) fn holds_marker(path: &Path, marker: &[u8]) -> io::Result<bool> {
    match fs::read(path) {
        Ok(found) => Ok(found == marker),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Writes `git/MIRROR`: to a temporary file, synced, then renamed onto it. `git/` is synced by
/// the caller.
fn write_marker(git: &Path) -> io::Result<()> {
    let temp = git.join(format!("{MARKER_FILE}.tmp"));
    let mut file = File::create(&temp)?;
    file.write_all(MARKER)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, git.join(MARKER_FILE))
}

/// fsyncs the directory `path`.
pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}
