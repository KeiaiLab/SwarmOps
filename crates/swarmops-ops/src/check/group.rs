//! A check's exclusive group (M31-8): the lock that lets only one check of a group run on a host
//! at a time, taken before the check starts, waited for up to a bound, held until the check has
//! ended, and shared with the check's processes.
//!
//! ```text
//!   preflight(dir, selected): a check names a group ─▶ the directory is absolute and is one
//!                             (E_INVALID_ARG group_locks_dir) ─▶ each group's file opened, made
//!                             if missing, a regular file (E_IO), before any check starts
//!   per check: open(dir, name) ─▶ acquire(file, wait_s, stop, pause)
//!       try_lock ─ taken ─▶ pause 250 ms, again; at most wait_s * 4 pauses; the stop flag read
//!                           before each pause
//!       Held(Guard, pauses) │ TimedOut │ Stopped │ Failed
//!   the Guard unlocks on drop: the lock goes at once, whoever still has the descriptor open
//! ```
//!
//! The lock is the kernel's advisory lock (`flock`) on the regular file `<dir>/<name>.lock`,
//! exclusive and never written, so a `flock(1)` on the same file excludes with it. The file is
//! opened afresh for each check, to read, with `O_NOFOLLOW | O_NONBLOCK`, so another account's
//! file is enough and a link or a FIFO there does not hang the run. A missing file is made with
//! `create_new` and its mode is then set to 0644 on the open file, whatever the umask: under 027
//! or 077 a mode given to the open would leave a file no other account can open.
//!
//! The wait is counted in pauses, not read from a clock, and the pause is a seam
//! (`acquire`'s `pause`), so no test sleeps. The directory has no default: it is the
//! operator's, and one account's own would make two accounts each hold "the host's" group at
//! once, silently.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use swarmops_api::{CheckOut, ErrorCode, OpError};
use swarmops_store::utf8_path;

use super::{GROUP_LOCK_POLL, GROUP_LOCKS_DIR_ENV};
use crate::error;

/// The suffix of a group's lock file.
const LOCK_SUFFIX: &str = ".lock";

/// The mode a lock file is made with, set on the open file: readable by every account.
const LOCK_MODE: u32 = 0o644;

/// How many times a lock file that is made and opened by another run at the same moment is
/// looked for again before the open is given up.
const OPEN_TRIES: usize = 8;

/// The directory a caller named for the group locks: `flag` (`--group-locks`), made absolute;
/// else `var`, the value of [`GROUP_LOCKS_DIR_ENV`], as it is; none when neither is given.
/// Whether it is an absolute directory is judged by `preflight`, and only when a check names a
/// group: a host that sets the variable wrongly stops no check that names none.
pub fn named(flag: Option<&Path>, var: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(flag) = flag {
        let absolute = std::path::absolute(flag)
            .ok()
            .and_then(|path| utf8_path::from_path_buf(path).ok());
        return Some(absolute.unwrap_or_else(|| flag.to_owned()));
    }
    let var = var.filter(|var| !var.is_empty())?;
    Some(PathBuf::from(var.to_string_lossy().into_owned()))
}

/// What a run needs of the group locks before any check starts, when a `selected` check names a
/// group: `dir` is an absolute directory, else `E_INVALID_ARG` with `details.reason`
/// `group_locks_dir` and `details.group` the first group that needs it; and each group's lock
/// file can be opened (made, if it is missing) and is a regular file, else `E_IO` with
/// `details.path`. Nothing is asked when no check names a group.
pub(crate) fn preflight(dir: Option<&Path>, selected: &[CheckOut]) -> Result<(), OpError> {
    let mut groups: Vec<&str> = (selected.iter())
        .filter_map(|check| check.group.as_ref())
        .map(|group| group.name.as_str())
        .collect();
    let Some(first) = groups.first().copied() else {
        return Ok(());
    };
    let Some(dir) = dir.filter(|dir| dir.is_absolute() && dir.is_dir()) else {
        return Err(no_dir(dir, first));
    };
    groups.sort_unstable();
    groups.dedup();
    for name in groups {
        open(dir, name)?;
    }
    Ok(())
}

/// `E_INVALID_ARG` (`group_locks_dir`): the directory `dir` for the locks of the group `group` is
/// none, not absolute or not a directory.
fn no_dir(dir: Option<&Path>, group: &str) -> OpError {
    let what = match dir {
        None => "this host gives no directory for the locks of a check's group".to_owned(),
        Some(dir) if !dir.is_absolute() => {
            format!(
                "the directory {dir} for the locks of a check's group is not absolute",
                dir = dir.display()
            )
        }
        Some(dir) => {
            format!(
                "the directory {dir} for the locks of a check's group is no directory",
                dir = dir.display()
            )
        }
    };
    let mut error = error::error(
        ErrorCode::InvalidArg,
        error::one_line(format!("{what}: the check names the group {group}")),
    );
    error
        .details
        .insert("reason".to_owned(), "group_locks_dir".into());
    error.details.insert("group".to_owned(), group.into());
    error.with_hint(format!(
        "name the directory the host's group locks are in, an absolute one that exists: \
         --group-locks DIR, or {GROUP_LOCKS_DIR_ENV}=DIR"
    ))
}

