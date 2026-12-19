//! `meta/lock` under contention: a writer that gives up leaves no lock behind, the writers of
//! one process that give up queue one waiter between them, and 32 writers in one process take
//! turns through the kernel's flock queue without meeting `Busy`. And a lock file that is not a
//! regular file, which no writer opens.
//!
//! The basic acquire, timeout and release tests are in `journal.rs`. Every test here owns a
//! fresh store root (`tempfile::tempdir()`), so tests are independent and may run in any order
//! or in parallel. The two abandoned-waiter tests watch the kernel's own lock table,
//! `/proc/locks`, which lists the holder of each `flock` lock and every waiter blocked on it;
//! they and their helpers are Linux-only.

use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

use swarmops_store::{Layout, MetaLock, StoreError};
use swarmops_testkit::measure::percentile;
use swarmops_testkit::store::new_root;
use tempfile::TempDir;

/// A fresh store root with its `meta/` directory, and its layout; the directory lives as long
/// as the `TempDir`.
fn new_meta() -> (TempDir, Layout) {
    let (dir, layout) = new_root();
    fs::create_dir_all(layout.meta_dir()).expect("create meta/");
    (dir, layout)
}

/// The `flock` locks this process holds on `path`'s file, as `/proc/locks` lists them: how
/// many are held, and how many of its waiters are blocked on them (the `->` lines). A line
/// names its process and its file, as `<major>:<minor>:<inode>`; the inode and this process's
/// id pick the lines out (the device `stat` reports need not be the one the line shows, on
/// btrfs for one).
///
/// The kernel hands `/proc/locks` out a page per read and lets go of its lock table between
/// pages, so one reading of a busy table can skip or repeat lines; a count is taken only once
/// [`SETTLED_READS`] readings in a row agree on it.
#[cfg(target_os = "linux")]
fn flocks_on(path: &Path) -> (usize, usize) {
    let mut last = read_flocks(path);
    let mut agreeing = 1;
    while agreeing < SETTLED_READS {
        let now = read_flocks(path);
        agreeing = if now == last { agreeing + 1 } else { 1 };
        last = now;
    }
    last
}

/// How many readings of `/proc/locks` in a row must agree before [`flocks_on`] takes a count.
#[cfg(target_os = "linux")]
const SETTLED_READS: usize = 3;

/// One reading of `/proc/locks` for [`flocks_on`]: the held and waiting counts it lists.
#[cfg(target_os = "linux")]
fn read_flocks(path: &Path) -> (usize, usize) {
    let inode = fs::metadata(path)
        .expect("stat the lock file")
        .ino()
        .to_string();
    let pid = std::process::id().to_string();
    let table = fs::read_to_string("/proc/locks").expect("read /proc/locks");
    let (mut held, mut waiting) = (0, 0);
    for line in table.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (blocked, rest) = match fields.get(1) {
            Some(&"->") => (true, &fields[2..]),
            _ => (false, fields.get(1..).unwrap_or_default()),
        };
        let ours = rest.get(3) == Some(&pid.as_str())
            && rest
                .get(4)
                .is_some_and(|file| file.rsplit(':').next() == Some(inode.as_str()));
        if rest.first() == Some(&"FLOCK") && ours {
            if blocked {
                waiting += 1;
            } else {
                held += 1;
            }
        }
    }
    (held, waiting)
}

