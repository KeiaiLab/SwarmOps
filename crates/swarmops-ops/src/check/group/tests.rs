//! The lock of a check's group: opened, waited for in pauses, held, and let go.
//!
//! No test asserts a time: the pause is a seam the tests count and use to change what the wait
//! sees.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use swarmops_api::{CheckGroupOut, CheckGroupScope, ErrorCode};
use swarmops_store::utf8_path;

use super::*;

/// A directory for the locks, and its path.
fn locks() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = utf8_path::from_path_buf(std::fs::canonicalize(tmp.path()).unwrap()).unwrap();
    (tmp, dir)
}

/// The lock of group `name` in `dir`, opened.
#[track_caller]
fn opened(dir: &Path, name: &str) -> File {
    open(dir, name).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

/// Whether a lock on `file` is held by someone else: its `try_lock` would block.
fn is_taken(file: &File) -> bool {
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// A free group is taken at once, with no pause; a second open of the same file finds it held,
/// and free again once the guard is dropped.
#[test]
fn a_free_group_is_held_at_once() {
    let (_tmp, dir) = locks();
    let calls = Cell::new(0_u32);
    let pause = |_: Duration| calls.set(calls.get() + 1);
    let taken = acquire(opened(&dir, "heavy"), 60, None, &pause);
    let Taken::Held(guard, pauses) = taken else {
        panic!("{taken:?}");
    };
    assert_eq!((pauses, calls.get()), (0, 0));
    assert!(is_taken(&opened(&dir, "heavy")));
    drop(guard);
    let fresh = opened(&dir, "heavy");
    assert!(fresh.try_lock().is_ok(), "free after the guard");
}

/// A group held by someone else is tried again after each pause: the seam lets the holder go at
/// its third call, and the wait ends there with 3 pauses counted.
#[test]
fn a_held_group_is_waited_for_in_pauses() {
    let (_tmp, dir) = locks();
    let holder = opened(&dir, "heavy");
    holder.try_lock().unwrap();
    let calls = Cell::new(0_u32);
    let pause = |_: Duration| {
        calls.set(calls.get() + 1);
        if calls.get() == 3 {
            holder.unlock().unwrap();
        }
    };
    let taken = acquire(opened(&dir, "heavy"), 60, None, &pause);
    let Taken::Held(_guard, pauses) = taken else {
        panic!("{taken:?}");
    };
    assert_eq!((pauses, calls.get()), (3, 3));
}

/// The bound is counted in pauses: `wait_s` seconds are `wait_s * 4` pauses of 250 ms, and the
/// wait that used them all is `TimedOut`; 0 seconds is one try and no pause.
#[test]
fn a_group_that_stays_held_times_out() {
    let (_tmp, dir) = locks();
    let holder = opened(&dir, "heavy");
    holder.try_lock().unwrap();
    assert_eq!(GROUP_LOCK_POLL, Duration::from_millis(250));
    let calls = Cell::new(0_u32);
    let pause = |waited: Duration| {
        assert_eq!(waited, GROUP_LOCK_POLL);
        calls.set(calls.get() + 1);
    };
    let taken = acquire(opened(&dir, "heavy"), 2, None, &pause);
    assert!(matches!(taken, Taken::TimedOut), "{taken:?}");
    assert_eq!(calls.get(), 8);

    calls.set(0);
    let taken = acquire(opened(&dir, "heavy"), 0, None, &pause);
    assert!(matches!(taken, Taken::TimedOut), "{taken:?}");
    assert_eq!(calls.get(), 0);
}

/// A stop flag that is set ends the wait before the next pause, whatever is left of the bound.
#[test]
fn a_stop_ends_the_wait() {
    let (_tmp, dir) = locks();
    let holder = opened(&dir, "heavy");
    holder.try_lock().unwrap();
    let stop = AtomicBool::new(false);
    let calls = Cell::new(0_u32);
    let pause = |_: Duration| {
        calls.set(calls.get() + 1);
        stop.store(true, Ordering::SeqCst);
    };
    let taken = acquire(opened(&dir, "heavy"), 3_600, Some(&stop), &pause);
    assert!(matches!(taken, Taken::Stopped), "{taken:?}");
    assert_eq!(calls.get(), 1);

    // Set before the wait starts: the lock is tried once, and not waited for.
    calls.set(0);
    let taken = acquire(opened(&dir, "heavy"), 3_600, Some(&stop), &pause);
    assert!(matches!(taken, Taken::Stopped), "{taken:?}");
    assert_eq!(calls.get(), 0);

    // A free group is taken whatever the flag says: the loop checks it before the next check.
    holder.unlock().unwrap();
    let taken = acquire(opened(&dir, "heavy"), 3_600, Some(&stop), &pause);
    assert!(matches!(taken, Taken::Held(_, 0)), "{taken:?}");
}

/// Anything but a regular file at `<name>.lock` is `E_IO` naming the path: a directory, a link
/// (nothing is opened through it) and a FIFO (which does not block the open).
#[test]
fn a_lock_file_that_is_no_file_is_refused() {
    let (_tmp, dir) = locks();
    let refused = |name: &str| {
        let error = open(&dir, name).unwrap_err();
        assert_eq!(error.code, ErrorCode::Io.as_str(), "{error:?}");
        assert_eq!(
            error.details["path"],
            utf8_path::text(&dir.join(format!("{name}.lock"))),
            "{error:?}"
        );
    };

    std::fs::create_dir(dir.join("dir.lock")).unwrap();
    refused("dir");

    let target = dir.join("target");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, dir.join("link.lock")).unwrap();
    refused("link");
    assert!(
        std::fs::symlink_metadata(&target).unwrap().is_file() && target.exists(),
        "the link's target is untouched"
    );

    // A dangling link is no free name: nothing is made at its target.
    let missing = dir.join("missing");
    std::os::unix::fs::symlink(&missing, dir.join("dangling.lock")).unwrap();
    refused("dangling");
    assert!(!missing.exists());

    let fifo = dir.join("fifo.lock");
    let made = swarmops_process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success(), "mkfifo");
    refused("fifo");
}

