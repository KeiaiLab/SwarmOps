//! The literal SIGKILL test (the M6 design, §9 crash tests): the binary commits on a store in a
//! temp dir on the real disk, and a real `kill -9` (`std::process::Child::kill`) ends it at a
//! random point. `crash.rs` aborts a run at a chosen filesystem call; this test picks no call,
//! only a moment, so it also covers what no hook marks (process start, parsing, output).
//!
//! ```text
//!   spawn `commit --advance main` ──┐
//!   wait a seeded delay < window    │  window: how long the last whole commit took here
//!   SIGKILL (testkit deadline) ─────┘
//!   verify --deep clean · every commit whose envelope was read is in `log` · next commit ok,
//!   timed: the next window
//! ```
//!
//! A kill counts wherever it hits, before the run wrote anything included.
//!
//! The land variant (the M15 design §6) kills `land --key` instead and runs the same land again
//! with the same key: the key lands its change exactly once, whatever moment the kill hit.
//!
//! The revert variant (the M18 design §4.3) kills `revert --key` of a change just made on main
//! and runs it again: the change is taken back exactly once, whatever moment the kill hit.
//!
//! The group variant (the M18 design §6.3) kills `land-group` of two changes and runs it again:
//! main holds each group's whole chain, never part of one, whatever moment the kill hit.
//!
//! The ref variant (the M16 design §2) kills `ref set` and `op undo` on `release/1`: after each
//! kill the ref names its old or its new target, the op log holds every operation once and in
//! order, and the same operation run again is recorded once.
//!
//! The batch variant (the M18 D2 design §5.1) lands eight changes at once, queued behind the
//! lock and then batched, and kills one of the eight landers, leader or waiter, at a random
//! moment of the batch; every key lands once after the lands run again. A round after three in
//! a row whose victim ended before its delay kills its victim while it is still queued, so the
//! kills come within their rounds however the host's load times the rounds.
//!
//! Two reader processes run beside every loop ([`Readers`]): `ref list`, then `show` and `cat`
//! of what each ref names. What a ref they read reaches is never missing (`E_REV_NOT_FOUND`,
//! `E_PATH_NOT_FOUND`, `E_STORE_CORRUPT`); the documented `E_IO` after a cut is counted apart.
//! `E_BUSY` is allowed too: a reader whose snapshot gave up on the writers landing beside it is
//! told to retry and has read nothing, so it counts as neither a read nor a violation. A loop's
//! readers must have read something all the same ([`assert_tally_clean`]).
//!
//! The oracles have checks of their own at the end of this file: each is given a store or a
//! result that breaks its rule, and must fail.
//!
//! Each test owns its temp dir; the tests share nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::{ExitStatus, Output};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;
use swarmops_core::ObjectId;
use swarmops_store::{DEFAULT_INIT_FORMAT, LEAD_WAIT_ENV, MetaLock, StoreFormat};
use swarmops_testkit::child::{Child, SIGKILL};
use swarmops_testkit::per_format;
use swarmops_testkit::ws::Rng;

use crate::support::{Run, Store, agent, swarmops};

/// The kills the fast variant makes per format (`just check`).
const FAST_KILLS: usize = 10;

/// The kills the slow variant makes per format.
const SLOW_KILLS: usize = 500;

/// How many runs per kill a test may spend: a run that ends before its delay is no kill.
const RUNS_PER_KILL: usize = 4;

/// The seed of every test's delays; a failure prints it with the run's index.
const SEED: u64 = 0x5167_4b11;

/// The ref every commit advances.
const MAIN: &str = "main";

/// The ref the land test's last step lands onto.
const RELEASE: &str = "release/1";

/// How many reader processes run beside every kill loop.
const READERS: usize = 2;

/// How many violations a [`Tally`] keeps the message of.
const KEPT: usize = 5;

/// What readers counted, over all their passes.
#[derive(Debug, Default)]
struct Tally {
    /// Reads that succeeded.
    reads: usize,
    /// Reads that met the documented `E_IO` after a writer's cut (storage spec §3).
    io_after_cut: usize,
    /// Reads whose snapshot gave up on writers landing meanwhile (`E_BUSY`, retryable): neither
    /// a read nor a violation.
    busy: usize,
    /// Reads that failed otherwise: what a ref reached was missing, or any other error.
    violations: usize,
    /// The first [`KEPT`] violations.
    seen: Vec<String>,
}

impl Tally {
    /// Adds `other`'s counts to these.
    fn add(&mut self, other: Tally) {
        self.reads += other.reads;
        self.io_after_cut += other.io_after_cut;
        self.busy += other.busy;
        self.violations += other.violations;
        let room = KEPT.saturating_sub(self.seen.len());
        self.seen.extend(other.seen.into_iter().take(room));
    }

    /// Counts `run`; the result of a read that succeeded.
    fn judge(&mut self, run: &Run) -> Option<Value> {
        // 1. A read that succeeded.
        let envelope: Option<Value> = serde_json::from_str(run.stdout.trim()).ok();
        if run.status.success()
            && let Some(mut envelope) = envelope
        {
            self.reads += 1;
            return Some(envelope["result"].take());
        }

        // 2. The allowed failures, then every other one.
        let code = envelope.as_ref().and_then(|e| e["error"]["code"].as_str());
        match code {
            Some("E_IO") => self.io_after_cut += 1,
            Some("E_BUSY") => self.busy += 1,
            _ => {
                self.violations += 1;
                if self.seen.len() < KEPT {
                    self.seen.push(run.to_string());
                }
            }
        }
        None
    }
}

/// Reader processes beside a kill loop, until [`Readers::stop`].
struct Readers {
    /// Set to end the readers' loops.
    done: Arc<AtomicBool>,
    /// The reader threads, each spawning its reads one at a time.
    threads: Vec<JoinHandle<Tally>>,
}

impl Readers {
    /// Starts [`READERS`] readers on `store`, each making passes ([`Readers::pass`]) until
    /// stopped, one pass at least.
    fn start(store: &Store) -> Readers {
        let done = Arc::new(AtomicBool::new(false));
        let threads = (0..READERS)
            .map(|_| {
                let (path, done) = (store.path().to_owned(), Arc::clone(&done));
                thread::spawn(move || {
                    let mut tally = Tally::default();
                    loop {
                        tally.add(Readers::pass(&path));
                        if done.load(Ordering::Relaxed) {
                            return tally;
                        }
                    }
                })
            })
            .collect();
        Readers { done, threads }
    }

    /// One pass over the store at `path`: `ref list`, then `show` of each target it read and
    /// `cat` of the first file that changeset puts.
    fn pass(path: &str) -> Tally {
        let mut tally = Tally::default();
        let read = |args: &[&str]| crate::support::run(&[&["--repo", path], args].concat(), &[]);

        // 1. The refs; a ref read as absent is no read of it.
        let Some(listed) = tally.judge(&read(&["ref", "list"])) else {
            return tally;
        };
        let refs = listed["refs"].as_array().cloned().unwrap_or_default();
        let targets: BTreeSet<String> = (refs.iter())
            .filter_map(|entry| entry["target"].as_str().map(str::to_owned))
            .collect();

        // 2. What each target reaches: the changeset, and a file it puts.
        for target in &targets {
            let Some(shown) = tally.judge(&read(&["show", target])) else {
                continue;
            };
            let changes = shown["changes"].as_array().cloned().unwrap_or_default();
            let put = (changes.iter())
                .find(|change| change["op"] == "put")
                .and_then(|change| change["path"].as_str());
            if let Some(file) = put {
                tally.judge(&read(&["cat", &format!("{target}:{file}")]));
            }
        }
        tally
    }

    /// Ends the readers after their current pass; what they counted.
    fn stop(mut self) -> Tally {
        self.done.store(true, Ordering::Relaxed);
        let mut tally = Tally::default();
        for thread in std::mem::take(&mut self.threads) {
            let counted = thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            tally.add(counted);
        }
        tally
    }
}

impl Drop for Readers {
    /// A test that failed before [`Readers::stop`] still ends and reaps its readers.
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        for thread in std::mem::take(&mut self.threads) {
            let _ = thread.join();
        }
    }
}

/// Asserts that `tally` holds no violation and at least one read; `what` names the loop.
///
/// `E_BUSY` and `E_IO` after a cut are allowed in any number: neither says anything of what the
/// store holds. Readers that met nothing else checked nothing, so one read must have succeeded.
#[track_caller]
fn assert_tally_clean(tally: &Tally, what: &str) {
    assert_eq!(tally.violations, 0, "{what}: {:#?}", tally.seen);
    assert!(
        tally.reads > 0,
        "{what}: the readers read nothing: {tally:?}"
    );
}

/// Stops `readers` and asserts what they counted ([`assert_tally_clean`]); `what` names the loop.
fn assert_read_clean(readers: Readers, what: &str) {
    let tally = readers.stop();
    println!("{what}: readers {tally:?}");
    assert_tally_clean(&tally, what);
}

/// How one killed run ended.
enum Ended {
    /// SIGKILL hit it; its envelope was read if it printed one whole.
    Killed(Option<String>),
    /// It exited before the delay, with this changeset.
    Exited(String),
}

/// The changeset of `stdout` if it holds one whole, successful envelope.
fn committed(stdout: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(stdout).ok()?;
    if !text.ends_with('\n') {
        return None;
    }

    let envelope: Value = serde_json::from_str(text).ok()?;
    assert_eq!(envelope["ok"], true, "a commit's envelope: {text}");
    let id = envelope["result"]["changeset"].as_str();
    Some(id.expect("a changeset id").to_owned())
}

/// The arguments of the `n`-th commit on `store`: one new file, `main` advanced.
fn commit_args(store: &Store, n: usize) -> Vec<String> {
    let name = format!("kill-{n}");
    let changes = store.changes(&name, &format!("{name}.txt"), &format!("{n}\n"));
    let args = [
        "commit",
        "-m",
        &name,
        "--changes",
        &changes,
        "--advance",
        MAIN,
    ];
    store.args(&agent(0), &args)
}

/// Runs the `n`-th commit and SIGKILLs it `delay` after its spawn, unless it ended before.
fn kill_after(store: &Store, n: usize, delay: Duration) -> Ended {
    let mut child = Child::spawn(&mut swarmops(&commit_args(store, n), &[]));
    let (output, _) = child.finish(Instant::now() + delay);
    let Output { status, stdout, .. } = &output;

    // 1. A signal ends only a killed run; the kill may land after the envelope was printed.
    if status.signal() == Some(SIGKILL) {
        return Ended::Killed(committed(stdout));
    }

    // 2. A run that beat its delay must have committed.
    assert!(
        status.success(),
        "run {n} ended {status} unkilled: {output:?}"
    );
    let id = committed(stdout).unwrap_or_else(|| panic!("run {n}: no envelope: {output:?}"));
    Ended::Exited(id)
}

/// How many commits `main` gains between two looks of the commit test at most: the commit that
/// ended the round before, and the killed run's.
const NEW_PER_LOOK: usize = 2;

/// `main`'s log as the commit test has read it so far. Each look reads on from the head of the
/// look before, so a test of `n` kills reads `O(n)` entries, not the whole log after each kill.
struct MainLog {
    /// Every id read so far.
    ids: BTreeSet<String>,
    /// The newest of them: where the next look must arrive.
    head: String,
}

impl MainLog {
    /// The log of a `main` that holds `first` alone.
    fn from(first: String) -> MainLog {
        MainLog {
            ids: BTreeSet::from([first.clone()]),
            head: first,
        }
    }

