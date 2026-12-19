//! `HostFs` (§3.5 of the M5 design): the calls a workspace makes on its materialised tree, the
//! host's files the agent edits. The workspace's durable files go through the store's `FsOps`
//! instead; this layer has no sync, because the tree is a copy of what the store holds durably.
//!
//! ```text
//! materialize, status, commit, discard
//!          │                    │
//!          ▼                    ▼
//!      HostFs (the tree)     FsOps (workspace.json, intents, registry)
//!      RealHost              RealFs
//!      RecordingHost         CrashAtFs (test-hooks)
//!      CrashAtHost
//!      (both test-hooks)
//! ```
//!
//! The M5 plan's task W1 froze the trait; task W5 wrote `RealHost`, `RecordingHost` and
//! `CrashAtHost`, and added the two calls the frozen list lacked: [`HostFs::read_link`] (a
//! symlink's target, which status and the edit check compare) and [`HostFs::set_mode`] (the
//! executable bit, which a materialisation and the volume probe write).
//!
//! Every write names a root and a path below it (the M16 design §1). On Unix `RealHost` walks
//! down from the root one directory at a time and never follows a link below it:
//!
//! ```text
//! root (followed) ─openat(NOFOLLOW)─▶ d1 ─openat(NOFOLLOW)─▶ d2 ─▶ temp, renameat │ unlinkat │ …
//!                       │ a link or a file: Swapped(path) → E_WS_DIRTY
//!                       └ another failure: Unopened(dir)  → E_IO naming the directory
//! ```
//!
//! Other platforms write by the full path after the caller's pre-write check.
//!
//! A rooted write fails with a [`HostError`], which says which of the two it met, or holds the
//! host's own error; a read names a full path and fails with the host's `io::Error`. The two
//! are told apart by the error's type and never by what an `io::Error` carries: an `io::Error`
//! is not required to give back the value it was made of.

use std::fmt;
use std::io;
use std::path::Path;
#[cfg(feature = "test-hooks")]
use std::path::PathBuf;
#[cfg(feature = "test-hooks")]
use std::sync::Mutex;
#[cfg(feature = "test-hooks")]
use std::sync::atomic::{AtomicU64, Ordering};

use swarmops_store::utf8_path;

/// What a path is on the host, as `symlink_metadata` sees it: a symlink is never followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HostKind {
    /// A regular file.
    File,
    /// A directory.
    Dir,
    /// A symlink.
    Symlink,
    /// Anything else: a FIFO, a socket, a device.
    Other,
}

/// A path's metadata, as status compares it with the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HostMeta {
    /// What the path is.
    pub kind: HostKind,
    /// Its size in bytes.
    pub size: u64,
    /// Its modification time, in nanoseconds since the Unix epoch.
    pub mtime_ns: i64,
    /// Its inode number; 0 where the platform has no stable one (Windows).
    pub inode: u64,
    /// Its permission bits (`st_mode & 0o7777`); 0 where the platform has none.
    pub mode: u32,
}

/// The calls a workspace makes on its materialised tree, and no others. A write names the
/// workspace's `root` and a `rel` path below it (`/`-separated) and fails with a
/// [`HostError`]; a read names a full path and fails with the host's own error.
pub trait HostFs: Send + Sync {
    /// Writes `bytes` to `rel` below `root`: a temp file in the same directory, then a rename
    /// over the path, so that a reader never sees half a file. Missing directories are made.
    /// No sync.
    fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()>;

    /// Makes a symlink at `rel` below `root` holding `target`; missing directories are made.
    fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()>;

    /// `path`'s metadata, without following a symlink; `None` when nothing is there.
    fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>>;

    /// The bytes of the file at `path`.
    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// The names in the directory at `path`, in no order.
    fn read_dir(&self, path: &Path) -> io::Result<Vec<String>>;

    /// Removes the file or symlink at `rel` below `root`.
    fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()>;

    /// Removes the directory at `rel` below `root` if it is empty; whether it did.
    fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool>;

    /// Makes the directory at `rel` below `root` and every missing parent.
    fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()>;

    /// Renames `from` to `to`, both below `root`, replacing what `to` names.
    fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()>;

    /// The target of the symlink at `path`, never followed.
    fn read_link(&self, path: &Path) -> io::Result<String>;

    /// Sets the permission bits of the file at `rel` below `root` to `mode` (`0o755`, say); a
    /// no-op where the platform has none. On Unix a file that is not a regular one with one
    /// link is refused as swapped: a hard link would carry the mode outside the root.
    fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()>;