/// A missing lock file is made, read by every account whatever the umask of the maker: mode
/// 0644, set on the open file. A file that is there is opened as it is, its mode left.
#[test]
fn a_missing_lock_file_is_made_open_to_other_accounts() {
    let (_tmp, dir) = locks();
    let first = opened(&dir, "heavy");
    let path = dir.join("heavy.lock");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o644);
    assert_eq!(first.metadata().unwrap().len(), 0, "never written");

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o664)).unwrap();
    let _again = opened(&dir, "heavy");
    assert_eq!(mode(&path), 0o664);
}

/// The guard lets the lock go by unlocking it, so that a descriptor a left-behind process still
/// holds (stood for here by a duplicate that shares the open file description) does not keep it.
#[test]
fn dropping_the_guard_unlocks_though_a_duplicate_stays_open() {
    let (_tmp, dir) = locks();
    let taken = acquire(opened(&dir, "heavy"), 0, None, &|_| {});
    let Taken::Held(guard, _) = taken else {
        panic!("{taken:?}");
    };
    let inherited = rustix::io::dup(guard.file()).unwrap();
    assert!(is_taken(&opened(&dir, "heavy")));
    drop(guard);
    let fresh = opened(&dir, "heavy");
    assert!(
        fresh.try_lock().is_ok(),
        "free though the duplicate is open"
    );
    drop(inherited);
}

/// The groups' directory is checked before a check starts, and only when a check names a group:
/// none, a relative one or one that is no directory is `E_INVALID_ARG` (`group_locks_dir`,
/// `details.group` the first group); a lock file that is no file is `E_IO`; the files are made.
#[test]
fn the_preflight_refuses_a_directory_that_is_none_and_makes_the_lock_files() {
    let (_tmp, dir) = locks();
    let group = |name: &str| CheckGroupOut::new(name, CheckGroupScope::Host, 900);
    let check = |name: &str, group: Option<CheckGroupOut>| {
        let mut out = CheckOut::new(name, vec!["x".to_owned()], ".", 900, "ab");
        out.group = group;
        out
    };
    let with = [
        check("a", None),
        check("b", Some(group("zeta"))),
        check("c", Some(group("alpha"))),
        check("d", Some(group("zeta"))),
    ];
    let reason = |error: &OpError| (error.code.clone(), error.details["reason"].clone());
    let invalid = (
        ErrorCode::InvalidArg.as_str().to_owned(),
        "group_locks_dir".into(),
    );

    // None named, relative, or no directory: refused with the first group, a hint naming both.
    for given in [None, Some(PathBuf::from("rel")), Some(dir.join("nothing"))] {
        let error = preflight(given.as_deref(), &with).unwrap_err();
        assert_eq!(reason(&error), invalid, "{error:?}");
        assert_eq!(error.details["group"], "zeta", "{error:?}");
        let hint = error.hint.unwrap();
        assert!(
            hint.contains("--group-locks") && hint.contains(GROUP_LOCKS_DIR_ENV),
            "{hint}"
        );
    }
    assert!(!dir.join("zeta.lock").exists(), "nothing made when refused");

    // A file where the directory should be is no directory.
    std::fs::write(dir.join("file"), "").unwrap();
    let error = preflight(Some(&dir.join("file")), &with).unwrap_err();
    assert_eq!(reason(&error), invalid);

    // No check names a group: nothing is asked of the directory.
    preflight(None, &with[..1]).unwrap();

    // The directory, the lock files made, once for a group two checks name.
    preflight(Some(&dir), &with).unwrap();
    assert!(dir.join("zeta.lock").is_file() && dir.join("alpha.lock").is_file());

    // A lock that is no file: E_IO naming it.
    std::fs::create_dir(dir.join("odd.lock")).unwrap();
    let odd = [check("e", Some(group("odd")))];
    let error = preflight(Some(&dir), &odd).unwrap_err();
    assert_eq!(error.code, ErrorCode::Io.as_str(), "{error:?}");
    assert_eq!(
        error.details["path"],
        utf8_path::text(&dir.join("odd.lock"))
    );
}

/// The directory a caller names: the flag, made absolute; else the variable, as it is (a
/// relative one is refused when a check needs it, not here); none when neither is given.
#[test]
fn the_flag_wins_over_the_variable() {
    use std::ffi::OsStr;
    assert_eq!(named(None, None), None);
    assert_eq!(
        named(None, Some(OsStr::new("/data/locks"))),
        Some(PathBuf::from("/data/locks"))
    );
    assert_eq!(
        named(Some(Path::new("/a")), Some(OsStr::new("/b"))),
        Some(PathBuf::from("/a"))
    );
    assert_eq!(
        named(None, Some(OsStr::new("rel"))),
        Some(PathBuf::from("rel"))
    );
    let flag = named(Some(Path::new("rel")), None).unwrap();
    assert!(
        flag.is_absolute() && flag.ends_with("rel"),
        "{flag}",
        flag = flag.display()
    );
}