/// The lock file of the group `name` in `dir`, opened to read, and made first if it is missing.
/// A link is not followed and a FIFO does not block the open; anything but a regular file is
/// `E_IO` with `details.path`, as is a file that cannot be opened or made.
pub(crate) fn open(dir: &Path, name: &str) -> Result<File, OpError> {
    let path = dir.join(format!("{name}{LOCK_SUFFIX}"));
    for _ in 0..OPEN_TRIES {
        match open_existing(&path) {
            Ok(Some(file)) => return Ok(file),
            Ok(None) => {}
            Err(e) => return Err(refused(&path, &e)),
        }
        match make(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(refused(&path, &Unusable::Os(e.kind()))),
        }
    }
    Err(refused(
        &path,
        &Unusable::Found("it keeps going missing as it is made"),
    ))
}

/// Why a lock file cannot be used.
enum Unusable {
    /// What was found there in place of a lock file, in words.
    Found(&'static str),
    /// The system refused the open, or the call after it, with an error of this kind.
    Os(io::ErrorKind),
}

impl From<io::Error> for Unusable {
    fn from(e: io::Error) -> Self {
        Self::Os(e.kind())
    }
}

/// The lock file at `path`, opened to read if it is a regular file: none when it is not there.
fn open_existing(path: &Path) -> Result<Option<File>, Unusable> {
    let opened = (OpenOptions::new().read(true))
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(Unusable::Found("it is a symbolic link"));
        }
        Err(e) => return Err(e.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(Unusable::Found("it is not a regular file"));
    }
    Ok(Some(file))
}

/// Makes the lock file at `path`: new, empty, its mode set to [`LOCK_MODE`] on the open file.
/// `AlreadyExists` when another run made it first.
fn make(path: &Path) -> io::Result<()> {
    let made = (OpenOptions::new().write(true).create_new(true)).open(path)?;
    made.set_permissions(std::fs::Permissions::from_mode(LOCK_MODE))
}

/// `E_IO` for the lock file `path`, which `e` kept from being opened or made.
fn refused(path: &Path, e: &Unusable) -> OpError {
    let why = match e {
        Unusable::Found(what) => (*what).to_owned(),
        Unusable::Os(kind) => kind.to_string(),
    };
    let mut error = error::error(
        ErrorCode::Io,
        error::one_line(format!(
            "the lock file {path} cannot be used: {why}",
            path = path.display()
        )),
    );
    error
        .details
        .insert("path".to_owned(), utf8_path::text(path).into());
    error
}

/// A group held: its lock file, locked. Dropping it unlocks, which lets the lock go at once
/// whoever else has the open file description (a process the check left behind) still open.
#[derive(Debug)]
pub(crate) struct Guard {
    /// The locked file.
    file: File,
}

impl Guard {
    /// The locked file, which a check's process inherits a duplicate of.
    pub(crate) fn file(&self) -> &File {
        &self.file
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// How the wait for a group ended.
#[derive(Debug)]
pub(crate) enum Taken {
    /// The group is held, after this many pauses.
    Held(Guard, u64),
    /// The bound was over and the group still held by another.
    TimedOut,
    /// The stop flag was set while the group was held by another.
    Stopped,
    /// The lock could not be tried: the file system refuses it.
    Failed(io::Error),
}

/// Takes the lock of `file`, waiting for it while another holds it: one `try_lock`, and while it
/// is taken a `pause` of [`GROUP_LOCK_POLL`] and another try, at most `wait_s * 4` pauses; the
/// stop flag `stop` is read before each pause, and a set one ends the wait as `Stopped`. The
/// bound is counted in pauses, so that a test that gives its own `pause` sleeps never.
pub(crate) fn acquire(
    file: File,
    wait_s: u64,
    stop: Option<&AtomicBool>,
    pause: &dyn Fn(Duration),
) -> Taken {
    let most = pauses_in(wait_s);
    let mut pauses = 0;
    loop {
        match file.try_lock() {
            Ok(()) => return Taken::Held(Guard { file }, pauses),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Taken::Failed(e),
        }
        if stop.is_some_and(|stop| stop.load(Ordering::SeqCst)) {
            return Taken::Stopped;
        }
        if pauses >= most {
            return Taken::TimedOut;
        }
        pause(GROUP_LOCK_POLL);
        pauses += 1;
    }
}

/// The pauses of [`GROUP_LOCK_POLL`] that make `wait_s` seconds.
fn pauses_in(wait_s: u64) -> u64 {
    let poll_ms = u64::try_from(GROUP_LOCK_POLL.as_millis())
        .unwrap_or(u64::MAX)
        .max(1);
    wait_s.saturating_mul(1_000) / poll_ms
}

#[cfg(test)]
mod tests;