    /// Writes `bytes` to `rel` below `root` as [`HostFs::write_file`] does, the file readable
    /// and writable by its owner alone (`0o600`): a file that names an identity, as the
    /// hold record does. [`RealHost`] makes it with that mode; this default writes, then sets it.
    fn write_private(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        self.write_file(root, rel, bytes)?;
        self.set_mode(root, rel, PRIVATE_MODE)
    }
}

/// The permission bits of a file only its owner reads and writes, as the registry's entries.
const PRIVATE_MODE: u32 = 0o600;

/// Why a write below a workspace's root failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum HostError {
    /// The write met, below the root, something other than a directory where it walks down, or
    /// other than a regular file with one link where it sets a mode: the path below the root.
    Swapped(String),
    /// A directory the write walks through would not open.
    Unopened {
        /// The directory's path below the root (`.` for the root).
        dir: String,
        /// Why it would not open.
        source: io::Error,
    },
    /// Any other failure: the host's own error.
    Io(io::Error),
}

/// What a write below a workspace's root returns.
pub type HostResult<T> = Result<T, HostError>;

impl HostError {
    /// The kind of the failure: the host's error's, and `Other` for a swapped path.
    #[must_use]
    pub fn kind(&self) -> io::ErrorKind {
        match self {
            Self::Swapped(_) => io::ErrorKind::Other,
            Self::Unopened { source, .. } | Self::Io(source) => source.kind(),
        }
    }

    /// The path below the root that the write found swapped, if that is what failed.
    #[must_use]
    pub fn swapped_path(&self) -> Option<&str> {
        match self {
            Self::Swapped(path) => Some(path),
            Self::Unopened { .. } | Self::Io(_) => None,
        }
    }

    /// The directory below the root that the write could not open, if that is what failed.
    #[must_use]
    pub fn unopened_dir(&self) -> Option<&str> {
        match self {
            Self::Unopened { dir, .. } => Some(dir),
            Self::Swapped(_) | Self::Io(_) => None,
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Swapped(path) => write!(f, "{path} was replaced during the write"),
            Self::Unopened { dir, source } => write!(f, "{dir}: {source}"),
            Self::Io(source) => source.fmt(f),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Swapped(_) => None,
            Self::Unopened { source, .. } => Some(source),
            Self::Io(source) => source.source(),
        }
    }
}

impl From<io::Error> for HostError {
    fn from(source: io::Error) -> Self {
        Self::Io(source)
    }
}

/// A failed call on the workspace's tree, as the commands word it: a read's `io::Error`, which
/// names neither a swapped path nor a directory, or a write's [`HostError`].
pub(crate) trait HostFailure: fmt::Display {
    /// The path below the root that the call found swapped, if that is what failed.
    fn swapped_path(&self) -> Option<&str> {
        None
    }

    /// The directory below the root that the call could not open, if that is what failed.
    fn unopened_dir(&self) -> Option<&str> {
        None
    }
}

impl HostFailure for io::Error {}

impl HostFailure for HostError {
    fn swapped_path(&self) -> Option<&str> {
        HostError::swapped_path(self)
    }

    fn unopened_dir(&self) -> Option<&str> {
        HostError::unopened_dir(self)
    }
}

/// The error of a write that met a swapped `rel`.
#[cfg(unix)]
fn swapped(rel: &str) -> HostError {
    HostError::Swapped(rel.to_owned())
}

/// The error of directory `dir` that would not open, because of `source`.
#[cfg(unix)]
fn unopened(dir: &str, source: io::Error) -> HostError {
    HostError::Unopened {
        dir: dir.to_owned(),
        source,
    }
}

/// `dir`'s parent and its last name: the root and the path a write that removes `dir` itself
/// names (a parent of `""` is `.`).
pub(crate) fn split_root(dir: &Path) -> io::Result<(&Path, &str)> {
    let name = utf8_path::file_name(dir).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{dir} names no directory", dir = dir.display()),
        )
    })?;
    let parent = match dir.parent() {
        Some(parent) if !utf8_path::text(parent).is_empty() => parent,
        _ => Path::new("."),
    };
    Ok((parent, name))
}

/// `rel`'s directories and its last name; an empty name, `.` or `..` is refused, as no write
/// below the root goes through one.
fn split(rel: &str) -> io::Result<(Vec<&str>, &str)> {
    let mut parts: Vec<&str> = rel.split('/').collect();
    if parts.iter().any(|part| matches!(*part, "" | "." | "..")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{rel} is not a path below the workspace"),
        ));
    }
    let name = parts.pop().unwrap_or_default();
    Ok((parts, name))
}

/// The suffix of the temp a [`RealHost::write_file`] writes beside its path: one name per path,
/// so that a write killed between the temp and the rename leaves a temp the next write of that
/// path reuses, rather than one more file.
const TEMP_SUFFIX: &str = ".swarmws-tmp";