/// Waits up to 10 s until `flocks_on(path)` is `want`, and returns what it was last.
#[cfg(target_os = "linux")]
fn wait_for_flocks(path: &Path, want: (usize, usize)) -> (usize, usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let now = flocks_on(path);
        if now == want || Instant::now() >= deadline {
            return now;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn abandoned_waiter_releases_the_lock_it_acquires_late() {
    let (_root, layout) = new_meta();
    let lock_file = layout.meta_lock();
    let held = MetaLock::acquire(&layout, Duration::ZERO).unwrap();
    assert_eq!(
        wait_for_flocks(&lock_file, (1, 0)),
        (1, 0),
        "one holder, nobody waiting"
    );

    let started = Instant::now();
    let got = MetaLock::acquire(&layout, Duration::from_millis(100));
    let waited = started.elapsed();
    assert!(matches!(got, Err(StoreError::Busy)), "{got:?}");
    assert!(
        waited >= Duration::from_millis(100),
        "gave up after {waited:?}"
    );
    // The writer gave up, but its wait goes on in the kernel's queue: a blocked flock cannot be
    // called off.
    assert_eq!(
        wait_for_flocks(&lock_file, (1, 1)),
        (1, 1),
        "the abandoned waiter is still queued behind the holder"
    );

    // Once the holder lets go, the abandoned waiter gets the lock, finds that nobody wants it
    // any more, and lets it go at once: no lock is left, and no waiter.
    drop(held);
    assert_eq!(
        wait_for_flocks(&lock_file, (0, 0)),
        (0, 0),
        "the abandoned waiter kept the lock it got"
    );
    let again = MetaLock::acquire(&layout, Duration::ZERO);
    assert!(again.is_ok(), "the lock is free again: {again:?}");
}

/// Ten writers that give up, one after the other, while the lock is held queue one waiter in the
/// kernel between them: the process has a single helper thread for the lock file, which all ten
/// waits use and none of them adds to. That helper can still be on its way into `flock` when the
/// last writer gives up, so the first count is waited for; the second is read once it is there,
/// and a second waiter would show in either.
#[cfg(target_os = "linux")]
#[test]
fn ten_abandoned_waits_queue_one_waiter() {
    let (_root, layout) = new_meta();
    let lock_file = layout.meta_lock();
    let held = MetaLock::acquire(&layout, Duration::ZERO).unwrap();
    for wait in 0..10 {
        let got = MetaLock::acquire(&layout, Duration::from_millis(1));
        assert!(matches!(got, Err(StoreError::Busy)), "wait {wait}: {got:?}");
    }
    assert_eq!(
        wait_for_flocks(&lock_file, (1, 1)),
        (1, 1),
        "one holder, and one waiter for the ten waits"
    );
    assert_eq!(
        flocks_on(&lock_file),
        (1, 1),
        "a second waiter joined the queue"
    );

    // The holder lets go: the one waiter takes the lock nobody claims and lets it go at once.
    drop(held);
    assert_eq!(
        wait_for_flocks(&lock_file, (0, 0)),
        (0, 0),
        "the waiter kept the lock it got"
    );
}

/// What [`MetaLock::acquire`] returned within `deadline`, run on a thread of its own so that an
/// acquire that blocks fails a test instead of hanging it: `None` if it had not returned by then
/// (its thread is left where it blocked).
fn acquire_within(layout: &Layout, deadline: Duration) -> Option<Result<MetaLock, StoreError>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let layout = layout.clone();
    thread::spawn(move || {
        let _ = tx.send(MetaLock::acquire(&layout, Duration::from_secs(10)));
    });
    rx.recv_timeout(deadline).ok()
}

/// A `meta/lock` that is not a regular file is refused before it is opened, at once, as every
/// store file is: a FIFO (whose open for writing waits for a reader, so that every writer would
/// wait with it), a symlink whatever it points at (a regular file or a device outside the store,
/// a path that does not exist), a socket and a directory. The refusal names `meta/lock` relative
/// to the store's root; no symlink is followed, so nothing outside the store is opened or made.
/// Once the file is removed, the next acquire makes a regular one. Each acquire runs on a thread
/// with a deadline, so that one that blocks fails the test instead of hanging it; every case
/// runs before the test fails, so that its message says what each one did.
#[test]
fn a_lock_file_that_is_not_a_regular_file_is_refused_before_it_is_opened() {
    use std::io;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;
    use swarmops_process::Command;

    use swarmops_store::FileOp;

    let (_root, layout) = new_meta();
    let lock = layout.meta_lock();
    let outside = tempfile::tempdir().expect("create a directory outside the store");
    let regular = outside.path().join("regular");
    fs::write(&regular, b"not the lock").expect("write a file outside the store");
    let nowhere = outside.path().join("nowhere");
    let mkfifo = || {
        let made = Command::new("mkfifo").arg(&lock).status();
        assert!(made.expect("run mkfifo").success(), "mkfifo");
    };
    let cases: [(&str, &dyn Fn()); 6] = [
        ("a FIFO", &mkfifo),
        ("a symlink to a regular file", &|| {
            symlink(&regular, &lock).unwrap();
        }),
        ("a symlink to a path that does not exist", &|| {
            symlink(&nowhere, &lock).unwrap();
        }),
        ("a symlink to a device", &|| {
            symlink("/dev/null", &lock).unwrap();
        }),
        ("a socket", &|| drop(UnixListener::bind(&lock).unwrap())),
        ("a directory", &|| fs::create_dir(&lock).unwrap()),
    ];
    let mut wrong = Vec::new();
    for (what, make) in cases {
        make();
        match acquire_within(&layout, Duration::from_secs(5)) {
            Some(Err(StoreError::Io(failure)))
                if failure.op == FileOp::Open
                    && failure
                        .file
                        .as_ref()
                        .map(|file| swarmops_store::utf8_path::text(file))
                        == Some("meta/lock")
                    && failure.kind() == io::ErrorKind::InvalidData
                    && failure.to_string() == "open meta/lock: lock is not a regular file" => {}
            Some(other) => wrong.push(format!("{what}: {other:?}")),
            None => wrong.push(format!("{what}: still blocked after 5 s")),
        }
        if fs::exists(&nowhere).unwrap() {
            wrong.push(format!(
                "{what}: the symlink was followed, and its target made"
            ));
            fs::remove_file(&nowhere).unwrap();
        }
        assert_eq!(fs::read(&regular).unwrap(), b"not the lock", "{what}");
        if fs::symlink_metadata(&lock).unwrap().is_dir() {
            fs::remove_dir(&lock).unwrap();
        } else {
            fs::remove_file(&lock).unwrap();
        }
        // Removed, it is made again, as a regular file.
        match acquire_within(&layout, Duration::from_secs(5)) {
            Some(Ok(held)) => drop(held),
            other => wrong.push(format!("{what}, then removed: {other:?}")),
        }
        assert!(fs::symlink_metadata(&lock).unwrap().is_file(), "{what}");
        fs::remove_file(&lock).unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What one of [`thirty_two_threads_take_turns_without_busy`]'s threads saw: the wait of each of
/// its turns, and how many times the lock timed out (it then asks again).
struct Turns {
    waits: Vec<Duration>,
    busy: u64,
}

#[test]
fn thirty_two_threads_take_turns_without_busy() {
    const THREADS: usize = 32;
    const TURNS: usize = 16;
    /// How long a turn holds the lock: a little less than a transaction's two journal fsyncs.
    const HOLD: Duration = Duration::from_millis(2);
    let (_root, layout) = new_meta();
    let start = Barrier::new(THREADS);
    let turns: Vec<Turns> = thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let mut turns = Turns {
                        waits: Vec::with_capacity(TURNS),
                        busy: 0,
                    };
                    for _ in 0..TURNS {
                        // Back to back, as a writer that loops: the default 10 s timeout, and
                        // a `Busy` counted and asked again.
                        let asked = Instant::now();
                        let lock = loop {
                            match MetaLock::acquire(&layout, Duration::from_secs(10)) {
                                Ok(lock) => break lock,
                                Err(StoreError::Busy) => turns.busy += 1,
                                Err(e) => panic!("acquire: {e}"),
                            }
                        };
                        turns.waits.push(asked.elapsed());
                        thread::sleep(HOLD);
                        drop(lock);
                    }
                    turns
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });

    let busy: u64 = turns.iter().map(|t| t.busy).sum();
    let mut waits: Vec<Duration> = turns.iter().flat_map(|t| t.waits.clone()).collect();
    waits.sort_unstable();
    let worst = turns
        .iter()
        .map(|t| t.waits.iter().max().copied().unwrap_or_default())
        .max()
        .unwrap_or_default();
    println!(
        "{THREADS} threads x {TURNS} turns of {HOLD:?}: lock wait p50 {:?} p99 {:?} max {worst:?}, \
         Busy {busy}",
        percentile(&waits, 50),
        percentile(&waits, 99),
    );
    assert_eq!(waits.len(), THREADS * TURNS);
    assert_eq!(
        busy, 0,
        "no turn waited out the 10 s timeout (max wait {worst:?})"
    );
}