    /// Looks at `main`: its newest [`NEW_PER_LOOK`] + 1 entries, which must reach the head of
    /// the look before, since a store never takes a commit back. What `main` gained, newest
    /// first; `what` says when.
    #[track_caller]
    fn follow(&mut self, store: &Store, what: &str) -> Vec<String> {
        // 1. The newest entries.
        let limit = (NEW_PER_LOOK + 1).to_string();
        let log = store.read(&["log", MAIN, "-n", &limit]).ok();
        let entries = log["entries"].as_array().expect("log entries");
        let newest: Vec<String> = (entries.iter())
            .map(|entry| entry["id"].as_str().expect("an id").to_owned())
            .collect();

        // 2. They reach the last head; those above it are new, each seen for the first time.
        let reached = newest.iter().position(|id| *id == self.head);
        let Some(reached) = reached else {
            panic!("{what}: main's log left {}: {newest:?}", self.head);
        };
        let gained = newest[..reached].to_vec();
        for id in &gained {
            assert!(self.ids.insert(id.clone()), "{what}: {id} in the log twice");
        }
        if let Some(head) = gained.first() {
            self.head.clone_from(head);
        }
        gained
    }
}

/// How many of `gained`, the commits `main` gained in a round, no envelope in `reported` named:
/// the killed run's commit, made and never acknowledged. Every reported commit must be among
/// those gained; `what` says when.
#[track_caller]
fn unacknowledged(gained: &[String], reported: &[String], what: &str) -> usize {
    let lost: Vec<&String> = (reported.iter())
        .filter(|id| !gained.contains(id))
        .collect();
    assert!(lost.is_empty(), "{what}: reported, not in log: {lost:?}");
    gained.len() - reported.len()
}

/// The ids `log` lists from `main`, all of them.
fn logged(store: &Store, at_least: usize) -> BTreeSet<String> {
    let limit = (at_least + 1).to_string();
    let log = store.read(&["log", MAIN, "-n", &limit]).ok();
    let entries = log["entries"].as_array().expect("log entries");
    assert!(log.get("cursor").is_none(), "one page holds the log: {log}");
    entries
        .iter()
        .map(|entry| entry["id"].as_str().expect("an id").to_owned())
        .collect()
}

/// Commits on `main` to its end: the changeset, and the commit's wall time in microseconds, the
/// window of the next kill's delay.
fn commit(store: &Store, n: usize) -> (String, u64) {
    let args = commit_args(store, n);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let start = Instant::now();
    let result = crate::support::run(&args, &[]).ok();
    let window = u64::try_from(start.elapsed().as_micros()).expect("a short commit");
    let id = result["changeset"].as_str().expect("a changeset id");
    (id.to_owned(), window)
}

/// `kills` SIGKILLs of `commit --advance` on a store of `format`, each followed by the checks.
///
/// The log is read on from the look before ([`MainLog`]), and whole once at the end. A killed
/// run whose commit `main` holds though no envelope was read is counted and printed: committed,
/// never acknowledged.
fn kill_commits(format: StoreFormat, kills: usize) {
    let store = Store::init_as(format);
    let mut rng = Rng::new(SEED ^ u64::from(format.version()));

    // 1. The window: one whole commit's wall time here, so most delays land inside a run. Each
    //    round's last commit times it again, so it follows the host's load as it rises or falls.
    let (first, mut window) = commit(&store, 0);
    let mut log = MainLog::from(first);
    let mut reported: Vec<String> = Vec::new();
    let readers = Readers::start(&store);

    let mut killed = 0;
    let mut silent = 0;
    let mut runs = 0;
    while killed < kills {
        runs += 1;
        assert!(
            runs <= kills * RUNS_PER_KILL,
            "{killed} kills in {runs} runs"
        );
        let n = 2 * runs;
        let delay = Duration::from_micros(rng.next_u64() % window);
        let what = format!("{format:?} seed {SEED:#x} run {runs} delay {delay:?}");

        // 2. Kill a commit; keep the id of every envelope read.
        match kill_after(&store, n - 1, delay) {
            Ended::Killed(id) => {
                killed += 1;
                reported.extend(id);
            }
            Ended::Exited(id) => reported.push(id),
        }

        // 3. The store verifies clean; what main gained since the last look holds every commit
        //    an envelope reported since.
        store.assert_clean(&what);
        let gained = log.follow(&store, &what);
        silent += unacknowledged(&gained, &reported, &what);

        // 4. The next commit succeeds; its wall time is the next window.
        let (id, took) = commit(&store, n);
        reported = vec![id];
        window = took;
    }

    // 5. The last commit is on main too, and the whole log is what the looks read.
    let gained = log.follow(&store, "the last look");
    assert_eq!(gained, reported, "the last commit is main's head");
    let whole = logged(&store, log.ids.len());
    assert_eq!(whole, log.ids, "the whole log is what the looks read");

    println!(
        "{format:?}: {killed} kills in {runs} runs, {silent} committed unacknowledged, \
         last window {window} us"
    );
    assert_read_clean(readers, &format!("{format:?} commits"));
    store.assert_clean("after the last commit");
}

per_format! {
    /// The fast variant: [`FAST_KILLS`] kills per format.
    fn sigkill_mid_commit_keeps_the_store(format) {
        kill_commits(format, FAST_KILLS);
    }
}

per_format! {
    /// The slow variant: [`SLOW_KILLS`] kills per format.
    #[ignore = "slow, ~600 s: 500 kills per format, each with verify --deep and log; \
                218-310 s idle, 577-599 s in a loaded check-slow"]
    fn sigkill_mid_commit_500_times(format) {
        kill_commits(format, SLOW_KILLS);
    }
}

/// The kills the fast land variant makes per format (`just check`).
const FAST_LAND_KILLS: usize = 8;

/// The kills the slow land variant makes per format.
const SLOW_LAND_KILLS: usize = 200;

/// The seed of the land test's delays, apart from the commit test's.
const LAND_SEED: u64 = 0x1a4d_5167;

/// How many lands per kill the land test may spend. A land that ends before its delay is no kill,
/// and shrinks the window the delays are drawn from ([`WINDOW_SHRINK`]), so a loaded host that
/// slows the lands after the first still ends in the kills asked for.
const LAND_RUNS_PER_KILL: usize = 16;

/// A land that ended before its delay cuts the window by this fraction (1 in 8).
const WINDOW_SHRINK: u64 = 8;

/// The entries `log` is asked for beyond the `n + 2` `main` holds after land `n`: a surplus
/// changeset shows in the log, and fails the count.
const LOG_SURPLUS: usize = 2;

/// The idempotency key of the `n`-th land.
fn land_key(n: usize) -> String {
    format!("kill-land-{n}")
}

/// The changeset a land's `stdout` reports, if it holds one whole, successful envelope.
fn landed(stdout: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(stdout).ok()?;
    if !text.ends_with('\n') {
        return None;
    }

    let envelope: Value = serde_json::from_str(text).ok()?;
    assert_eq!(envelope["ok"], true, "a land's envelope: {text}");
    let id = envelope["result"]["landed"].as_str();
    Some(id.expect("a landed changeset").to_owned())
}

/// Commits a new file off `main` without moving it; the changeset to land.
fn change_off_main(store: &Store, n: usize) -> String {
    let path = format!("land-{n}.txt");
    store.commit(&agent(0), &path, &format!("{n}\n"), None)
}

/// The arguments of the land of `head` under the `n`-th key.
fn land_args(store: &Store, head: &str, n: usize) -> Vec<String> {
    let key = land_key(n);
    store.args(&agent(0), &["land", head, "--key", &key])
}

/// Runs the land of `head` under the `n`-th key and SIGKILLs it `delay` after its spawn, unless it
/// ended before.
fn kill_land_after(store: &Store, head: &str, n: usize, delay: Duration) -> Ended {
    let mut child = Child::spawn(&mut swarmops(&land_args(store, head, n), &[]));
    let (output, _) = child.finish(Instant::now() + delay);
    let Output { status, stdout, .. } = &output;

    // 1. A signal ends only a killed run; the kill may land after the envelope was printed.
    if status.signal() == Some(SIGKILL) {
        return Ended::Killed(landed(stdout));
    }

    // 2. A run that beat its delay must have landed.
    assert!(
        status.success(),
        "land {n} ended {status} unkilled: {output:?}"
    );
    let id = landed(stdout).unwrap_or_else(|| panic!("land {n}: no envelope: {output:?}"));
    Ended::Exited(id)
}

/// What `main` names: the first entry of its log.
fn main_head(store: &Store) -> String {
    let log = store.read(&["log", MAIN, "-n", "1"]).ok();
    log["entries"][0]["id"].as_str().expect("an id").to_owned()
}

/// The land key of changeset `id`, as `show` reports it; `None` for a changeset no keyed land
/// made.
fn key_of(store: &Store, id: &str) -> Option<String> {
    let shown = store.show(id);
    shown["land_key"].as_str().map(str::to_owned)
}

/// The ids of `main`'s log, newest first, which must be `want` of them: [`LOG_SURPLUS`] more are
/// asked for, so a changeset too many fails the count as one too few does. `what` says when.
#[track_caller]
fn main_ids(store: &Store, want: usize, what: &str) -> Vec<String> {
    let asked = (want + LOG_SURPLUS).to_string();
    let log = store.read(&["log", MAIN, "-n", &asked]).ok();
    let ids: Vec<String> = (log["entries"].as_array().expect("log entries").iter())
        .map(|entry| entry["id"].as_str().expect("an id").to_owned())
        .collect();
    assert_eq!(ids.len(), want, "{what}: main's log: {ids:?}");
    ids
}

/// Asserts that one changeset of `keys`, each changeset on `main` and its land key, carries
/// `key`: a land that ran twice leaves two, a land that was lost none. `what` says when.
#[track_caller]
fn assert_one_per_key(keys: &BTreeMap<String, Option<String>>, key: &str, what: &str) {
    let lands = keys.values().flatten().filter(|&k| k == key).count();
    assert_eq!(lands, 1, "{what}: changesets with key {key}");
}

/// Lands the `n`-th change again under its key, as an agent retries a land that died: the
/// changeset, which a land made now or a replay found.
fn land_again(store: &Store, head: &str, n: usize) -> String {
    let args = land_args(store, head, n);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let landed = crate::support::run(&args, &[]).ok();
    let status = landed["status"].as_str().expect("a land's status");
    assert!(
        matches!(status, "landed" | "replayed"),
        "land {n}: {landed}"
    );
    landed["landed"]
        .as_str()
        .expect("a landed changeset")
        .to_owned()
}