/// The host's own filesystem.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct RealHost;

impl HostFs for RealHost {
    fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        walk::write_file(root, rel, bytes)
    }

    fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()> {
        walk::symlink(root, rel, target)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(host_meta(&meta))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let name = entry?.file_name();
            let name = name.into_string().map_err(|raw| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{path} holds a name that is not UTF-8: {}",
                        raw.display(),
                        path = path.display()
                    ),
                )
            })?;
            names.push(name);
        }
        Ok(names)
    }

    fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()> {
        walk::remove_file(root, rel)
    }

    fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool> {
        walk::remove_dir_if_empty(root, rel)
    }

    fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()> {
        walk::create_dir_all(root, rel)
    }

    fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()> {
        walk::rename(root, from, to)
    }

    fn read_link(&self, path: &Path) -> io::Result<String> {
        let target = std::fs::read_link(path)?;
        target.into_os_string().into_string().map_err(|raw| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "the symlink {path} holds a target that is not UTF-8: {}",
                    raw.display(),
                    path = path.display()
                ),
            )
        })
    }

    fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()> {
        walk::set_mode(root, rel, mode)
    }

    fn write_private(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        walk::write_private(root, rel, bytes)
    }
}

/// The writes of `RealHost`: rooted and never following a link below the root on Unix, by the
/// full path elsewhere.
#[cfg(unix)]
use nofollow as walk;

/// The writes of `RealHost`: rooted and never following a link below the root on Unix, by the
/// full path elsewhere.
#[cfg(not(unix))]
use fullpath as walk;

/// `RealHost`'s writes on Unix: each directory below the root opened with `O_NOFOLLOW` from the
/// one above it, the write made relative to the last one.
#[cfg(unix)]
mod nofollow {
    use std::io;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    use rustix::fs::{AtFlags, FileType, Mode, OFlags};
    use rustix::io::Errno;

    use super::{HostError, HostResult, PRIVATE_MODE, TEMP_SUFFIX, split, swapped, unopened};

    /// How the root is opened: links above and at it followed.
    const ROOT_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC);

    /// How a directory below the root is opened: never through a link.
    const DIR_FLAGS: OFlags = ROOT_FLAGS.union(OFlags::NOFOLLOW);

    /// How a temp is made: new, never through a link.
    const TEMP_FLAGS: OFlags = OFlags::WRONLY
        .union(OFlags::CREATE)
        .union(OFlags::EXCL)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    /// How a file is opened to set its mode: never through a link, never blocking on a FIFO.
    const MODE_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);

    /// The mode a new file or directory asks for, before the umask.
    const NEW_FILE_MODE: u32 = 0o666;

    /// The mode a new directory asks for, before the umask.
    const NEW_DIR_MODE: u32 = 0o777;

    /// A mode's permission bits as the platform's `mode_t` holds them: 32 bits on Linux, 16 on
    /// macOS. Bits above the permission bits are dropped, never wrapped into them.
    fn mode_bits(mode: u32) -> Mode {
        Mode::from_bits_truncate(rustix::fs::RawMode::try_from(mode & 0o7777).unwrap_or(0o7777))
    }

    /// What a walk does with a directory that is missing.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Missing {
        /// Makes it: a write.
        Make,
        /// Fails with `NotFound`: a removal or a rename.
        Fail,
    }

    /// The directory `parents` names below `root`: the root opened as it is, then each of
    /// `parents` from the one above it, never through a link.
    pub(super) fn descend(root: &Path, parents: &[&str], missing: Missing) -> HostResult<OwnedFd> {
        // 1. The root, followed.
        let mut fd = rustix::fs::open(root, ROOT_FLAGS, Mode::empty())
            .map_err(|e| unopened(".", e.into()))?;

        // 2. Each directory below it, never followed; a missing one made when asked.
        for (n, name) in parents.iter().enumerate() {
            let shown = parents[..=n].join("/");
            fd = open_dir(&fd, name, &shown, missing)?;
        }
        Ok(fd)
    }

    /// Directory `name` in `dir` (`shown` below the root), never through a link.
    fn open_dir(dir: &OwnedFd, name: &str, shown: &str, missing: Missing) -> HostResult<OwnedFd> {
        // 1. Opened as it is; a link or a file is a swap.
        match rustix::fs::openat(dir, name, DIR_FLAGS, Mode::empty()) {
            Ok(fd) => return Ok(fd),
            Err(Errno::NOENT) if missing == Missing::Make => {}
            Err(e) => return Err(dir_failed(shown, e)),
        }

        // 2. Missing: made (or made meanwhile by another write), then opened.
        match rustix::fs::mkdirat(dir, name, mode_bits(NEW_DIR_MODE)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(unopened(shown, e.into())),
        }
        rustix::fs::openat(dir, name, DIR_FLAGS, Mode::empty()).map_err(|e| dir_failed(shown, e))
    }

    /// Why directory `shown` would not open: swapped for a link (`ELOOP`, `EMLINK` on FreeBSD)
    /// or for a file (`ENOTDIR`), else unopened.
    fn dir_failed(shown: &str, e: Errno) -> HostError {
        if is_swap(e) {
            return swapped(shown);
        }
        unopened(shown, e.into())
    }

    /// The host's error `e`, of a call past the walk: neither a swap nor a directory.
    fn failed(e: Errno) -> HostError {
        HostError::Io(e.into())
    }

    /// Whether an `O_NOFOLLOW` open failed on a link or on a file where a directory was.
    fn is_swap(e: Errno) -> bool {
        e == Errno::LOOP || e == Errno::MLINK || e == Errno::NOTDIR
    }

    /// The directory above `rel` below `root`, and `rel`'s last name.
    fn parent_of<'r>(
        root: &Path,
        rel: &'r str,
        missing: Missing,
    ) -> HostResult<(OwnedFd, &'r str)> {
        let (parents, name) = split(rel)?;
        Ok((descend(root, &parents, missing)?, name))
    }

    /// See `HostFs::write_file`.
    pub(super) fn write_file(root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        write_mode(root, rel, bytes, NEW_FILE_MODE)
    }

    /// See `HostFs::write_private`: the temp made with [`PRIVATE_MODE`], so the path never
    /// holds the bytes with more.
    pub(super) fn write_private(root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        write_mode(root, rel, bytes, PRIVATE_MODE)
    }

    /// Writes `bytes` to `rel` below `root`, a new file asking for `mode` before the umask.
    fn write_mode(root: &Path, rel: &str, bytes: &[u8], mode: u32) -> HostResult<()> {
        // 1. The temp beside the path; one a killed write left is removed, never followed.
        let (dir, name) = parent_of(root, rel, Missing::Make)?;
        let temp = format!(".{name}{TEMP_SUFFIX}");
        match rustix::fs::unlinkat(&dir, temp.as_str(), AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(e) => return Err(failed(e)),
        }

        // 2. Made new (`O_EXCL`, `O_NOFOLLOW`), written, renamed over the path in the same
        //    directory. No sync: the store holds the bytes durably.
        let fd =
            rustix::fs::openat(&dir, temp.as_str(), TEMP_FLAGS, mode_bits(mode)).map_err(failed)?;
        let mut file = std::fs::File::from(fd);
        io::Write::write_all(&mut file, bytes)?;
        drop(file);
        rustix::fs::renameat(&dir, temp.as_str(), &dir, name).map_err(failed)
    }

    /// See `HostFs::symlink`.
    pub(super) fn symlink(root: &Path, rel: &str, target: &str) -> HostResult<()> {
        let (dir, name) = parent_of(root, rel, Missing::Make)?;
        rustix::fs::symlinkat(target, &dir, name).map_err(failed)
    }

    /// See `HostFs::remove_file`.
    pub(super) fn remove_file(root: &Path, rel: &str) -> HostResult<()> {
        let (dir, name) = parent_of(root, rel, Missing::Fail)?;
        rustix::fs::unlinkat(&dir, name, AtFlags::empty()).map_err(failed)
    }

    /// See `HostFs::remove_dir_if_empty`; a file or a link where the directory was is a swap.
    pub(super) fn remove_dir_if_empty(root: &Path, rel: &str) -> HostResult<bool> {
        let (dir, name) = parent_of(root, rel, Missing::Fail)?;
        match rustix::fs::unlinkat(&dir, name, AtFlags::REMOVEDIR) {
            Ok(()) => Ok(true),
            Err(Errno::NOTEMPTY | Errno::EXIST) => Ok(false),
            Err(Errno::NOTDIR) => Err(swapped(rel)),
            Err(e) => Err(failed(e)),
        }
    }

    /// See `HostFs::create_dir_all`.
    pub(super) fn create_dir_all(root: &Path, rel: &str) -> HostResult<()> {
        let (mut parents, name) = split(rel)?;
        parents.push(name);
        descend(root, &parents, Missing::Make).map(drop)
    }

    /// See `HostFs::rename`.
    pub(super) fn rename(root: &Path, from: &str, to: &str) -> HostResult<()> {
        let (from_dir, from_name) = parent_of(root, from, Missing::Fail)?;
        let (to_dir, to_name) = parent_of(root, to, Missing::Fail)?;
        rustix::fs::renameat(&from_dir, from_name, &to_dir, to_name).map_err(failed)
    }

    /// See `HostFs::set_mode`: the file opened without following a link, checked to be a
    /// regular file with one link, then its mode set through the descriptor.
    pub(super) fn set_mode(root: &Path, rel: &str, mode: u32) -> HostResult<()> {
        // 1. The file itself, never a link.
        let (dir, name) = parent_of(root, rel, Missing::Fail)?;
        let fd = match rustix::fs::openat(&dir, name, MODE_FLAGS, Mode::empty()) {
            Ok(fd) => fd,
            Err(e) if is_swap(e) => return Err(swapped(rel)),
            Err(e) => return Err(failed(e)),
        };

        // 2. A regular file with one link: else the mode would reach another path.
        let stat = rustix::fs::fstat(&fd).map_err(failed)?;
        let regular = FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile;
        if !regular || stat.st_nlink != 1 {
            return Err(swapped(rel));
        }
        rustix::fs::fchmod(&fd, mode_bits(mode)).map_err(failed)
    }
}