/// `kills` SIGKILLs of `land --key` on a store of `format`, each followed by the same land again
/// and the checks: the store verifies clean, `main`'s log holds each key's changeset exactly once
/// (and the base), and a reported land is the one `main` holds. Ends with the first key given for
/// another change, then for a land onto another target: `E_INVALID_ARG` each, no ref moved. Every
/// SIGKILL counts, one before the land wrote anything included (the module documentation).
fn kill_lands(format: StoreFormat, kills: usize) {
    let store = Store::init_as(format);
    let mut rng = Rng::new(LAND_SEED ^ u64::from(format.version()));
    let mut keys: BTreeMap<String, Option<String>> = BTreeMap::new();

    // 1. The base, and the first land, whose wall time is the window: most delays land inside a
    // run.
    let base = store.commit(&agent(0), "base.txt", "base\n", None);
    let create = ["ref", "set", MAIN, &base, "--create"];
    store.run_as(&agent(0), &create, &[]).ok();
    let first = change_off_main(&store, 0);
    let start = Instant::now();
    let landed = land_again(&store, &first, 0);
    let mut window = u64::try_from(start.elapsed().as_micros()).expect("a short land");
    keys.insert(landed, Some(land_key(0)));
    keys.insert(base.clone(), None);
    let readers = Readers::start(&store);

    let mut killed = 0;
    let mut n = 0;
    while killed < kills {
        n += 1;
        assert!(
            n <= kills * LAND_RUNS_PER_KILL,
            "{killed} kills in {n} lands"
        );
        let head = change_off_main(&store, n);
        let delay = Duration::from_micros(rng.next_u64() % window);
        let what = format!("{format:?} seed {LAND_SEED:#x} land {n} delay {delay:?}");

        // 2. Kill a land, then land it again under the same key.
        let reported = match kill_land_after(&store, &head, n, delay) {
            Ended::Killed(reported) => {
                killed += 1;
                reported
            }
            Ended::Exited(id) => {
                window -= window / WINDOW_SHRINK;
                Some(id)
            }
        };
        let again = land_again(&store, &head, n);
        if let Some(reported) = reported {
            assert_eq!(reported, again, "{what}: the reported land is the one kept");
        }

        // 3. The store verifies clean; main holds the base and one land per key so far.
        store.assert_clean(&what);
        let on_main = main_ids(&store, n + 2, &what);
        assert!(on_main.contains(&again), "{what}: {again} not on main");
        for id in on_main {
            let key = || key_of(&store, &id);
            keys.entry(id.clone()).or_insert_with(key);
        }
        assert_one_per_key(&keys, &land_key(n), &what);
    }

    // 4. A key given for another change is refused, and writes nothing. The change starts at the
    // base, so that the land's walk reaches the first key's changeset, which is a key's bound.
    let before = main_head(&store);
    let other = store.commit(&agent(0), "other.txt", "other\n", Some(&base));
    let args = ["land", other.as_str(), "--key", &land_key(0)];
    let refused = store.run_as(&agent(0), &args, &[]).err("E_INVALID_ARG");
    assert_eq!(refused["details"]["key"], land_key(0).as_str());
    assert_eq!(refused["details"]["target"], MAIN);
    assert_eq!(main_head(&store), before, "main did not move");

    // 5. The same key for a land onto another target, `release/1` at the base: refused, naming
    // `main`, and neither ref moves.
    store
        .run_as(&agent(0), &["ref", "set", RELEASE, &base, "--create"], &[])
        .ok();
    let refs = || store.read(&["ref", "list"]).ok();
    let before = refs();
    let args = ["land", other.as_str(), "--key", &land_key(0)];
    let args: Vec<&str> = args.into_iter().chain(["--target", RELEASE]).collect();
    let refused = store.run_as(&agent(0), &args, &[]).err("E_INVALID_ARG");
    assert_eq!(refused["details"]["target"], MAIN);
    assert_eq!(refs(), before, "no ref moved");

    println!("{format:?}: {killed} kills in {n} lands, window {window} us");
    assert_read_clean(readers, &format!("{format:?} lands"));
    store.assert_clean("after the last land");
}

per_format! {
    /// The fast land variant: [`FAST_LAND_KILLS`] kills per format.
    fn sigkill_mid_land_keeps_one_land_per_key(format) {
        kill_lands(format, FAST_LAND_KILLS);
    }
}

per_format! {
    /// The slow land variant: [`SLOW_LAND_KILLS`] kills per format.
    #[ignore = "slow, ~115 s: 200 kills per format, each with verify --deep and a log; \
                ~30 s idle, 112-113 s loaded"]
    fn sigkill_mid_land_200_times(format) {
        kill_lands(format, SLOW_LAND_KILLS);
    }
}

/// The kills the slow group variant makes per format.
const SLOW_GROUP_KILLS: usize = 100;

/// The seed of the group test's delays, apart from the other tests'.
const GROUP_SEED: u64 = 0x6a0d_5167;

/// The changes each group of the group test lands.
const GROUP_SIZE: usize = 2;

/// The heads of the `n`-th group: [`GROUP_SIZE`] new files off `main`.
fn group_heads(store: &Store, n: usize) -> Vec<String> {
    (0..GROUP_SIZE)
        .map(|at| {
            let path = format!("group-{n}-{at}.txt");
            store.commit(&agent(0), &path, &format!("{n} {at}\n"), None)
        })
        .collect()
}

/// The arguments of the group land of `heads`.
fn group_args(store: &Store, heads: &[String]) -> Vec<String> {
    let mut args = vec!["land-group"];
    args.extend(heads.iter().map(String::as_str));
    store.args(&agent(0), &args)
}

/// The head a group land's `stdout` reports, if it holds one whole, successful envelope.
fn grouped(stdout: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(stdout).ok()?;
    if !text.ends_with('\n') {
        return None;
    }

    let envelope: Value = serde_json::from_str(text).ok()?;
    assert_eq!(envelope["ok"], true, "a group land's envelope: {text}");
    let id = envelope["result"]["head"].as_str();
    Some(id.expect("a group's head").to_owned())
}

/// Runs the group land of `heads` and SIGKILLs it `delay` after its spawn, unless it ended
/// before.
fn kill_group_after(store: &Store, heads: &[String], n: usize, delay: Duration) -> Ended {
    let mut child = Child::spawn(&mut swarmops(&group_args(store, heads), &[]));
    let (output, _) = child.finish(Instant::now() + delay);
    let Output { status, stdout, .. } = &output;

    // 1. A signal ends only a killed run; the kill may land after the envelope was printed.
    if status.signal() == Some(SIGKILL) {
        return Ended::Killed(grouped(stdout));
    }

    // 2. A run that beat its delay must have landed.
    assert!(
        status.success(),
        "group {n} ended {status} unkilled: {output:?}"
    );
    let id = grouped(stdout).unwrap_or_else(|| panic!("group {n}: no envelope: {output:?}"));
    Ended::Exited(id)
}

/// Lands the group of `heads` again, as an agent retries one that died: the chain's head, which
/// the land made now, or `main`'s when the group had landed and nothing is left to land.
fn group_again(store: &Store, heads: &[String]) -> String {
    let args = group_args(store, heads);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = crate::support::run(&args, &[]);
    if run.status.success() {
        return run.ok()["head"]
            .as_str()
            .expect("a group's head")
            .to_owned();
    }
    run.err("E_NOTHING_TO_LAND");
    main_head(store)
}

/// `kills` SIGKILLs of `land-group` on a store of `format`, each followed by the same group again
/// and the checks: the store verifies clean, `main`'s log holds the base and every group's whole
/// chain, never part of one, and a reported group is the one `main` holds.
fn kill_groups(format: StoreFormat, kills: usize) {
    let store = Store::init_as(format);
    let mut rng = Rng::new(GROUP_SEED ^ u64::from(format.version()));

    // 1. The base, and the first group, whose wall time is the window.
    let base = store.commit(&agent(0), "base.txt", "base\n", None);
    let create = ["ref", "set", MAIN, &base, "--create"];
    store.run_as(&agent(0), &create, &[]).ok();
    let first = group_heads(&store, 0);
    let start = Instant::now();
    group_again(&store, &first);
    let mut window = u64::try_from(start.elapsed().as_micros()).expect("a short group land");
    let readers = Readers::start(&store);

    let mut killed = 0;
    let mut n = 0;
    while killed < kills {
        n += 1;
        assert!(
            n <= kills * LAND_RUNS_PER_KILL,
            "{killed} kills in {n} groups"
        );
        let heads = group_heads(&store, n);
        let delay = Duration::from_micros(rng.next_u64() % window);
        let what = format!("{format:?} seed {GROUP_SEED:#x} group {n} delay {delay:?}");

        // 2. Kill a group land, then land the group again.
        let reported = match kill_group_after(&store, &heads, n, delay) {
            Ended::Killed(reported) => {
                killed += 1;
                reported
            }
            Ended::Exited(id) => {
                window -= window / WINDOW_SHRINK;
                Some(id)
            }
        };
        let again = group_again(&store, &heads);
        if let Some(reported) = reported {
            assert_eq!(
                reported, again,
                "{what}: the reported group is the one kept"
            );
        }

        // 3. The store verifies clean; main holds the base and every group's whole chain.
        store.assert_clean(&what);
        let want = 1 + (n + 1) * GROUP_SIZE;
        let on_main = main_ids(&store, want, &what);
        assert_eq!(on_main[0], again, "{what}: main is the group's head");
    }

    println!("{format:?}: {killed} kills in {n} groups, window {window} us");
    assert_read_clean(readers, &format!("{format:?} groups"));
    store.assert_clean("after the last group");
}

per_format! {
    /// The slow group variant (the M18 design §6.3): [`SLOW_GROUP_KILLS`] kills per format.
    #[ignore = "slow, ~40 s: 100 kills per format, each with verify --deep and a log; \
                37 s at load 6-10"]
    fn sigkill_mid_group_land_100_times(format) {
        kill_groups(format, SLOW_GROUP_KILLS);
    }
}

/// The kills the slow revert variant makes per format.
const SLOW_REVERT_KILLS: usize = 200;

/// The seed of the revert test's delays, apart from the other tests'.
const REVERT_SEED: u64 = 0x2e7e_2711;

/// The idempotency key of the `n`-th revert.
fn revert_key(n: usize) -> String {
    format!("kill-revert-{n}")
}

/// Commits a new file on main's head and moves main to it: the changeset to revert.
fn change_on_main(store: &Store, n: usize) -> String {
    let path = format!("revert-{n}.txt");
    let changes = store.changes(&path, &path, &format!("{n}\n"));
    let args = [
        "commit",
        "-m",
        &path,
        "--changes",
        &changes,
        "--advance",
        MAIN,
    ];
    let result = store.run_as(&agent(0), &args, &[]).ok();
    result["changeset"]
        .as_str()
        .expect("a changeset")
        .to_owned()
}

/// The arguments of the revert of `changeset` under the `n`-th key.
fn revert_args(store: &Store, changeset: &str, n: usize) -> Vec<String> {
    let key = revert_key(n);
    let args = ["revert", changeset, "--reason", "killed", "--key", &key];
    store.args(&agent(0), &args)
}

/// The changeset a revert's `stdout` reports landed, if it holds one whole, successful envelope.
fn reverted(stdout: &[u8]) -> Option<String> {
    let result = result_of(stdout)?;
    let id = result["land"]["landed"].as_str();
    Some(id.expect("a landed changeset").to_owned())
}

/// Runs the revert of `changeset` under the `n`-th key and SIGKILLs it `delay` after its spawn,
/// unless it ended before.
fn kill_revert_after(store: &Store, changeset: &str, n: usize, delay: Duration) -> Ended {
    let mut child = Child::spawn(&mut swarmops(&revert_args(store, changeset, n), &[]));
    let (output, _) = child.finish(Instant::now() + delay);
    let Output { status, stdout, .. } = &output;

    // 1. A signal ends only a killed run; the kill may land after the envelope was printed.
    if status.signal() == Some(SIGKILL) {
        return Ended::Killed(reverted(stdout));
    }

    // 2. A run that beat its delay must have landed.
    assert!(
        status.success(),
        "revert {n} ended {status} unkilled: {output:?}"
    );
    let id = reverted(stdout).unwrap_or_else(|| panic!("revert {n}: no envelope: {output:?}"));
    Ended::Exited(id)
}

/// Reverts the `n`-th change again under its key, as an agent retries a revert that died: the
/// landed changeset, which the revert made now or a replay found.
fn revert_again(store: &Store, changeset: &str, n: usize) -> String {
    let args = revert_args(store, changeset, n);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = crate::support::run(&args, &[]).ok();
    let status = result["land"]["status"].as_str().expect("a land's status");
    assert!(
        matches!(status, "landed" | "replayed"),
        "revert {n}: {result}"
    );
    result["land"]["landed"]
        .as_str()
        .expect("a landed changeset")
        .to_owned()
}