/// `RealHost`'s writes where the rooted walk is not built: by the full path, after the
/// caller's pre-write check (the M16 design §1).
#[cfg(not(unix))]
mod fullpath {
    use std::io;
    use std::path::Path;

    use super::{HostResult, TEMP_SUFFIX, split};

    /// `rel` below `root`, checked to name a path below it.
    fn full(root: &Path, rel: &str) -> io::Result<std::path::PathBuf> {
        split(rel)?;
        Ok(root.join(rel))
    }

    /// See `HostFs::write_file`.
    pub(super) fn write_file(root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        // 1. The temp beside the path; one a killed write left is removed.
        let path = full(root, rel)?;
        let (_, name) = split(rel)?;
        let temp = path.with_file_name(format!(".{name}{TEMP_SUFFIX}"));
        match std::fs::remove_file(&temp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }

        // 2. Made new, written, renamed over the path. No sync.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        io::Write::write_all(&mut file, bytes)?;
        drop(file);
        Ok(std::fs::rename(&temp, path)?)
    }

    /// See `HostFs::symlink`.
    pub(super) fn symlink(root: &Path, rel: &str, target: &str) -> HostResult<()> {
        Ok(make_symlink(target, &full(root, rel)?)?)
    }

    /// See `HostFs::remove_file`.
    pub(super) fn remove_file(root: &Path, rel: &str) -> HostResult<()> {
        Ok(std::fs::remove_file(full(root, rel)?)?)
    }

    /// See `HostFs::remove_dir_if_empty`.
    pub(super) fn remove_dir_if_empty(root: &Path, rel: &str) -> HostResult<bool> {
        match std::fs::remove_dir(full(root, rel)?) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// See `HostFs::create_dir_all`.
    pub(super) fn create_dir_all(root: &Path, rel: &str) -> HostResult<()> {
        Ok(std::fs::create_dir_all(full(root, rel)?)?)
    }

    /// See `HostFs::rename`.
    pub(super) fn rename(root: &Path, from: &str, to: &str) -> HostResult<()> {
        Ok(std::fs::rename(full(root, from)?, full(root, to)?)?)
    }

    /// See `HostFs::write_private`: no permission bits on these platforms, the plain write.
    pub(super) fn write_private(root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        write_file(root, rel, bytes)
    }

    /// See `HostFs::set_mode`: no permission bits on these platforms, nothing to set.
    pub(super) fn set_mode(root: &Path, rel: &str, _mode: u32) -> HostResult<()> {
        full(root, rel)?;
        Ok(())
    }

    /// A symlink at `path` holding `target`: a file symlink, which needs a privilege Windows
    /// does not give by default (the volume probe finds out).
    #[cfg(windows)]
    fn make_symlink(target: &str, path: &Path) -> io::Result<()> {
        std::os::windows::fs::symlink_file(target, path)
    }

    /// No symlinks on this platform.
    #[cfg(not(windows))]
    fn make_symlink(_target: &str, _path: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// What `meta` says of its path.
fn host_meta(meta: &std::fs::Metadata) -> HostMeta {
    // 1. The kind, a symlink never followed.
    let file_type = meta.file_type();
    let kind = if file_type.is_symlink() {
        HostKind::Symlink
    } else if file_type.is_dir() {
        HostKind::Dir
    } else if file_type.is_file() {
        HostKind::File
    } else {
        HostKind::Other
    };

    // 2. The modification time in nanoseconds, before 1970 negative, clamped to i64.
    let mtime_ns = meta.modified().map_or(0, |time| {
        let ns = match time.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
            Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
        };
        i64::try_from(ns.clamp(i128::from(i64::MIN), i128::from(i64::MAX))).unwrap_or(0)
    });

    // 3. The inode and the permission bits, where the platform has them.
    let (inode, mode) = inode_and_mode(meta);
    HostMeta {
        kind,
        size: meta.len(),
        mtime_ns,
        inode,
        mode,
    }
}

/// `meta`'s inode number and permission bits.
#[cfg(unix)]
fn inode_and_mode(meta: &std::fs::Metadata) -> (u64, u32) {
    use std::os::unix::fs::MetadataExt;
    (meta.ino(), meta.mode() & 0o7777)
}

/// No stable inode and no permission bits in std on this platform.
#[cfg(not(unix))]
fn inode_and_mode(_meta: &std::fs::Metadata) -> (u64, u32) {
    (0, 0)
}

/// A [`HostFs`] method, as [`RecordingHost`] records it (feature `test-hooks`).
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HostMethod {
    /// [`HostFs::write_file`] and [`HostFs::write_private`].
    WriteFile,
    /// [`HostFs::symlink`].
    Symlink,
    /// [`HostFs::symlink_metadata`].
    SymlinkMetadata,
    /// [`HostFs::read_file`].
    ReadFile,
    /// [`HostFs::read_dir`].
    ReadDir,
    /// [`HostFs::remove_file`].
    RemoveFile,
    /// [`HostFs::remove_dir_if_empty`].
    RemoveDirIfEmpty,
    /// [`HostFs::create_dir_all`].
    CreateDirAll,
    /// [`HostFs::rename`].
    Rename,
    /// [`HostFs::read_link`].
    ReadLink,
    /// [`HostFs::set_mode`].
    SetMode,
}

/// One call [`RecordingHost`] saw: the method and the path it named, a write's root joined to
/// its path below it (`from` for a rename).
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostCall {
    /// The method.
    pub method: HostMethod,
    /// The path.
    pub path: PathBuf,
}

/// A host that forwards every call to `inner` and records it, in order: what a test counts to
/// see that an update writes only what changed (feature `test-hooks`).
#[cfg(feature = "test-hooks")]
#[non_exhaustive]
pub struct RecordingHost<H: HostFs = RealHost> {
    /// The host the calls go to.
    inner: H,
    /// The calls so far.
    calls: Mutex<Vec<HostCall>>,
}

#[cfg(feature = "test-hooks")]
impl<H: HostFs> RecordingHost<H> {
    /// Records the calls made on `inner`.
    pub fn new(inner: H) -> RecordingHost<H> {
        RecordingHost {
            inner,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<HostCall> {
        self.calls.lock().expect("no recorder panicked").clone()
    }

    /// The paths of the calls of `method` so far, in order.
    pub fn calls_of(&self, method: HostMethod) -> Vec<PathBuf> {
        (self.calls().into_iter())
            .filter(|call| call.method == method)
            .map(|call| call.path)
            .collect()
    }

    /// Forgets the calls so far.
    pub fn clear(&self) {
        self.calls.lock().expect("no recorder panicked").clear();
    }

    /// Records a call of `method` on `path`.
    fn record(&self, method: HostMethod, path: &Path) {
        let call = HostCall {
            method,
            path: path.to_owned(),
        };
        self.calls.lock().expect("no recorder panicked").push(call);
    }
}

#[cfg(feature = "test-hooks")]
impl<H: HostFs> HostFs for RecordingHost<H> {
    fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        self.record(HostMethod::WriteFile, &root.join(rel));
        self.inner.write_file(root, rel, bytes)
    }

    fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()> {
        self.record(HostMethod::Symlink, &root.join(rel));
        self.inner.symlink(root, rel, target)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>> {
        self.record(HostMethod::SymlinkMetadata, path);
        self.inner.symlink_metadata(path)
    }

    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.record(HostMethod::ReadFile, path);
        self.inner.read_file(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<String>> {
        self.record(HostMethod::ReadDir, path);
        self.inner.read_dir(path)
    }

    fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()> {
        self.record(HostMethod::RemoveFile, &root.join(rel));
        self.inner.remove_file(root, rel)
    }

    fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool> {
        self.record(HostMethod::RemoveDirIfEmpty, &root.join(rel));
        self.inner.remove_dir_if_empty(root, rel)
    }

    fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()> {
        self.record(HostMethod::CreateDirAll, &root.join(rel));
        self.inner.create_dir_all(root, rel)
    }

    fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()> {
        self.record(HostMethod::Rename, &root.join(from));
        self.inner.rename(root, from, to)
    }

    fn read_link(&self, path: &Path) -> io::Result<String> {
        self.record(HostMethod::ReadLink, path);
        self.inner.read_link(path)
    }

    fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()> {
        self.record(HostMethod::SetMode, &root.join(rel));
        self.inner.set_mode(root, rel, mode)
    }

    fn write_private(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        self.record(HostMethod::WriteFile, &root.join(rel));
        self.inner.write_private(root, rel, bytes)
    }
}

/// Fault injection for crash tests (feature `test-hooks`), as the store's `CrashAtFs`: forwards
/// to `inner`, except that the k-th call (counting every [`HostFs`] method, from 1) aborts the
/// process with [`swarmops_process::abort`] instead of running, as a crash at that exact point
/// would. It counts every call ([`CrashAtHost::calls`]). A [`HostFs::write_private`] runs as the
/// trait's default, a write then a mode: two calls, as through a wrapper that does not forward
/// it.
#[cfg(feature = "test-hooks")]
#[non_exhaustive]
pub struct CrashAtHost<H: HostFs = RealHost> {
    /// The host the calls go to.
    inner: H,
    /// Calls left until the abort, the fatal one included; 0 never aborts.
    crash_at: AtomicU64,
    /// Every call so far, the fatal one included.
    calls: AtomicU64,
}

#[cfg(feature = "test-hooks")]
impl<H: HostFs> CrashAtHost<H> {
    /// Wraps `inner` so that call number `k` aborts; `k == 0` never aborts.
    pub fn new(inner: H, k: u64) -> CrashAtHost<H> {
        CrashAtHost {
            inner,
            crash_at: AtomicU64::new(k),
            calls: AtomicU64::new(0),
        }
    }

    /// How many calls it has seen.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    /// Counts one call, and aborts if it is the k-th.
    fn tick(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let before = self
            .crash_at
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            });
        if before == Ok(1) {
            swarmops_process::abort();
        }
    }
}

#[cfg(feature = "test-hooks")]
impl<H: HostFs> HostFs for CrashAtHost<H> {
    fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
        self.tick();
        self.inner.write_file(root, rel, bytes)
    }

    fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()> {
        self.tick();
        self.inner.symlink(root, rel, target)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>> {
        self.tick();
        self.inner.symlink_metadata(path)
    }

    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.tick();
        self.inner.read_file(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<String>> {
        self.tick();
        self.inner.read_dir(path)
    }

    fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()> {
        self.tick();
        self.inner.remove_file(root, rel)
    }

    fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool> {
        self.tick();
        self.inner.remove_dir_if_empty(root, rel)
    }

    fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()> {
        self.tick();
        self.inner.create_dir_all(root, rel)
    }

    fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()> {
        self.tick();
        self.inner.rename(root, from, to)
    }

    fn read_link(&self, path: &Path) -> io::Result<String> {
        self.tick();
        self.inner.read_link(path)
    }

    fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()> {
        self.tick();
        self.inner.set_mode(root, rel, mode)
    }
}

#[cfg(test)]
mod tests {
    // Named here: the parent imports it under `test-hooks` only.
    use std::path::PathBuf;

    use super::*;

    /// A fresh directory to root writes at; the guard removes it.
    fn root() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = utf8_path::from_path(tmp.path()).unwrap().to_owned();
        (tmp, root)
    }

    /// A FIFO at `name` below `root`: a file that is not a regular one, whose plain open for
    /// reading blocks until a writer comes.
    #[cfg(target_os = "linux")]
    fn fifo(root: &Path, name: &str) -> PathBuf {
        use rustix::fs::{CWD, FileType, Mode};

        let path = root.join(name);
        let mode = Mode::from_raw_mode(PRIVATE_MODE);
        rustix::fs::mknodat(CWD, &path, FileType::Fifo, mode, 0).unwrap();
        path
    }

    /// The permission bits of `path`, a link never followed. Read by the FIFO test alone, which
    /// runs on Linux.
    #[cfg(target_os = "linux")]
    fn mode_of(path: &Path) -> u32 {
        RealHost.symlink_metadata(path).unwrap().unwrap().mode
    }

    /// No write below the root goes through an empty name, `.` or `..`: `split` refuses each
    /// wherever it stands, and a write naming one leaves the root's parent as it was.
    #[test]
    fn split_refuses_empty_dot_and_dotdot() {
        // 1. Refused: an empty path, an empty part at either end or inside, `.` and `..`.
        for rel in [
            "", "/", "/a", "a/", "a//b", ".", "./a", "a/.", "a/./b", "..", "../a", "a/..", "a/../b",
        ] {
            let e = split(rel).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{rel:?}");
        }

        // 2. Passed: plain names, a dot inside a name.
        assert_eq!(split("a").unwrap(), (vec![], "a"));
        assert_eq!(split("a/..b/c.").unwrap(), (vec!["a", "..b"], "c."));

        // 3. A write through `..` reaches nothing above the root.
        let (_tmp, outer) = root();
        let inner = outer.join("root");
        std::fs::create_dir(&inner).unwrap();
        let e = RealHost.write_file(&inner, "../escaped", b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(RealHost.read_dir(&outer).unwrap(), ["root"]);
    }

    /// A file or a link where the directory was is a swap naming the path, not a plain failure
    /// and not "still holds something"; neither is removed.
    #[test]
    #[cfg(unix)]
    fn remove_dir_if_empty_passes_notdir() {
        // 1. A file, and a link to an empty directory, where a directory is removed.
        let (_tmp, root) = root();
        std::fs::write(root.join("file"), b"x").unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        std::os::unix::fs::symlink("target", root.join("link")).unwrap();

        // 2. Each is a swap of that path, left where it was; the link's target too.
        for rel in ["file", "link"] {
            let e = RealHost.remove_dir_if_empty(&root, rel).unwrap_err();
            assert_eq!(e.swapped_path(), Some(rel), "{e}");
        }
        let mut names = RealHost.read_dir(&root).unwrap();
        names.sort();
        assert_eq!(names, ["file", "link", "target"]);
    }

    /// A FIFO is refused as swapped and keeps its mode: only a regular file gets one. The test
    /// holds the FIFO open, so the refusal does not rest on how `set_mode` opens it.
    #[test]
    #[cfg(target_os = "linux")]
    fn set_mode_refuses_a_non_regular_file() {
        // 1. A FIFO with a reader and a writer: no open of it blocks.
        let (_tmp, root) = root();
        let path = fifo(&root, "pipe");
        let _held = (std::fs::OpenOptions::new())
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();

        // 2. Refused, its mode as it was.
        let e = RealHost.set_mode(&root, "pipe", 0o755).unwrap_err();
        assert_eq!(e.swapped_path(), Some("pipe"), "{e}");
        assert_eq!(mode_of(&path), PRIVATE_MODE);
    }

    /// How long `set_mode` may take on a FIFO before it counts as blocked: an open and a stat.
    #[cfg(target_os = "linux")]
    const FIFO_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

    /// A FIFO no one writes to does not block `set_mode`: a plain open for reading would wait
    /// for a writer for ever, and an update with it.
    #[test]
    #[cfg(target_os = "linux")]
    fn set_mode_opens_nonblocking() {
        // 1. A FIFO no one holds, its mode set on another thread.
        let (_tmp, root) = root();
        let path = fifo(&root, "pipe");
        let (done, result) = std::sync::mpsc::channel();
        let walked = root.clone();
        std::thread::spawn(move || done.send(RealHost.set_mode(&walked, "pipe", 0o755)));

        // 2. Its answer; a writer then frees an open that blocked, so no thread outlives this.
        let answer = result.recv_timeout(FIFO_WAIT);
        let _writer = (std::fs::OpenOptions::new())
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();

        // 3. It came, and refuses the FIFO.
        let e = answer.expect("set_mode blocked on a FIFO").unwrap_err();
        assert_eq!(e.swapped_path(), Some("pipe"), "{e}");
    }

    /// The writers that make one missing path at once.
    #[cfg(unix)]
    const RACERS: usize = 8;

    /// How many missing paths the writers race on.
    #[cfg(unix)]
    const RACES: usize = 16;

    /// A directory another write made between this one's open and its `mkdirat` is opened, not
    /// reported: every writer of one missing path succeeds.
    #[test]
    #[cfg(unix)]
    fn missing_make_guards_mkdirat_eexist() {
        let (_tmp, root) = root();
        for race in 0..RACES {
            // 1. One missing path, four directories deep, for every writer.
            let rel = format!("r{race}/a/b/c");
            let start = std::sync::Barrier::new(RACERS);

            // 2. All make it at once.
            let made: Vec<HostResult<()>> = std::thread::scope(|scope| {
                let writers: Vec<_> = (0..RACERS)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            RealHost.create_dir_all(&root, &rel)
                        })
                    })
                    .collect();
                (writers.into_iter())
                    .map(|writer| writer.join().unwrap())
                    .collect()
            });

            // 3. None failed, and the path is a directory.
            for result in made {
                result.unwrap_or_else(|e| panic!("race {race}: {e}"));
            }
            let meta = RealHost
                .symlink_metadata(&root.join(&rel))
                .unwrap()
                .unwrap();
            assert_eq!(meta.kind, HostKind::Dir);
        }
    }
}