/// `kills` SIGKILLs of `revert --key` on a store of `format` (the M18 design §4.3), each of a
/// change made on main just before, then the same revert again and the checks: the store
/// verifies clean, main's log holds the base and, per round, the change and one revert of it,
/// the reported revert is the one main holds, the key is on one changeset, and main no longer
/// holds the change's file. Every SIGKILL counts (the module documentation).
fn kill_reverts(format: StoreFormat, kills: usize) {
    let store = Store::init_as(format);
    let mut rng = Rng::new(REVERT_SEED ^ u64::from(format.version()));
    let mut keys: BTreeMap<String, Option<String>> = BTreeMap::new();

    // 1. The base, and the first revert, whose wall time is the window.
    let base = store.commit(&agent(0), "base.txt", "base\n", None);
    let create = ["ref", "set", MAIN, &base, "--create"];
    store.run_as(&agent(0), &create, &[]).ok();
    let first = change_on_main(&store, 0);
    let start = Instant::now();
    revert_again(&store, &first, 0);
    let mut window = u64::try_from(start.elapsed().as_micros()).expect("a short revert");
    let readers = Readers::start(&store);

    let mut killed = 0;
    let mut n = 0;
    while killed < kills {
        n += 1;
        assert!(
            n <= kills * LAND_RUNS_PER_KILL,
            "{killed} kills in {n} reverts"
        );
        let change = change_on_main(&store, n);
        let delay = Duration::from_micros(rng.next_u64() % window);
        let what = format!("{format:?} seed {REVERT_SEED:#x} revert {n} delay {delay:?}");

        // 2. Kill a revert, then run it again under the same key.
        let reported = match kill_revert_after(&store, &change, n, delay) {
            Ended::Killed(reported) => {
                killed += 1;
                reported
            }
            Ended::Exited(id) => {
                window -= window / WINDOW_SHRINK;
                Some(id)
            }
        };
        let again = revert_again(&store, &change, n);
        if let Some(reported) = reported {
            assert_eq!(
                reported, again,
                "{what}: the reported revert is the one kept"
            );
        }

        // 3. The store verifies clean; main holds the base, then a change and its revert per
        //    round; the key is on one changeset; the change's file is gone.
        store.assert_clean(&what);
        let rounds = 2 * (n + 1);
        let on_main = main_ids(&store, rounds + 1, &what);
        assert_eq!(on_main[0], again, "{what}: {again} is not main's head");
        for id in on_main {
            let key = || key_of(&store, &id);
            keys.entry(id.clone()).or_insert_with(key);
        }
        assert_one_per_key(&keys, &revert_key(n), &what);
        let file = format!("{MAIN}:revert-{n}.txt");
        store.read(&["cat", &file]).err("E_PATH_NOT_FOUND");
    }

    println!("{format:?}: {killed} kills in {n} reverts, window {window} us");
    assert_read_clean(readers, &format!("{format:?} reverts"));
    store.assert_clean("after the last revert");
}

per_format! {
    /// The slow revert variant: [`SLOW_REVERT_KILLS`] kills per format.
    #[ignore = "slow, ~30 s: 200 kills per format, each with verify --deep, a log and a cat; \
                29-30 s at load 9"]
    fn sigkill_mid_revert_200_times(format) {
        kill_reverts(format, SLOW_REVERT_KILLS);
    }
}

/// How many landers each round of the batch variant starts.
const BATCH_LANDERS: usize = 8;

/// The kills the fast batch variant makes, one per round (`just check`).
const FAST_BATCH_KILLS: usize = 3;

/// The kills the slow batch variant makes, one per round.
const SLOW_BATCH_KILLS: usize = 200;

/// The seed of the batch test's victims and delays, apart from the other tests'.
const BATCH_SEED: u64 = 0xba7c_4e11;

/// How many rounds per kill the batch test spends at most: a victim that ends before its delay
/// is no kill, and shrinks the window ([`WINDOW_SHRINK`]); after one round fewer than this in a
/// row without a kill, the next round kills its victim while it waits in the queue
/// ([`KillAt::Queued`]), a kill no timing can miss.
const BATCH_ROUNDS_PER_KILL: usize = 4;

/// What every lander of a round asks of the lead-wait hook: one other request waiting. The
/// round queues all eight before any of them leads, so the first leader never waits for it. A
/// later leader left alone may: after a kill, or on a loaded host whose planning budget split
/// the round into batches. It waits the hook's 10 s at most, and its waiters may end `E_BUSY`:
/// such a round is slow, and a first round as slow sets a window the rounds after it beat, which
/// [`KillAt::Queued`] answers.
const BATCH_LEAD_WAIT: &str = "1";

/// How long a round waits for its landers to queue, and for those it does not kill to end.
const BATCH_PATIENCE: Duration = Duration::from_secs(60);

/// The idempotency key of the batch test's `n`-th land.
fn batch_key(n: usize) -> String {
    format!("kill-batch-{n}")
}

/// The arguments of the batch test's land of `head` under its `n`-th key.
fn batch_land_args(store: &Store, head: &str, n: usize) -> Vec<String> {
    let key = batch_key(n);
    store.args(&agent(0), &["land", head, "--key", &key])
}

/// The names in `store`'s queue; none if it has no queue.
fn queue_names(store: &Store) -> Vec<String> {
    let Ok(entries) = fs::read_dir(store.layout().queue_dir().as_std_path()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = (entries.flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// How a lander of a round ended.
enum Landed {
    /// It landed: the changeset.
    Exited(String),
    /// It gave up waiting for the lock (`E_BUSY`), recording nothing.
    Busy,
    /// SIGKILL hit it; its changeset if it printed its envelope whole.
    Killed(Option<String>),
}

/// How the `n`-th lander's run ended, `output` its run; `victim` if the test killed it.
fn landed_as(n: usize, output: &Output, victim: bool) -> Landed {
    let Output { status, stdout, .. } = output;

    // 1. A signal ends only the victim.
    if status.signal() == Some(SIGKILL) {
        assert!(victim, "lander {n} killed: {output:?}");
        return Landed::Killed(landed(stdout));
    }

    // 2. A busy run recorded nothing; any other failure fails the test.
    if !status.success() {
        let envelope: Option<Value> = serde_json::from_slice(stdout).ok();
        let code = envelope.as_ref().map(|e| e["error"]["code"].clone());
        assert_eq!(code, Some("E_BUSY".into()), "lander {n}: {output:?}");
        return Landed::Busy;
    }
    let id = landed(stdout).unwrap_or_else(|| panic!("lander {n}: no envelope: {output:?}"));
    Landed::Exited(id)
}

/// Whether queue file `name` has extension `ext`: `req`, `com` or `ans`.
fn is_kind(name: &str, ext: &str) -> bool {
    !name.starts_with('.') && Path::new(name).extension().is_some_and(|e| e == ext)
}

/// When a round of the batch variant kills its victim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KillAt {
    /// Never: the first round, which times the window.
    Never,
    /// This long after the lock is let go: a moment of the batch, unless the victim ended first.
    After(Duration),
    /// Before the lock is let go, while the victim waits in the queue for the lock this test
    /// holds: it cannot have ended, so the kill cannot miss.
    Queued,
}

/// The batch variant's state across its rounds.
struct Batches {
    format: StoreFormat,
    store: Store,
    rng: Rng,
    /// Each changeset on `main` seen so far, and its land key.
    keys: BTreeMap<String, Option<String>>,
    /// The delays' bound, in microseconds: set by the first round, unkilled.
    window: Option<u64>,
    /// How many lands the rounds made so far.
    lands: usize,
    killed: usize,
    rounds: usize,
    /// Rounds in a row since the last kill whose victim ended before its delay.
    missed: usize,
    /// Kills made while the victim was queued ([`KillAt::Queued`]).
    queued_kills: usize,
    /// Landers that ended `E_BUSY`.
    busy: usize,
    /// Rounds whose victim left a claimed request (`.com`).
    claimed_left: usize,
}

impl Batches {
    /// A store of `format` whose `main` names a base commit.
    fn new(format: StoreFormat) -> Batches {
        let store = Store::init_as(format);
        let base = store.commit(&agent(0), "base.txt", "base\n", None);
        let create = ["ref", "set", MAIN, &base, "--create"];
        store.run_as(&agent(0), &create, &[]).ok();
        Batches {
            format,
            store,
            rng: Rng::new(BATCH_SEED ^ u64::from(format.version())),
            keys: BTreeMap::from([(base, None)]),
            window: None,
            lands: 0,
            killed: 0,
            rounds: 0,
            missed: 0,
            queued_kills: 0,
            busy: 0,
            claimed_left: 0,
        }
    }

    /// When this round kills its victim: never in the first round; while it is queued after
    /// [`BATCH_ROUNDS_PER_KILL`] rounds less one in a row whose victim ended first; else a random
    /// delay within the window after the lock is let go. The rounds' times then bound only how
    /// many kills come at a moment of the batch, never how many rounds the kills take.
    fn kill_at(&mut self) -> KillAt {
        match self.window {
            None => KillAt::Never,
            Some(_) if self.missed + 1 >= BATCH_ROUNDS_PER_KILL => KillAt::Queued,
            Some(w) => KillAt::After(Duration::from_micros(self.rng.next_u64() % w)),
        }
    }

    /// One round: [`BATCH_LANDERS`] changes off `main`, their lands queued behind the lock this
    /// test holds, then one lander, chosen at random, SIGKILLed as [`Batches::kill_at`] says: a
    /// random delay within the window after the lock is let go, or before, while it is queued.
    /// The changes and how each land ended.
    fn round(&mut self) -> (Vec<String>, Vec<Landed>, String) {
        let victim = self.rng.below(BATCH_LANDERS);
        let at = self.kill_at();
        let store = &self.store;
        let first = self.lands;

        // 1. The round's changes, and their lands queued behind the lock.
        let heads: Vec<String> = (first..first + BATCH_LANDERS)
            .map(|n| change_off_main(store, n))
            .collect();
        let lock = MetaLock::acquire(&store.layout(), BATCH_PATIENCE).expect("the lock");
        let mut landers: Vec<Child> = (heads.iter().zip(first..))
            .map(|(head, n)| {
                let args = batch_land_args(store, head, n);
                Child::spawn(&mut swarmops(&args, &[(LEAD_WAIT_ENV, BATCH_LEAD_WAIT)]))
            })
            .collect();
        let limit = Instant::now() + BATCH_PATIENCE;
        let queued = || {
            queue_names(store)
                .iter()
                .filter(|n| is_kind(n, "req"))
                .count()
        };
        while queued() < BATCH_LANDERS {
            assert!(
                Instant::now() < limit,
                "round {}: never queued",
                self.rounds
            );
            thread::sleep(Duration::from_millis(1));
        }

        // 2. The victim killed while queued, or the lock let go and the victim waited for until
        //    its delay; then the rest.
        let what = format!(
            "{:?} seed {BATCH_SEED:#x} round {} victim {victim} kill {at:?}",
            self.format, self.rounds
        );
        let queued_end = (at == KillAt::Queued).then(|| landers[victim].finish(Instant::now()).0);
        drop(lock);
        let start = Instant::now();
        let output = queued_end.unwrap_or_else(|| {
            let delay = match at {
                KillAt::After(delay) => delay,
                KillAt::Never | KillAt::Queued => BATCH_PATIENCE,
            };
            landers[victim].finish(start + delay).0
        });
        let victim_end = landed_as(first + victim, &output, true);
        let mut ends = Vec::with_capacity(BATCH_LANDERS);
        for (at, lander) in landers.iter_mut().enumerate() {
            if at == victim {
                continue;
            }
            let (output, overdue) = lander.finish(start + BATCH_PATIENCE);
            assert!(!overdue, "{what}: lander {at} past its deadline");
            ends.push(landed_as(first + at, &output, false));
        }
        ends.insert(victim, victim_end);
        let took = u64::try_from(start.elapsed().as_micros()).expect("a short round");
        let left = queue_names(store);
        self.claimed_left += usize::from(left.iter().any(|name| is_kind(name, "com")));

        // 3. The kill counted, or the window set, or shrunk after a miss.
        match (&ends[victim], self.window) {
            (Landed::Killed(_), _) => {
                self.killed += 1;
                self.queued_kills += usize::from(at == KillAt::Queued);
                self.missed = 0;
            }
            (_, None) => self.window = Some(took),
            (_, Some(w)) => {
                self.window = Some(w - w / WINDOW_SHRINK);
                self.missed += 1;
            }
        }
        (heads, ends, what)
    }

    /// Every land of the round again under its key, then the checks: a reported land is the one
    /// kept and an `E_BUSY` one lands anew; `main` holds the base and each key once; the store
    /// verifies clean; the next write's janitor empties the queue.
    fn check(&mut self, heads: &[String], ends: &[Landed], what: &str) {
        let store = &self.store;
        let first = self.lands;

        // 1. Every land again.
        for (at, end) in ends.iter().enumerate() {
            let args = batch_land_args(store, &heads[at], first + at);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let result = crate::support::run(&args, &[]).ok();
            let again = result["landed"].as_str().expect("a landed changeset");
            match end {
                Landed::Exited(id) | Landed::Killed(Some(id)) => {
                    assert_eq!(id, again, "{what}: lander {at}: the reported land is kept");
                }
                Landed::Busy => {
                    // An `E_BUSY` land was in no frame: it lands now, no replay.
                    assert_eq!(result["status"], "landed", "{what}: lander {at}: {result}");
                    self.busy += 1;
                }
                Landed::Killed(None) => {}
            }
        }
        self.lands += BATCH_LANDERS;

        // 2. Main holds the base and each key once; the store verifies clean.
        store.assert_clean(what);
        let on_main = main_ids(store, self.lands + 1, what);
        for id in on_main {
            let key = || key_of(store, &id);
            self.keys.entry(id.clone()).or_insert_with(key);
        }
        for n in first..self.lands {
            assert_one_per_key(&self.keys, &batch_key(n), what);
        }

        // 3. A replay takes no turn: the next write's janitor empties the queue.
        let round = self.rounds.to_string();
        store.commit(&agent(0), "janitor.txt", &round, None);
        assert_eq!(
            queue_names(store),
            Vec::<String>::new(),
            "{what}: the queue"
        );
    }
}

/// Rounds of the batch variant on a store of `format` until `kills` landers were killed
/// ([`Batches::round`], [`Batches::check`]). Returns in how many rounds the killed lander left
/// a claimed request (`.com`): a member killed after its leader claimed it.
fn kill_batches(format: StoreFormat, kills: usize) -> usize {
    Batches::new(format).kill(kills)
}

impl Batches {
    /// Rounds until `kills` landers were killed, [`BATCH_ROUNDS_PER_KILL`] rounds per kill at
    /// most, and one more for the first, unkilled round when the window is not set yet; each
    /// round checked ([`Batches::round`], [`Batches::check`]). Returns in how many rounds the
    /// killed lander left a claimed request.
    fn kill(mut self, kills: usize) -> usize {
        let first = usize::from(self.window.is_none());
        while self.killed < kills {
            self.rounds += 1;
            let Batches { killed, rounds, .. } = self;
            assert!(
                rounds <= first + kills * BATCH_ROUNDS_PER_KILL,
                "{killed} kills in {rounds} rounds"
            );
            let (heads, ends, what) = self.round();
            self.check(&heads, &ends, &what);
        }
        let Batches {
            format,
            killed,
            rounds,
            queued_kills,
            busy,
            claimed_left,
            window,
            ..
        } = self;
        println!(
            "{format:?}: {killed} kills ({queued_kills} queued) in {rounds} rounds of \
             {BATCH_LANDERS} lands, {busy} busy, {claimed_left} left a claimed request, window \
             {window:?} us"
        );
        claimed_left
    }
}

/// The fast batch variant: [`FAST_BATCH_KILLS`] kills, one per round of [`BATCH_LANDERS`]
/// lands, on a store of the default format.
#[test]
fn sigkill_mid_batch_keeps_one_land_per_key() {
    kill_batches(DEFAULT_INIT_FORMAT, FAST_BATCH_KILLS);
}

/// The slow batch variant: [`SLOW_BATCH_KILLS`] kills, one per round of [`BATCH_LANDERS`] lands, on
/// a store of the default format; some kill hits a member after its claim.
#[test]
#[ignore = "slow, ~220 s: 200 kills in ~270 rounds of 8 batched lands, each with the lands \
            again, verify --deep and a log; estimated from the fast variant, 0.6 s a round"]
fn sigkill_mid_batch_200_times() {
    let claimed_left = kill_batches(DEFAULT_INIT_FORMAT, SLOW_BATCH_KILLS);
    assert!(claimed_left > 0, "no kill hit a claimed member");
}

/// The kills of each of `ref set` and `op undo` the fast ref variant makes per format
/// (`just check`).
const FAST_REF_KILLS: usize = 8;

/// The kills of each the slow ref variant makes per format.
const SLOW_REF_KILLS: usize = 200;

/// The seed of the ref test's delays, apart from the other tests'.
const REF_SEED: u64 = 0x4ef5_e7d0;

/// The newest operations the ref test compares with its model after each step: the round's two
/// and the two before them.
const TAIL: usize = 4;

/// How a killed run of any command ended.
enum Cut {
    /// SIGKILL hit it; its result, if it printed one whole, successful envelope.
    Killed(Option<Value>),
    /// It exited before the delay, with a whole, successful envelope.
    Exited,
}

/// The result of `stdout` if it holds one whole, successful envelope.
fn result_of(stdout: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(stdout).ok()?;
    if !text.ends_with('\n') {
        return None;
    }

    let mut envelope: Value = serde_json::from_str(text).ok()?;
    assert_eq!(envelope["ok"], true, "an envelope: {text}");
    Some(envelope["result"].take())
}

/// Runs `args` and SIGKILLs the run `delay` after its spawn, unless it ended before.
fn kill_run(args: &[String], delay: Duration) -> Cut {
    let mut child = Child::spawn(&mut swarmops(args, &[]));
    let (output, _) = child.finish(Instant::now() + delay);
    let Output { status, stdout, .. } = &output;

    // 1. A signal ends only a killed run; the kill may land after the envelope was printed.
    if status.signal() == Some(SIGKILL) {
        return Cut::Killed(result_of(stdout));
    }

    // 2. A run that beat its delay must have succeeded.
    assert!(
        status.success(),
        "{args:?} ended {status} unkilled: {output:?}"
    );
    assert!(result_of(stdout).is_some(), "no envelope: {output:?}");
    Cut::Exited
}

/// What `release/1` names.
fn release_head(store: &Store) -> String {
    let listed = store.read(&["ref", "list"]).ok();
    let refs = listed["refs"].as_array().expect("a ref list");
    let release = refs.iter().find(|entry| entry["name"] == RELEASE);
    let target = release.and_then(|entry| entry["target"].as_str());
    target.expect("release/1 exists").to_owned()
}

/// One operation as the ref test models it: each ref it moved and where to, in its order.
fn moves_of(op: &Value) -> String {
    let moves = op["ref_moves"].as_array().expect("an op's ref moves");
    let named: Vec<String> = (moves.iter())
        .map(|moved| format!("{}={}", moved["name"], moved["new"]))
        .collect();
    named.join(",")
}

/// The newest [`TAIL`] operations, oldest first, and the newest one's id. The operations are
/// numbered one after another from 0, so the newest one's number is how many there are, less
/// one: the op log holds no other.
fn ops_tail(store: &Store) -> (Vec<(u64, String)>, String) {
    let listed = store.read(&["op", "log", "-n", &TAIL.to_string()]).ok();
    let ops = listed["ops"].as_array().expect("an op list");
    let mut tail: Vec<(u64, String)> = (ops.iter())
        .map(|op| (op["op"].as_u64().expect("an op number"), moves_of(op)))
        .collect();
    tail.reverse();
    let newest = ops[0]["id"].as_str().expect("an op id").to_owned();
    (tail, newest)
}

/// Asserts that the op log ends as `model` does, once and in order, and holds no other
/// operation; `what` says when.
#[track_caller]
fn assert_ops(store: &Store, model: &[String], what: &str) {
    let (tail, _) = ops_tail(store);
    let from = model.len().saturating_sub(TAIL);
    let expected: Vec<(u64, String)> = (from..model.len())
        .map(|n| (u64::try_from(n).expect("a short log"), model[n].clone()))
        .collect();
    assert_eq!(tail, expected, "{what}: the op log's tail");
}

/// The model's line for a move of `release/1` to `target`.
fn release_move(target: &str) -> String {
    format!("{RELEASE:?}={target:?}")
}

/// Whether a killed move of `release/1` from `old` to `new` was made, `head` what the ref names
/// after the kill: one of the two, and `new` if the run's envelope was read (`acked`). `what`
/// says when.
#[track_caller]
fn move_made(head: &str, old: &str, new: &str, acked: Acked, what: &str) -> bool {
    assert!(head == old || head == new, "{what}: release/1 at {head}");
    assert!(
        acked == Acked::No || head == new,
        "{what}: an acknowledged move was not kept"
    );
    head == new
}

/// Whether a killed run's envelope was read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Acked {
    Yes,
    No,
}

impl Acked {
    /// A run whose envelope was read (`read`) acknowledged what it did.
    fn from_read(read: bool) -> Acked {
        if read { Acked::Yes } else { Acked::No }
    }
}

/// Where the ref test's kills stand.
struct RefKills {
    /// Kills of `ref set` and of `op undo` so far.
    set: usize,
    undo: usize,
    /// The runs of each that made their move before they ended, killed or not.
    set_made: usize,
    undo_made: usize,
    /// The windows the delays of each are drawn from, in microseconds.
    set_window: u64,
    undo_window: u64,
}

/// The ref test's first move of `release/1` by `set`, and its undo, run whole and timed: the
/// model of the op log after them, and the first windows.
fn first_round(store: &Store, set: &[String]) -> (Vec<String>, RefKills) {
    // 1. The move and its undo, each timed.
    let start = Instant::now();
    crate::support::run(set, &[]).ok();
    let set_window = u64::try_from(start.elapsed().as_micros()).expect("a short move");
    let (_, moved) = ops_tail(store);
    let start = Instant::now();
    store.run_as(&agent(0), &["op", "undo", &moved], &[]).ok();
    let undo_window = u64::try_from(start.elapsed().as_micros()).expect("a short undo");

    // 2. The model: the setup's operations before the tail stay unmodelled (empty).
    let (tail, _) = ops_tail(store);
    let mut model: Vec<String> = Vec::new();
    model.resize(
        usize::try_from(tail[0].0).expect("a short log"),
        String::new(),
    );
    model.extend(tail.into_iter().map(|(_, moves)| moves));
    let cuts = RefKills {
        set: 0,
        undo: 0,
        set_made: 0,
        undo_made: 0,
        set_window,
        undo_window,
    };
    (model, cuts)
}

/// `kills` SIGKILLs each of `ref set` and `op undo` on `release/1` of a store of `format`,
/// readers beside them. Each round moves `release/1` from `a` to `b` and undoes the move: it
/// kills the move, checks, runs the move again, then kills the undo, checks, runs the undo
/// again. Each check: the ref names its old or its new target (the new one if the killed run's
/// envelope was read), the op log is the model with the killed operation once or not at all,
/// `verify --deep` finds nothing wrong; the run again succeeds, a replay exactly when the killed
/// run had made its move, and the op log holds the operation once.
fn kill_ref_moves(format: StoreFormat, kills: usize) {
    let store = Store::init_as(format);
    let mut rng = Rng::new(REF_SEED ^ u64::from(format.version()));
    let me = agent(0);

    // 1. Two changesets on main's history, `release/1` at the first.
    let a = store.commit(&me, "a.txt", "a\n", None);
    store
        .run_as(&me, &["ref", "set", MAIN, &a, "--create"], &[])
        .ok();
    let b = store.commit(&me, "b.txt", "b\n", Some(&a));
    store
        .run_as(&me, &["ref", "set", RELEASE, &a, "--create"], &[])
        .ok();
    let set = store.args(&me, &["ref", "set", RELEASE, &b, "--expect", &a]);

    // 2. A first whole move and undo, timed: the first windows.
    let (mut model, mut cuts) = first_round(&store, &set);
    let readers = Readers::start(&store);

    let mut rounds = 0;
    while cuts.set < kills || cuts.undo < kills {
        rounds += 1;
        assert!(
            rounds <= kills * LAND_RUNS_PER_KILL,
            "{} and {} kills in {rounds} rounds",
            cuts.set,
            cuts.undo
        );
        let what = format!("{format:?} seed {REF_SEED:#x} round {rounds}");

        // 3. Kill the move; release/1 names a or b, b if the envelope was read.
        let delay = Duration::from_micros(rng.next_u64() % cuts.set_window);
        let acked = match kill_run(&set, delay) {
            Cut::Killed(result) => {
                cuts.set += 1;
                Acked::from_read(result.is_some())
            }
            Cut::Exited => {
                cuts.set_window -= cuts.set_window / WINDOW_SHRINK;
                Acked::Yes
            }
        };
        let made = move_made(&release_head(&store), &a, &b, acked, &what);
        cuts.set_made += usize::from(made);
        let mut seen = model.clone();
        seen.extend(made.then(|| release_move(&b)));
        assert_ops(&store, &seen, &format!("{what}, the move killed"));
        store.assert_clean(&format!("{what}, the move killed"));

        // 4. The move again: a replay exactly when the killed run made it; recorded once.
        let again = crate::support::run(&set, &[]).ok();
        assert_eq!(again["already_applied"], made, "{what}: {again}");
        model.push(release_move(&b));
        assert_ops(&store, &model, &format!("{what}, the move again"));
        let (_, moved) = ops_tail(&store);
        let undo = store.args(&me, &["op", "undo", &moved]);

        // 5. Kill the undo; release/1 names b or a, a if the envelope was read.
        let delay = Duration::from_micros(rng.next_u64() % cuts.undo_window);
        let acked = match kill_run(&undo, delay) {
            Cut::Killed(result) => {
                cuts.undo += 1;
                Acked::from_read(result.is_some())
            }
            Cut::Exited => {
                cuts.undo_window -= cuts.undo_window / WINDOW_SHRINK;
                Acked::Yes
            }
        };
        let undone = move_made(&release_head(&store), &b, &a, acked, &what);
        cuts.undo_made += usize::from(undone);
        let mut seen = model.clone();
        seen.extend(undone.then(|| release_move(&a)));
        assert_ops(&store, &seen, &format!("{what}, the undo killed"));
        store.assert_clean(&format!("{what}, the undo killed"));

        // 6. The undo again: a replay exactly when the killed run made it; recorded once.
        let again = crate::support::run(&undo, &[]).ok();
        assert_eq!(again["already_applied"], undone, "{what}: {again}");
        model.push(release_move(&a));
        assert_ops(&store, &model, &format!("{what}, the undo again"));
    }

    println!(
        "{format:?}: {} and {} kills in {rounds} rounds ({} and {} made), windows {} and {} us",
        cuts.set, cuts.undo, cuts.set_made, cuts.undo_made, cuts.set_window, cuts.undo_window
    );
    assert_read_clean(readers, &format!("{format:?} ref moves"));
    store.assert_clean("after the last undo");
}

per_format! {
    /// The fast ref variant: [`FAST_REF_KILLS`] kills of each per format.
    fn sigkill_mid_ref_move_keeps_the_store(format) {
        kill_ref_moves(format, FAST_REF_KILLS);
    }
}

per_format! {
    /// The slow ref variant: [`SLOW_REF_KILLS`] kills of each per format.
    #[ignore = "slow, ~230 s: 200 kills per format of ref set and op undo each, every one with verify --deep and the op log"]
    fn sigkill_mid_ref_move_200_times(format) {
        kill_ref_moves(format, SLOW_REF_KILLS);
    }
}

/// The readers' own check: one pass over a store whose one reachable blob file was removed
/// counts exactly one violation, the `cat` of that file; started readers count it too.
#[test]
fn readers_flag_a_missing_object() {
    let store = Store::init();
    let id = store.commit(&agent(0), "a.txt", "a\n", None);
    store
        .run_as(&agent(0), &["ref", "set", MAIN, &id, "--create"], &[])
        .ok();

    // 1. Remove the file's blob, which `main` reaches.
    let read = store.read(&["cat", &format!("{id}:a.txt")]).ok();
    let blob = read["blob"].as_str().expect("a blob id");
    let blob = ObjectId::from_str(blob).expect("a hex object id");
    fs::remove_file(store.layout().object_path(blob)).expect("remove the blob");

    // 2. One pass: `ref list` and `show` read, the `cat` is the violation.
    let tally = Readers::pass(store.path());
    assert_eq!(tally.violations, 1, "{tally:?}");
    assert_eq!(tally.reads, 2, "{tally:?}");

    // 3. The started readers make at least one pass each.
    let tally = Readers::start(&store).stop();
    assert!(tally.violations >= READERS, "{tally:?}");
}

/// Asserts that `check` fails, with a message that holds `needle`: an oracle given what breaks
/// its rule.
#[track_caller]
fn fires(check: impl FnOnce(), needle: &str) {
    let caught = panic::catch_unwind(AssertUnwindSafe(check));
    let Err(panic) = caught else {
        panic!("the oracle passed what breaks its rule ({needle})");
    };
    let message = (panic.downcast_ref::<String>().map(String::as_str))
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(message.contains(needle), "failed otherwise: {message}");
}

/// A made-up run of a read that ended with exit code `exit` and printed `stdout`.
fn read_run(exit: i32, stdout: &str) -> Run {
    Run {
        args: vec!["a".to_owned(), "read".to_owned()],
        status: ExitStatus::from_raw(exit << 8),
        stdout: stdout.to_owned(),
        stderr: String::new(),
    }
}

/// The readers' count has a check of its own: `E_BUSY` and `E_IO` are counted apart and allowed,
/// any other failure is a violation, and readers that read nothing fail the loop.
#[test]
fn a_tally_with_a_violation_or_no_read_fails() {
    // 1. What each kind of run counts as.
    let mut tally = Tally::default();
    let read = tally.judge(&read_run(0, "{\"ok\":true,\"result\":{\"refs\":[]}}\n"));
    assert!(read.is_some(), "a read");
    let failed = |code: &str| {
        read_run(
            4,
            &format!("{{\"ok\":false,\"error\":{{\"code\":{code:?}}}}}\n"),
        )
    };
    assert!(tally.judge(&failed("E_BUSY")).is_none(), "busy is no read");
    assert!(tally.judge(&failed("E_IO")).is_none(), "E_IO is no read");
    let counted = (
        tally.reads,
        tally.busy,
        tally.io_after_cut,
        tally.violations,
    );
    assert_eq!(counted, (1, 1, 1, 0), "{tally:?}");
    assert_tally_clean(&tally, "a read, a busy one, a cut one");

    // 2. Readers that only met the allowed failures read nothing.
    let mut unread = Tally::default();
    unread.judge(&failed("E_BUSY"));
    unread.judge(&failed("E_IO"));
    fires(|| assert_tally_clean(&unread, "unread"), "read nothing");

    // 3. Any other failure is a violation, a torn envelope included.
    for run in [failed("E_REV_NOT_FOUND"), read_run(1, "{\"ok\":fal")] {
        let mut violated = Tally::default();
        violated.judge(&read_run(0, "{\"ok\":true,\"result\":{}}\n"));
        violated.judge(&run);
        assert_eq!(violated.violations, 1, "{violated:?}");
        fires(|| assert_tally_clean(&violated, "violated"), "violated");
    }
}

/// The commit test's oracle has a check of its own: a reported commit `main` does not hold, a
/// commit in the log twice, and a `main` that left the head read before each fail it.
#[test]
fn the_commit_oracle_flags_a_lost_commit() {
    let store = Store::init();
    let (first, _) = commit(&store, 0);
    let mut log = MainLog::from(first);

    // 1. A look finds what main gained; a commit no envelope named is counted.
    let (second, _) = commit(&store, 1);
    let gained = log.follow(&store, "one commit");
    assert_eq!(gained, [second]);
    assert_eq!(unacknowledged(&gained, &gained, "reported"), 0);
    assert_eq!(unacknowledged(&gained, &[], "killed unread"), 1);
    assert_eq!(log.follow(&store, "nothing new"), Vec::<String>::new());

    // 2. A commit reported and not on main: made off main, as one a broken replay dropped.
    let off = store.commit(&agent(0), "off.txt", "off\n", None);
    let gained = log.follow(&store, "off main");
    fires(
        || {
            unacknowledged(&gained, std::slice::from_ref(&off), "lost");
        },
        "reported, not in log",
    );

    // 3. A main that no longer holds the head read before.
    let mut left = MainLog::from(off);
    fires(
        || {
            left.follow(&store, "left");
        },
        "main's log left",
    );

    // 4. A main that gained more than a round can make: the look does not reach its last head.
    let made: Vec<String> = (2..=2 + NEW_PER_LOOK)
        .map(|n| commit(&store, n).0)
        .collect();
    fires(
        || {
            log.follow(&store, "surplus");
        },
        "main's log left",
    );

    // 5. A log that shows again a commit a look before read.
    let mut again = MainLog {
        ids: BTreeSet::from([main_head(&store)]),
        head: made[0].clone(),
    };
    fires(
        || {
            again.follow(&store, "twice");
        },
        "in the log twice",
    );
}

/// The land tests' oracles have a check of their own: a changeset too many or too few on `main`,
/// a key on two changesets and a key on none each fail them.
#[test]
fn the_land_oracle_flags_a_land_made_twice() {
    let store = Store::init();
    let base = store.commit(&agent(0), "base.txt", "base\n", None);
    let create = ["ref", "set", MAIN, &base, "--create"];
    store.run_as(&agent(0), &create, &[]).ok();

    // 1. One keyed land: main holds the base and it, and its key once.
    let first = land_again(&store, &change_off_main(&store, 0), 0);
    let on_main = main_ids(&store, 2, "one land");
    assert_eq!(on_main, [first.clone(), base.clone()]);
    let mut keys: BTreeMap<String, Option<String>> = (on_main.iter())
        .map(|id| (id.clone(), key_of(&store, id)))
        .collect();
    assert_one_per_key(&keys, &land_key(0), "one land");

    // 2. A land the test did not count: one changeset too many, and the count one too few.
    let second = land_again(&store, &change_off_main(&store, 1), 1);
    fires(|| drop(main_ids(&store, 2, "surplus")), "main's log");
    fires(|| drop(main_ids(&store, 4, "missing")), "main's log");

    // 3. A key on two changesets, as a land made twice leaves; a key on none, as a lost one.
    keys.insert(second, Some(land_key(0)));
    fires(
        || assert_one_per_key(&keys, &land_key(0), "twice"),
        "changesets with key",
    );
    fires(
        || assert_one_per_key(&keys, &land_key(1), "lost"),
        "changesets with key",
    );
}

/// The ref test's model has a check of its own: an operation the model does not hold, one the
/// store does not hold, a move recorded as another (the newest, or one before it), a ref at
/// neither target and an acknowledged move that was not kept each fail it.
#[test]
fn the_ref_oracle_flags_an_operation_recorded_twice() {
    let store = Store::init();
    let me = agent(0);
    let a = store.commit(&me, "a.txt", "a\n", None);
    let create = ["ref", "set", MAIN, &a, "--create"];
    store.run_as(&me, &create, &[]).ok();
    let b = store.commit(&me, "b.txt", "b\n", Some(&a));
    let create = ["ref", "set", RELEASE, &a, "--create"];
    store.run_as(&me, &create, &[]).ok();
    let set = store.args(&me, &["ref", "set", RELEASE, &b, "--expect", &a]);

    // 1. The model after a move and its undo is the op log's; a replay records nothing.
    let (mut model, _) = first_round(&store, &set);
    assert_ops(&store, &model, "the first round");
    crate::support::run(&set, &[]).ok();
    model.push(release_move(&b));
    let again = crate::support::run(&set, &[]).ok();
    assert_eq!(again["already_applied"], true, "{again}");
    assert_ops(&store, &model, "a move and its replay");

    // 2. The model holds an operation the store does not, then lacks one the store holds.
    let mut longer = model.clone();
    longer.push(release_move(&a));
    fires(
        || assert_ops(&store, &longer, "not recorded"),
        "op log's tail",
    );
    let shorter = &model[..model.len() - 1];
    fires(
        || assert_ops(&store, shorter, "recorded twice"),
        "op log's tail",
    );

    // 3. The newest move recorded as one to another target.
    let mut other = shorter.to_vec();
    other.push(release_move(&a));
    fires(
        || assert_ops(&store, &other, "another move"),
        "op log's tail",
    );

    // 4. An older operation of the tail recorded as another, the newest as modelled.
    let mut older = model.clone();
    older[model.len() - 2] = release_move(&b);
    fires(
        || assert_ops(&store, &older, "an older move"),
        "op log's tail",
    );

    // 5. What the ref names after a kill.
    assert!(move_made(&b, &a, &b, Acked::Yes, "made"));
    assert!(!move_made(&a, &a, &b, Acked::No, "not made"));
    fires(
        || {
            move_made("neither", &a, &b, Acked::No, "torn");
        },
        "release/1 at",
    );
    fires(
        || {
            move_made(&a, &a, &b, Acked::Yes, "taken back");
        },
        "was not kept",
    );
}

/// The batch test's reading of a lander's end has a check of its own: a lander killed that the
/// test did not kill, and one that failed otherwise than `E_BUSY`, each fail it.
#[test]
fn a_lander_killed_unasked_or_failed_otherwise_fails() {
    let ended = |status: i32, stdout: &str| Output {
        status: ExitStatus::from_raw(status),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    };
    let failed = |code: &str| {
        let envelope = format!("{{\"ok\":false,\"error\":{{\"code\":{code:?}}}}}\n");
        ended(4 << 8, &envelope)
    };

    // 1. The ends the test allows.
    let killed = ended(SIGKILL, "");
    assert!(matches!(landed_as(0, &killed, true), Landed::Killed(None)));
    let busy = failed("E_BUSY");
    assert!(matches!(landed_as(0, &busy, false), Landed::Busy));
    let landed = ended(0, "{\"ok\":true,\"result\":{\"landed\":\"x\"}}\n");
    assert!(matches!(landed_as(0, &landed, false), Landed::Exited(id) if id == "x"));

    // 2. A lander no test killed; a failure that is not `E_BUSY`; a success without an envelope.
    fires(|| drop(landed_as(1, &killed, false)), "lander 1 killed");
    let corrupt = failed("E_STORE_CORRUPT");
    fires(|| drop(landed_as(2, &corrupt, false)), "lander 2");
    let silent = ended(0, "");
    fires(|| drop(landed_as(3, &silent, false)), "no envelope");
}

/// A window far longer than any round: what a first round slowed by the host, or by a leader
/// left alone with the lead-wait hook, sets, before the rounds after it run fast again.
const WINDOW_OVERSHOT: Duration = Duration::from_secs(3600);

/// The batch test kills within its bound however the window and the rounds' times compare: with
/// a window every victim beats, the last of its [`BATCH_ROUNDS_PER_KILL`] rounds still kills, its
/// victim queued ([`KillAt::Queued`]).
#[test]
fn a_batch_kill_comes_within_its_rounds_whatever_the_window() {
    let mut batches = Batches::new(DEFAULT_INIT_FORMAT);
    let window = u64::try_from(WINDOW_OVERSHOT.as_micros()).expect("an hour");
    batches.window = Some(window);
    batches.kill(1);
}

/// How long the queue test's first check sleeps, in seconds: far past the test, so that only a
/// kill ends it.
const CHECK_SLEEP_S: u64 = 120;

/// The most the queue test waits for its check to start, or for a killed check to be gone.
const CHECK_WITHIN: Duration = Duration::from_secs(60);

/// A process the queue test's check started, by its recorded pid: killed with its group when
/// the test ends with it still running, so that a failing test leaves nothing behind.
struct Leftover(u32);

impl Drop for Leftover {
    fn drop(&mut self) {
        if !running(self.0) {
            return;
        }
        let group = format!("-{}", self.0);
        let _ = std::process::Command::new("kill")
            .args(["-KILL", "--", &group])
            .status();
    }
}

/// Whether process `pid` runs: it exists and is no zombie (`/proc/<pid>/stat`'s state `Z`).
fn running(pid: u32) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let state = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
    !state.is_some_and(|rest| rest.starts_with('Z'))
}

/// A queue runner SIGKILLed while its check runs (the M22 core design §5 takeover, C8): the
/// entry's check, a process group of its own, outlives the runner. The next queue command
/// (`queue wait`) starts a runner that takes the lane over: it kills that leftover group, runs
/// the check again (which now passes) without counting the killed one cancelled, and lands
/// the entry once; the store verifies clean.
///
/// ```text
///   queue run ── check #1: record pid, sleep ── SIGKILL the runner (check #1 still runs)
///   queue wait ── runner #2: kill check #1's group ── check #2: pass ── landed
/// ```
#[test]
fn queue_runner_sigkilled_mid_check_resumes() {
    use swarmops_repo::LocalRepo;
    use swarmops_repo::queue::{EntryId, EntryState};

    use crate::support::queue::{TARGET, checked, enqueued, landed_once, runner_gone};

    // 1. A check that records its pid, and sleeps the first time.
    let store = Store::init();
    let runs = store.tmp().join("check-runs");
    let mark = store.tmp().join("check-mark");
    let check = format!(
        "echo $$ >> '{runs}'; if [ ! -e '{mark}' ]; then touch '{mark}'; exec sleep {CHECK_SLEEP_S}; fi; exit 0",
        runs = runs.display(),
        mark = mark.display(),
    );
    let base = checked(&store, &check);
    let entries = enqueued(&store, &base, 1);

    // 2. A runner, killed once its check runs.
    let run = store.args(&agent(2), &["queue", "run", TARGET]);
    let mut runner = Child::spawn(&mut swarmops(&run, &[]));
    let first = check_pids(&runs, 1)[0];
    let _leftover = Leftover(first);
    recorded_group(&store, first);
    let (output, killed) = runner.finish(Instant::now());
    assert!(killed, "the runner ended before its check: {output:?}");
    assert_eq!(output.status.signal(), Some(SIGKILL), "{output:?}");
    assert!(running(first), "the check outlives its runner");

    // 3. The next queue command: the leftover check killed, the check run again, the entry
    //    landed.
    let waited = store.read(&["queue", "wait", &entries[0], "--timeout", "60"]);
    assert_eq!(waited.ok()["state"], "landed", "{waited}");
    runner_gone(&store);
    let deadline = Instant::now() + CHECK_WITHIN;
    while running(first) {
        assert!(Instant::now() < deadline, "check {first} still runs");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(check_pids(&runs, 2).len(), 2, "the check ran again");

    // 4. No cancel counted, one landing, a clean store.
    let repo = LocalRepo::open(camino::Utf8Path::new(store.path())).expect("open the store");
    let fold = repo.queue_fold(TARGET).expect("the queue");
    let id = EntryId::from_hex(&entries[0]).expect("an entry id");
    let entry = fold.entry(id).expect("the entry");
    assert_eq!(
        (entry.state, entry.cancelled),
        (EntryState::Landed, 0),
        "{entry:?}"
    );
    landed_once(&store, &base, &entries, "after the takeover");
    store.assert_clean("after the takeover");
}

/// Waits until a lane's `.groups` file (`meta/lanes/`) names `pid`'s group: the runner
/// records a check's group only after it started it, and a runner killed before that leaves a
/// group no takeover knows of.
fn recorded_group(store: &Store, pid: u32) {
    let lanes = Path::new(store.path()).join("meta/lanes");
    let deadline = Instant::now() + CHECK_WITHIN;
    loop {
        let files = fs::read_dir(&lanes).into_iter().flatten().flatten();
        let texts: Vec<String> = (files.map(|file| file.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "groups"))
            .filter_map(|path| fs::read_to_string(path).ok())
            .collect();
        let named = (texts.iter().flat_map(|text| text.lines()))
            .any(|line| line.split_whitespace().next() == Some(pid.to_string().as_str()));
        if named {
            return;
        }
        assert!(Instant::now() < deadline, "no lane records group {pid}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The kills [`check_record_sigkilled_records_once`] makes.
const CHECK_RECORD_KILLS: usize = 3;

/// The seed of the check record test's delays, apart from the other tests'.
const CHECK_RECORD_SEED: u64 = 0xc4ec_7e0d;

/// `check record` SIGKILLed at a seeded moment, then run again (M32-2): each round records
/// another result (`--summary run-<n>`); whatever the moment, the store verifies clean, the key
/// holds that round's record once, and the record a killed run reported is the one kept.
#[test]
fn check_record_sigkilled_records_once() {
    use crate::support::check::{REPORT, checked, records};

    // 1. A store whose main names `unit`, the report beside it, and a first record: the window.
    let store = Store::init();
    checked(&store);
    let report = store.tmp().join("report.json");
    fs::write(&report, REPORT).unwrap();
    let report = report.to_str().unwrap().to_owned();
    let line = |n: usize| {
        let summary = format!("run-{n}");
        let args = [
            "check",
            "record",
            "main",
            "unit",
            "--state",
            "passed",
            "--summary",
            &summary,
            "--report",
            &report,
        ];
        store.args(&agent(4), &args)
    };
    let start = Instant::now();
    let first = result_of(&swarmops(&line(0), &[]).output().unwrap().stdout).expect("a record");
    let mut window = u64::try_from(start.elapsed().as_micros()).expect("a short record");
    let key = first["key"].as_str().unwrap().to_owned();
    let mut rng = Rng::new(CHECK_RECORD_SEED);

    // 2. Each round: a record killed, then the same record again.
    let (mut killed, mut n) = (0, 0);
    while killed < CHECK_RECORD_KILLS {
        n += 1;
        assert!(
            n <= CHECK_RECORD_KILLS * LAND_RUNS_PER_KILL,
            "{killed} kills in {n} records"
        );
        let delay = Duration::from_micros(rng.next_u64() % window.max(1));
        let what = format!("seed {CHECK_RECORD_SEED:#x} record {n} delay {delay:?}");
        let reported = match kill_run(&line(n), delay) {
            Cut::Killed(reported) => {
                killed += 1;
                reported
            }
            Cut::Exited => {
                window -= window / WINDOW_SHRINK;
                None
            }
        };
        let again = swarmops(&line(n), &[]).output().unwrap();
        let again = result_of(&again.stdout).unwrap_or_else(|| panic!("{what}: {again:?}"));
        if let Some(reported) = reported {
            assert_eq!(
                reported["record"], again["record"],
                "{what}: the reported is kept"
            );
            assert_eq!(again["replayed"], true, "{what}");
        }

        // 3. Clean, and the round's record once under the key, after the rounds before it.
        store.assert_clean(&what);
        let held = records(store.path(), &key);
        let summaries: Vec<&str> = held.iter().map(|r| r.summary.as_str()).collect();
        let want: Vec<String> = (0..=n).map(|i| format!("run-{i}")).collect();
        assert_eq!(summaries, want, "{what}");
    }
    println!("check record: {killed} kills in {n} records, window {window} us");
}

/// The pids the check recorded in `runs`, once it holds at least `at_least` of them.
fn check_pids(runs: &Path, at_least: usize) -> Vec<u32> {
    let deadline = Instant::now() + CHECK_WITHIN;
    loop {
        let text = fs::read_to_string(runs).unwrap_or_default();
        let pids: Vec<u32> = (text.lines())
            .map(|line| line.trim().parse().expect("a pid"))
            .collect();
        if pids.len() >= at_least {
            return pids;
        }
        assert!(
            Instant::now() < deadline,
            "the check ran {} times",
            pids.len()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

/// The stand-in for ssh-keygen of the signing kill tests, the store whose commands run with it
/// and the key `name`, and the file that lists that key for `who` and marks `main` (M42-3). The
/// file is written by [`mark_signed`], once `main` exists.
fn signed_store(name: &str) -> (Store, swarmops_testkit::signer::FakeSigner) {
    let signer = swarmops_testkit::signer::FakeSigner::new();
    let key = signer.key(name);
    let tool = signer.path();
    let store = Store::init().with_env(&[
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ]);
    (store, signer)
}

/// Marks `main` in `store`'s signing file, the key `name` listed for `who`.
fn mark_signed(store: &Store, name: &str, who: &str) {
    let text = format!(
        "version = 1\n\n[[signer]]\nwho = \"{who}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
         [[target]]\nref = [\"main\"]\nland = \"lander\"\n",
        swarmops_testkit::signer::public_key(name)
    );
    fs::write(Path::new(store.path()).join("signing.toml"), text).expect("write signing.toml");
}

/// Waits until the stand-in has recorded a run: the kill point.
fn tool_started(signer: &swarmops_testkit::signer::FakeSigner) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while signer.calls().is_empty() {
        assert!(Instant::now() < deadline, "the tool never ran");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A marked queue's runner (M22-C3) SIGKILLed between its judgement and its publish: two
/// entries prepared, the first's attempt recorded passed and the second's failed, and `main`
/// signed too, so that the publish's signing tool, held, is the kill point. By then the runner has
/// judged both trees and recorded the failed entry's verdict and the tip's, and published
/// nothing: `main` is where it was, both entries are open and the store verifies clean. The next
/// run lands the first once and removes the second once. Every command runs at one
/// `SWARMOPS_TEST_NOW`.
#[test]
fn a_marked_queue_runner_killed_before_its_publish_lands_and_removes_once() {
    use crate::support::queue::{TARGET, enqueued, landed_and_removed, listed, marked, recorded};

    const RUNNER: &str = "swarmops/queue-runner";
    const NOW: &str = "1760000000";
    let signer = swarmops_testkit::signer::FakeSigner::new();
    let (tool, key) = (signer.path(), signer.key("runner"));
    let env = [
        (swarmops_ops::NOW_ENV, NOW),
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ];
    let store = Store::init().with_env(&env);
    let base = marked(&store);
    mark_signed(&store, "runner", RUNNER);
    let entries = enqueued(&store, &base, 2);
    let trees = recorded(&store, &["passed", "failed"], NOW);

    // 1. The runner, killed once its publish's tool has recorded its run.
    signer.hold();
    let run = store.args(&agent(2), &["queue", "run", TARGET]);
    let mut child = Child::spawn(&mut swarmops(&run, &env));
    tool_started(&signer);
    let (output, killed) = child.finish(Instant::now());
    assert!(killed, "the runner ended before its kill: {output:?}");
    assert_eq!(output.status.signal(), Some(SIGKILL), "{output:?}");
    signer.release();
    assert_eq!(main_head(&store), base, "nothing landed");
    // The lane held while the entries are read, so that `queue status` starts no runner.
    let lane = swarmops_store::LaneLock::try_acquire(&store.layout(), TARGET).unwrap();
    assert!(lane.is_some(), "the killed runner's lane is free");
    let open = listed(&store);
    assert!(
        open.iter()
            .all(|entry| entry["state"] != "landed" && entry["state"] != "removed"),
        "{open:?}"
    );
    drop(lane);
    store.assert_clean("after the kill");

    // 2. The next run converges: the first landed once, the second removed once.
    store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
    landed_and_removed(&store, &base, &entries, &trees[1], "after the kill");
    store.assert_clean("after the next run");
}

/// A marked queue's runner (M22-C3) SIGKILLed after it judged its tip passed and before its
/// publish (the publish's signing tool, held, is the kill point); then a `failed` result is
/// recorded for the tip's tree. The kill left no `passed` verdict standing for that tree, and the
/// next run does not land the entry: it removes it, `check_failed`. Every command runs at one
/// `SWARMOPS_TEST_NOW`.
#[test]
fn a_marked_queue_runner_killed_after_its_judgement_lands_nothing_failed_since() {
    use crate::support::queue::{TARGET, enqueued, listed, marked, recorded, recorder};

    const RUNNER: &str = "swarmops/queue-runner";
    const NOW: &str = "1760000000";
    let signer = swarmops_testkit::signer::FakeSigner::new();
    let (tool, key) = (signer.path(), signer.key("runner"));
    let env = [
        (swarmops_ops::NOW_ENV, NOW),
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ];
    let store = Store::init().with_env(&env);
    let base = marked(&store);
    mark_signed(&store, "runner", RUNNER);
    let entries = enqueued(&store, &base, 1);
    let trees = recorded(&store, &["passed"], NOW);

    // 1. The runner, killed once its publish's tool has recorded its run: it judged the tip.
    signer.hold();
    let run = store.args(&agent(2), &["queue", "run", TARGET]);
    let mut child = Child::spawn(&mut swarmops(&run, &env));
    tool_started(&signer);
    let (output, killed) = child.finish(Instant::now());
    assert!(killed, "the runner ended before its kill: {output:?}");
    assert_eq!(output.status.signal(), Some(SIGKILL), "{output:?}");
    signer.release();
    assert_eq!(main_head(&store), base, "nothing landed");

    // 2. A failed result for the tip's tree, the lane held so that the record starts no runner;
    //    no passed verdict stands for that tree.
    let lane = swarmops_store::LaneLock::try_acquire(&store.layout(), TARGET).unwrap();
    assert!(lane.is_some(), "the killed runner's lane is free");
    let args = [
        "check",
        "record",
        "--tree",
        trees[0].as_str(),
        "tests",
        "--state",
        "failed",
        "--summary",
        "failed since",
        "--completed-at",
        NOW,
    ];
    store.run_as(&recorder(), &args, &[]).ok();
    let open = listed(&store);
    let state = &open[0]["state"];
    assert!(state != "landed" && state != "removed", "{open:?}");
    assert_ne!(open[0]["verdict"], "passed", "{open:?}");
    drop(lane);
    store.assert_clean("after the kill");

    // 3. The next run: not landed, removed on the failure.
    store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
    let after = listed(&store);
    let entry = after.iter().find(|e| e["id"] == entries[0].as_str());
    let entry = entry.unwrap_or_else(|| panic!("not queued: {after:?}"));
    assert_eq!(entry["state"], "removed", "{entry}");
    assert_eq!(entry["removal"], "check_failed", "{entry}");
    assert_eq!(main_head(&store), base, "nothing landed");
    store.assert_clean("after the next run");
}

/// A land killed while its tool runs (M42-3) has moved nothing: `main` is where it was and the
/// store verifies clean; the same keyed land run again lands once, signed, on that head.
#[test]
fn a_land_killed_while_its_tool_runs_lands_once() {
    let (store, signer) = signed_store("lander");
    let t0 = store.commit(&agent(0), "base.txt", "the base\n", None);
    store
        .run_as(&agent(0), &["ref", "set", MAIN, &t0, "--create"], &[])
        .ok();
    let head = store.commit(&agent(0), "change.txt", "the change\n", Some(&t0));
    mark_signed(&store, "lander", &agent(1));

    // 1. The land, killed once its tool has recorded its run.
    signer.hold();
    let land = store.args(&agent(1), &["land", &head, "--key", "killed-signed-land"]);
    let (tool, key) = (signer.path(), signer.key("lander"));
    let env = [
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ];
    let mut child = Child::spawn(&mut swarmops(&land, &env));
    tool_started(&signer);
    let (output, killed) = child.finish(Instant::now());
    assert!(killed, "the land ended before its kill: {output:?}");
    assert_eq!(output.status.signal(), Some(SIGKILL), "{output:?}");
    signer.release();
    assert_eq!(main_head(&store), t0, "nothing moved");
    store.assert_clean("after the kill");

    // 2. Again: landed once, on t0, signed.
    let again = store.run_as(
        &agent(1),
        &["land", &head, "--key", "killed-signed-land"],
        &[],
    );
    let again = again.ok();
    assert_eq!(again["status"], "landed", "{again}");
    assert_eq!(again["rebased_onto"], t0.as_str(), "{again}");
    let log = store.read(&["log"]).ok();
    assert_eq!(log["entries"].as_array().unwrap().len(), 2, "{log}");
    assert_eq!(signer.calls().len(), 2, "signed again");
    store.assert_clean("after the land again");
}

/// A group land killed while its tool signs a link (M42-4) has landed none of its changes:
/// `main` is where it was and the store verifies clean; the same group run again lands all of
/// them once, each link signed.
#[test]
fn a_group_land_killed_while_its_tool_runs_lands_all_or_none() {
    let (store, signer) = signed_store("lander");
    let t0 = store.commit(&agent(0), "base.txt", "the base\n", None);
    store
        .run_as(&agent(0), &["ref", "set", MAIN, &t0, "--create"], &[])
        .ok();
    let one = store.commit(&agent(0), "one.txt", "one\n", Some(&t0));
    let two = store.commit(&agent(0), "two.txt", "two\n", Some(&t0));
    mark_signed(&store, "lander", &agent(1));

    // 1. The group, killed once its tool has recorded its first run.
    signer.hold();
    let group = store.args(&agent(1), &["land-group", &one, &two]);
    let (tool, key) = (signer.path(), signer.key("lander"));
    let env = [
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ];
    let mut child = Child::spawn(&mut swarmops(&group, &env));
    tool_started(&signer);
    let (output, killed) = child.finish(Instant::now());
    assert!(killed, "the group ended before its kill: {output:?}");
    assert_eq!(output.status.signal(), Some(SIGKILL), "{output:?}");
    signer.release();
    assert_eq!(main_head(&store), t0, "nothing moved");
    store.assert_clean("after the kill");

    // 2. Again: both landed once, on t0, each link signed.
    let again = store.run_as(&agent(1), &["land-group", &one, &two], &[]);
    let again = again.ok();
    assert_eq!(again["rebased_onto"], t0.as_str(), "{again}");
    let log = store.read(&["log"]).ok();
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "{log}");
    assert_eq!(signer.calls().len(), 3, "the killed run, and one per link");
    store.assert_clean("after the group again");
}

/// A queue runner killed while its tool signs the publish (M42-3) has landed nothing; the next
/// run lands each entry once, signed.
#[test]
fn a_queue_runner_killed_while_its_tool_runs_lands_each_once() {
    use crate::support::queue::{TARGET, checked, enqueued, landed_once, runner_gone};

    const RUNNER: &str = "swarmops/queue-runner";
    let (store, signer) = signed_store("runner");
    let base = checked(&store, "exit 0");
    mark_signed(&store, "runner", RUNNER);
    let entries = enqueued(&store, &base, 2);

    // 1. The runner, killed once its publish's tool has recorded its run.
    signer.hold();
    let run = store.args(&agent(2), &["queue", "run", TARGET]);
    let (tool, key) = (signer.path(), signer.key("runner"));
    let env = [
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ];
    let mut child = Child::spawn(&mut swarmops(&run, &env));
    tool_started(&signer);
    let (output, killed) = child.finish(Instant::now());
    assert!(killed, "the runner ended before its kill: {output:?}");
    assert_eq!(output.status.signal(), Some(SIGKILL), "{output:?}");
    signer.release();
    assert_eq!(main_head(&store), base, "nothing landed");
    store.assert_clean("after the kill");

    // 2. The next run lands them.
    store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
    runner_gone(&store);
    landed_once(&store, &base, &entries, "after the kill");
    store.assert_clean("after the next run");
}
