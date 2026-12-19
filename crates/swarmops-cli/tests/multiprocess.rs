//! Many `swarmops` processes on one store (operations spec §0; storage spec §3): the M1
//! acceptance tests for concurrency, through the real binary. Processes that crash in the middle
//! of a write are `crash.rs`'s.
//!
//! - Every child is the binary itself (`CARGO_BIN_EXE_swarmops`) with its own `--repo`, `--as`
//!   and environment; children that must race start together behind a barrier
//!   ([`Racers`]).
//! - Every test ends with `verify --deep` through the binary, and reads its `problems`.
//!
//! Each test owns its temp dirs, and the tests share nothing.

use std::any::Any;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use swarmops_core::{LeafKind, ObjectKind, RepoPath, Signature, hash_object};
use swarmops_repo::{Change, ChangeOp, CommitRequest, LocalRepo};
use swarmops_store::{Layout, MetaLock, RealFs};
use swarmops_testkit::fs::{Call, Watch, Watched};
use swarmops_testkit::stop::StopOnDrop;

use crate::support::{BIN, Racers, Run, Store, agent, retry_busy, run, run_bin_within, run_within};

/// How many children the commit tests race.
const COMMITTERS: usize = 8;

/// How many children race each round of the ref tests.
const RACERS: usize = 50;

/// How many operations [`main_moves`] reads a page.
const OP_LOG_PAGE: &str = "200";

/// The page of [`main_moves`]'s own test: small enough that main's first move is on page 2.
const SMALL_PAGE: &str = "2";

/// Who makes the changes the key test lands.
const ACTOR_KEY: &str = "test/agent";

/// How many rounds the ref tests race: in the `ref set` race the first creates main and each
/// other one moves it; the `commit --advance` race makes main first, and each round moves it.
const ROUNDS: u64 = 4;

// ---------------------------------------------------------------------------------------------
// Concurrent processes.
// ---------------------------------------------------------------------------------------------

/// The file that committer `n` puts, and its content.
fn own_file(n: usize) -> (String, String) {
    (
        format!("worker-{n}.txt"),
        format!("written by worker {n}\n"),
    )
}

/// Eight processes commit at once, each its own file: every commit returns, each changeset is
/// stored whole and numbered once, and the store verifies clean.
#[test]
fn eight_processes_commit_concurrently_all_persist() {
    let store = Store::init();
    let mut racers = Racers::new(store.tmp());
    for n in 0..COMMITTERS {
        let (path, content) = own_file(n);
        let changes = store.changes(&format!("worker-{n}"), &path, &content);
        let message = format!("worker {n}");
        let args = store.args(
            &agent(n),
            &["commit", "-m", &message, "--changes", &changes],
        );
        racers.spawn(&args, &[("SWARMOPS_RUN_ID", &format!("run-{n}"))]);
    }
    let ids: Vec<String> = racers
        .race()
        .iter()
        .map(|run| {
            let result = run.ok();
            assert_eq!(result["files_changed"], 1, "{run}");
            assert_eq!(result["blobs_written"], 1, "{run}");
            assert!(result.get("warnings").is_none(), "{run}");
            assert!(
                result.get("parent").is_none(),
                "no main yet, so a root: {run}"
            );
            result["changeset"].as_str().unwrap().to_owned()
        })
        .collect();
    let distinct: BTreeSet<&String> = ids.iter().collect();
    assert_eq!(distinct.len(), COMMITTERS, "{ids:?}");

    let mut seqs = Vec::new();
    for (n, id) in ids.iter().enumerate() {
        let shown = store.show(id);
        assert_eq!(shown["id"], id.as_str());
        let author = json!({"agent": agent(n), "run_id": format!("run-{n}")});
        assert_eq!(shown["author"], author, "{id}");
        let (path, content) = own_file(n);
        let changes = shown["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{shown}");
        assert_eq!(
            (&changes[0]["path"], &changes[0]["op"]),
            (&json!(path), &json!("put"))
        );
        let cat = store.read(&["cat", &format!("{id}:{path}")]).ok();
        assert_eq!(cat["content"], content);
        seqs.push(shown["seq"].as_u64().unwrap());
    }
    seqs.sort_unstable();
    let all: Vec<u64> = (0..).take(COMMITTERS).collect();
    assert_eq!(seqs, all, "each changeset is numbered once");
    assert_eq!(store.info()["changesets"], COMMITTERS);
    store.assert_clean("after the commits");
}

/// Eight processes commit the same file at once: its blob and the one root tree are written
/// by whichever process links them first, the others find them there or lose the no-clobber
/// link. Exactly one process counts the blob in `blobs_written`, the one whose link placed it.
/// One file holds the blob, linked once (no temp file still names it), no temp file is left
/// behind, and every changeset reads it back.
#[test]
fn blob_write_idempotent_across_processes() {
    let store = Store::init();
    let content = "the same bytes from every process\n".repeat(64);
    let changes = store.changes("shared", "shared.txt", &content);
    let mut racers = Racers::new(store.tmp());
    for n in 0..COMMITTERS {
        let args = store.args(&agent(n), &["commit", "-m", "same", "--changes", &changes]);
        racers.spawn(&args, &[("SWARMOPS_RUN_ID", &format!("run-{n}"))]);
    }
    let results: Vec<Value> = racers.race().iter().map(Run::ok).collect();
    let ids: BTreeSet<&str> = results
        .iter()
        .map(|result| result["changeset"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids.len(),
        COMMITTERS,
        "the authors differ, so the changesets do"
    );
    let roots: BTreeSet<&str> = results
        .iter()
        .map(|result| result["root"].as_str().unwrap())
        .collect();
    assert_eq!(roots.len(), 1, "one root tree: {roots:?}");
    let written: u64 = results
        .iter()
        .map(|result| result["blobs_written"].as_u64().unwrap())
        .sum();
    assert_eq!(
        written, 1,
        "exactly one process placed the blob: {results:?}"
    );

    let blob = hash_object(ObjectKind::Blob, content.as_bytes());
    let file = Layout::new(PathBuf::from(store.path())).object_path(blob);
    let meta = fs::metadata(&file).unwrap();
    assert!(meta.is_file(), "{file}", file = file.display());
    assert_eq!(
        meta.nlink(),
        1,
        "no temp file still links to {file}",
        file = file.display()
    );
    assert_eq!(
        store.object_files(),
        2 + COMMITTERS,
        "the blob, the tree and the changesets, each once"
    );
    assert_eq!(store.temp_files(), 0, "every temp file was removed");
    for id in &ids {
        let cat = store.read(&["cat", &format!("{id}:shared.txt")]).ok();
        assert_eq!(cat["blob"], blob.to_hex(), "{id}");
        assert_eq!(cat["content"], content.as_str(), "{id}");
    }
    store.assert_clean("after the commits");
}

/// Fifty processes race to move main, each to a changeset of its own, from what main names
/// now: in the first round they race to create it (`--create`), in each later round to move it
/// from the last winner (`--expect <its id>`). Every round exactly one wins (exit 0), and every
/// other one exits 4 with `E_CAS_MISMATCH`, whose `actual` is the winner, and main's reflog
/// gains one entry, the winner. main's history is then the winners, and its version counts the
/// rounds. The racers' commits are the setup of each round: one that meets `E_BUSY` (a lock wait
/// a loaded host stretched past its 10 s) runs again, as an agent's would ([`retry_busy`]); the
/// ref moves, the race itself, never do.
#[test]
fn fifty_processes_race_ref_set_exactly_one_wins_per_round() {
    let store = Store::init();
    let mut main: Option<String> = None;
    let mut winners = Vec::new();
    for round in 0..ROUNDS {
        // Each racer's changeset, on main as it is (none in the first round), made at once.
        let mut commits = Racers::new(store.tmp());
        let mut setups = Vec::with_capacity(RACERS);
        for racer in 0..RACERS {
            let changes = store.changes(
                &format!("round-{round}-racer-{racer}"),
                &format!("racer-{racer}.txt"),
                &format!("round {round}\n"),
            );
            let mut args = vec!["commit", "-m", "mine", "--changes", &changes];
            if let Some(main) = &main {
                args.extend(["--parent", main]);
            }
            let run_id = format!("round-{round}-racer-{racer}");
            let args = store.args(&agent(racer), &args);
            commits.spawn(&args, &[("SWARMOPS_RUN_ID", &run_id)]);
            setups.push((args, run_id));
        }
        let ids: Vec<String> = commits
            .race()
            .into_iter()
            .zip(&setups)
            .map(|(first, (args, run_id))| {
                let made = retry_busy(first, || run(args, &[("SWARMOPS_RUN_ID", run_id)]));
                made.ok()["changeset"].as_str().unwrap().to_owned()
            })
            .collect();

        let mut moves = Racers::new(store.tmp());
        for (racer, id) in ids.iter().enumerate() {
            let mut args = vec!["ref", "set", "main", id];
            match &main {
                Some(old) => args.extend(["--expect", old]),
                None => args.push("--create"),
            }
            moves.spawn(&store.args(&agent(racer), &args), &[]);
        }
        let runs = moves.race();
        let won: Vec<usize> = (0..RACERS).filter(|&r| runs[r].exit() == 0).collect();
        let [winner] = won[..] else {
            let shown: Vec<String> = runs.iter().map(ToString::to_string).collect();
            panic!(
                "round {round}: {} winners {won:?}:\n{}",
                won.len(),
                shown.join("\n")
            );
        };
        let new = ids[winner].as_str();
        let mut want = json!({"name": "main", "new": new, "already_applied": false});
        if let Some(old) = &main {
            want["old"] = json!(old);
        }
        assert_eq!(runs[winner].ok(), want, "round {round}");
        for (racer, run) in runs
            .iter()
            .enumerate()
            .filter(|&(racer, _)| racer != winner)
        {
            let error = run.err("E_CAS_MISMATCH");
            assert_eq!(
                (run.exit(), &error["retryable"]),
                (4, &json!(true)),
                "{run}"
            );
            let details = json!({"name": "main", "actual": new});
            assert_eq!(error["details"], details, "round {round}, racer {racer}");
        }
        main_moved(&store, new, round + 1, round);
        winners.push(new.to_owned());
        main = Some(new.to_owned());
    }

    let log = store.read(&["log"]).ok();
    let history: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    let newest_first: Vec<&str> = winners.iter().rev().map(String::as_str).collect();
    assert_eq!(
        history, newest_first,
        "main's first parents are the winners"
    );
    let racers = u64::try_from(RACERS).unwrap();
    assert_eq!(store.info()["changesets"], racers * ROUNDS);
    store.assert_clean("after the races");
}

/// Fifty processes race to publish on main with one call each, `commit --advance main` with
/// `--parent` the main they read: each round exactly one exits 0 with `advanced`, and every other
/// one exits 4 with `E_CAS_MISMATCH`, the winner as `actual` and `committed: false`, having
/// recorded nothing, so the store gains one changeset a round, not fifty as when each racer
/// commits and then runs `ref set`, and main's reflog one entry, the winner. main's history is
/// then the winners, its version counts the rounds, and the store verifies clean. main is made
/// first, by one publish alone: a racer that named no parent would build on main as it read it,
/// so one that read it after the winner's move would win too (as `--advance`'s long help says). A
/// racer that meets `E_BUSY` (a lock wait a loaded host stretched past its 10 s) runs again, as an
/// agent's would ([`retry_busy`]): it recorded nothing, and its run again, which names the parent
/// the winner moved main past, meets that move.
#[test]
fn fifty_processes_race_commit_advance_exactly_one_wins_per_round() {
    let store = Store::init();
    let changes = store.changes("first", "first.txt", "first\n");
    let first = [
        "commit",
        "-m",
        "first",
        "--changes",
        &changes,
        "--advance",
        "main",
    ];
    let first = store.args(&agent(0), &first);
    let made = retry_busy(run(&first, &[]), || run(&first, &[]));
    let mut main = made.ok()["changeset"].as_str().unwrap().to_owned();
    let mut winners = vec![main.clone()];
    for round in 0..ROUNDS {
        let mut racers = Racers::new(store.tmp());
        let mut publishes = Vec::with_capacity(RACERS);
        for racer in 0..RACERS {
            let changes = store.changes(
                &format!("round-{round}-racer-{racer}"),
                &format!("racer-{racer}.txt"),
                &format!("round {round}\n"),
            );
            let args = [
                "commit",
                "-m",
                "mine",
                "--changes",
                &changes,
                "--advance",
                "main",
                "--parent",
                &main,
            ];
            let run_id = format!("round-{round}-racer-{racer}");
            let args = store.args(&agent(racer), &args);
            racers.spawn(&args, &[("SWARMOPS_RUN_ID", &run_id)]);
            publishes.push((args, run_id));
        }
        let runs: Vec<Run> = racers
            .race()
            .into_iter()
            .zip(&publishes)
            .map(|(first, (args, run_id))| {
                retry_busy(first, || run(args, &[("SWARMOPS_RUN_ID", run_id)]))
            })
            .collect();
        let won: Vec<usize> = (0..RACERS).filter(|&r| runs[r].exit() == 0).collect();
        let [winner] = won[..] else {
            let shown: Vec<String> = runs.iter().map(ToString::to_string).collect();
            panic!(
                "round {round}: {} winners {won:?}:\n{}",
                won.len(),
                shown.join("\n")
            );
        };
        let result = runs[winner].ok();
        let new = result["changeset"].as_str().unwrap().to_owned();
        let want = json!({"name": "main", "old": main, "new": new, "already_applied": false});
        assert_eq!(result["advanced"], want, "round {round}");
        for (racer, run) in runs
            .iter()
            .enumerate()
            .filter(|&(racer, _)| racer != winner)
        {
            let error = run.err("E_CAS_MISMATCH");
            assert_eq!(
                (run.exit(), &error["retryable"]),
                (4, &json!(true)),
                "{run}"
            );
            let details = json!({"name": "main", "actual": new, "committed": false});
            assert_eq!(error["details"], details, "round {round}, racer {racer}");
        }
        assert_eq!(
            store.info()["changesets"],
            round + 2,
            "round {round}: the losers recorded nothing"
        );
        main_moved(&store, &new, round + 2, round);
        winners.push(new.clone());
        main = new;
    }

    let log = store.read(&["log"]).ok();
    let history: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    let newest_first: Vec<&str> = winners.iter().rev().map(String::as_str).collect();
    assert_eq!(
        history, newest_first,
        "main's first parents are the winners"
    );
    store.assert_clean("after the races");
}

/// Checks main after `round`: it names `winner` at `version`, and its reflog holds one entry per
/// version (so the round added exactly one), the newest the winner's.
fn main_moved(store: &Store, winner: &str, version: u64, round: u64) {
    // 1. The ref list's main.
    let refs = store.read(&["ref", "list"]).ok();
    let main_ref = json!([{"name": "main", "kind": "main", "target": winner, "version": version}]);
    assert_eq!(refs["refs"], main_ref, "round {round}");

    // 2. main's reflog: one entry more than before the round, the winner's on top.
    let moves = main_moves(store, OP_LOG_PAGE);
    let entries = u64::try_from(moves.len()).expect("a count");
    assert_eq!(entries, version, "round {round}: main's reflog grew by one");
    assert_eq!(
        moves[0], winner,
        "round {round}: its new entry is the winner"
    );
}

/// main's reflog, newest first: the new id of each of its moves in the op log, read `page`
/// operations at a time.
fn main_moves(store: &Store, page: &str) -> Vec<String> {
    let mut moves = Vec::new();
    let mut before: Option<String> = None;
    loop {
        // 1. One page of operations, below the last page's.
        let mut args = vec!["op", "log", "--limit", page];
        if let Some(before) = &before {
            args.extend(["--before", before]);
        }
        let page = store.read(&args).ok();
        let ops = page["ops"].as_array().expect("ops");

        // 2. Its moves of main.
        let ref_moves = ops
            .iter()
            .flat_map(|op| op["ref_moves"].as_array().expect("moves"));
        let of_main = ref_moves.filter(|moved| moved["name"] == "main");
        moves.extend(of_main.map(|moved| moved["new"].as_str().expect("an id").to_owned()));
        if page["truncated"] != true {
            return moves;
        }
        before = Some(ops.last().expect("an operation")["op"].to_string());
    }
}

/// [`main_moves`] reads past its first page: read 2 operations a page, main's first move sits on
/// the second page, below two commits that move no ref and above its first commit, and is listed
/// after the newer move.
#[test]
fn main_moves_reads_past_its_first_page() {
    let store = Store::init();
    let who = agent(0);

    // 1. Five operations, newest first: move to c3, c3, c2, move to c1, c1.
    let c1 = store.commit(&who, "a.txt", "1\n", None);
    store
        .run_as(&who, &["ref", "set", "main", &c1, "--create"], &[])
        .ok();
    let c2 = store.commit(&who, "a.txt", "2\n", Some(&c1));
    let c3 = store.commit(&who, "a.txt", "3\n", Some(&c2));
    let moved = ["ref", "set", "main", &c3, "--expect", &c1];
    store.run_as(&who, &moved, &[]).ok();

    // 2. Both moves, read over three pages.
    assert_eq!(main_moves(&store, SMALL_PAGE), [c3, c1]);
}

/// How many rounds [`same_key_two_targets_1000_rounds`] races.
const KEY_ROUNDS: usize = 1_000;

/// The targets the two landers of each round of [`same_key_two_targets_1000_rounds`] land on.
const KEY_TARGETS: [&str; 2] = ["main", "release/1"];

/// Two processes land the same change under the same key at once, one onto `main` and one onto
/// `release/1` (the M16 design §6): each of 1,000 rounds exactly one exits 0 with `landed`, and
/// the other is `E_INVALID_ARG` naming the winner's land and target, whether its walk found the
/// key or its publish did, under the lock. Each target's head is then its own winners' last land,
/// and the store verifies clean. A lander that meets `E_BUSY` runs again ([`retry_busy`]).
#[test]
#[ignore = "slow, ~300 s idle: 1,000 two-process rounds"]
fn same_key_two_targets_1000_rounds() {
    let store = Store::init();
    let t0 = store.commit(ACTOR_KEY, "a", "a\n", None);

    // Both targets start at `t0`: a commit moves no ref.
    for target in KEY_TARGETS {
        let create = ["ref", "set", target, &t0, "--create"];
        store.run_as(ACTOR_KEY, &create, &[]).ok();
    }
    let mut heads = [t0.clone(), t0.clone()];

    for round in 0..KEY_ROUNDS {
        // 1. The round's change on `t0`, landed onto both targets at once under one key.
        let head = store.commit(ACTOR_KEY, &format!("f{round}"), "f\n", Some(&t0));
        let key = format!("key-{round}");
        let mut landers = Racers::new(store.tmp());
        let setups: Vec<Vec<String>> = (KEY_TARGETS.iter())
            .enumerate()
            .map(|(n, target)| {
                let line = ["land", &head, "--key", &key, "--target", target];
                store.args(&agent(n), &line)
            })
            .collect();
        for args in &setups {
            landers.spawn(args, &[]);
        }
        let runs: Vec<Run> = (landers.race().into_iter())
            .zip(&setups)
            .map(|(first, args)| retry_busy(first, || run(args, &[])))
            .collect();

        // 2. One winner; the other names its land and its target.
        let won: Vec<usize> = (0..KEY_TARGETS.len())
            .filter(|&n| runs[n].exit() == 0)
            .collect();
        let [winner] = won[..] else {
            let shown: Vec<String> = runs.iter().map(ToString::to_string).collect();
            panic!("round {round}: winners {won:?}:\n{}", shown.join("\n"));
        };
        let landed = runs[winner].ok()["landed"].as_str().unwrap().to_owned();
        let error = runs[1 - winner].err("E_INVALID_ARG");
        let details = json!({"key": key, "landed": landed, "target": KEY_TARGETS[winner]});
        assert_eq!(error["details"], details, "round {round}");
        heads[winner] = landed;
    }

    // 3. Each target ends at its winners' last land.
    let refs = store.read(&["ref", "list"]).ok();
    for (target, head) in KEY_TARGETS.iter().zip(&heads) {
        let listed = (refs["refs"].as_array().unwrap().iter())
            .find(|listed| listed["name"] == *target)
            .expect("the target is listed");
        assert_eq!(listed["target"], head.as_str(), "{target}");
    }
    store.assert_clean("after the rounds");
}

/// The refs [`thousand_three_ref_txns_race_a_snapshot_reader`] moves together.
const TXN_REFS: [&str; 3] = ["release/a", "release/b", "release/c"];

/// How many transactions it makes.
const TXN_ROUNDS: usize = 1_000;

/// 1,000 `ref txn`s, each moving three release refs together from one changeset to the other,
/// race a reader that lists the refs over and over (the M18 design §7): every snapshot it reads
/// shows the three refs at one target, never a mix, and the store verifies clean.
#[test]
#[ignore = "slow, ~30 s: 1,000 three-ref transactions beside a reader"]
fn thousand_three_ref_txns_race_a_snapshot_reader() {
    let store = Store::init();
    let c1 = store.commit(ACTOR_KEY, "a", "1\n", None);
    let c2 = store.commit(ACTOR_KEY, "a", "2\n", Some(&c1));
    for name in TXN_REFS {
        let create = ["ref", "set", name, &c1, "--create"];
        store.run_as(ACTOR_KEY, &create, &[]).ok();
    }

    // Each listing's targets of the three refs, by name.
    let targets = |store: &Store| -> Vec<String> {
        let refs = store.read(&["ref", "list"]).ok();
        let refs = refs["refs"].as_array().unwrap();
        (TXN_REFS.iter())
            .map(|name| {
                let listed = refs.iter().find(|r| r["name"] == *name).expect("listed");
                listed["target"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    let done = AtomicBool::new(false);

    let reads = std::thread::scope(|scope| {
        // 1. The reader: every listing until the writer is done shows one target.
        let reader = scope.spawn(|| {
            let mut reads = 0_u64;
            while !done.load(Ordering::Acquire) {
                let seen = targets(&store);
                assert!(!mixed(&seen), "a mixed snapshot: {seen:?}");
                reads += 1;
            }
            reads
        });

        // 2. The writer: the three refs between c1 and c2, one transaction each round.
        let stop = StopOnDrop::new(&done);
        let (mut from, mut to) = (&c1, &c2);
        for round in 0..TXN_ROUNDS {
            let moves: Vec<String> = TXN_REFS
                .iter()
                .map(|n| format!("{n}={from}:{to}"))
                .collect();
            let mut line = vec!["ref", "txn"];
            for spec in &moves {
                line.extend(["--move", spec.as_str()]);
            }
            let run = store.run_as(ACTOR_KEY, &line, &[]);
            assert_eq!(
                run.ok()["moves"].as_array().unwrap().len(),
                3,
                "round {round}"
            );
            (from, to) = (to, from);
        }
        drop(stop);
        reader.join().expect("the reader saw no mixed snapshot")
    });

    // 3. The reader raced the writer, and every ref ends where the last transaction left it.
    assert!(reads > 10, "the reader read {reads} snapshots");
    assert_eq!(targets(&store), [c1.as_str(); 3]);
    store.assert_clean("after the transactions");

    // 4. The check's own: one ref moved alone is a mixed state.
    let alone = ["ref", "set", TXN_REFS[0], &c2, "--expect", &c1];
    store.run_as(ACTOR_KEY, &alone, &[]).ok();
    assert!(
        mixed(&targets(&store)),
        "one ref moved alone reads as mixed"
    );
}

/// Whether `targets` name more than one changeset.
fn mixed(targets: &[String]) -> bool {
    targets.iter().any(|t| *t != targets[0])
}

// ---------------------------------------------------------------------------------------------
// The harness's own deadlines.
// ---------------------------------------------------------------------------------------------

/// The message of a panic that `catch_unwind` caught. Cargo's alone, with the three tests that
/// catch one: under Rattle a panic ends the process.
#[cfg(panic = "unwind")]
fn panic_message(panic: Box<dyn Any + Send>) -> String {
    match panic.downcast::<String>() {
        Ok(message) => *message,
        Err(panic) => panic.downcast_ref::<&str>().map_or_else(
            || "a panic without a message".to_owned(),
            |m| (*m).to_owned(),
        ),
    }
}

/// Holds `store`'s writer lock, as a writer in another process would: a commit then waits, for
/// as long as the lock's timeout (10 s), for the lock.
fn hold_the_lock(store: &Store) -> MetaLock {
    let layout = Layout::new(PathBuf::from(store.path()));
    MetaLock::acquire(&layout, Duration::from_secs(10)).unwrap()
}

/// A run still going at its deadline is killed (SIGKILL), reaped, and fails the test with what
/// it printed; at its deadline, not at the end of its wait.
#[cfg(panic = "unwind")]
#[test]
fn a_run_past_its_deadline_is_killed_and_reported() {
    let store = Store::init();
    let lock = hold_the_lock(&store);
    let changes = store.changes("waits", "waits.txt", "waits for the lock\n");
    let args = store.args(&agent(0), &["commit", "-m", "waits", "--changes", &changes]);
    let started = Instant::now();
    let caught = panic::catch_unwind(|| run_within(&args, &[], Duration::from_millis(300)));
    let message = panic_message(caught.expect_err("a run past its deadline fails the test"));
    assert!(message.contains("past its deadline"), "{message}");
    assert!(message.contains("signal: 9"), "killed: {message}");
    let waited = started.elapsed();
    assert!(
        waited < Duration::from_secs(5),
        "killed at its deadline: {waited:?}"
    );
    drop(lock);
    store.assert_clean("after a commit killed while it waited for the lock");
}

/// A run is killed at its deadline however much of its input the child leaves unread: the input
/// is written while the deadline runs, not before it starts. Here the child, a commit waiting
/// for the lock, reads none of it, and it is more than a pipe holds (64 KiB on Linux), so a
/// write of all of it would block until the child ends.
#[cfg(panic = "unwind")]
#[test]
fn a_run_whose_input_goes_unread_is_killed_at_its_deadline() {
    let store = Store::init();
    let lock = hold_the_lock(&store);
    let changes = store.changes("waits", "waits.txt", "waits for the lock\n");
    let args = store.args(&agent(0), &["commit", "-m", "waits", "--changes", &changes]);
    let input = "x".repeat(1 << 20);
    let started = Instant::now();
    let caught =
        panic::catch_unwind(|| run_bin_within(BIN, &args, &[], &input, Duration::from_millis(300)));
    let message = panic_message(caught.expect_err("a run past its deadline fails the test"));
    assert!(message.contains("past its deadline"), "{message}");
    assert!(message.contains("signal: 9"), "killed: {message}");
    let waited = started.elapsed();
    assert!(
        waited < Duration::from_secs(5),
        "killed at its deadline: {waited:?}"
    );
    drop(lock);
    store.assert_clean("after a commit killed while it waited for the lock");
}

/// Racers still going at their deadline are killed and reaped, every one of them, though the
/// test fails at the first: none is left running, nor unreaped.
#[cfg(panic = "unwind")]
#[test]
fn racers_past_their_deadline_are_killed_and_reaped() {
    let store = Store::init();
    let lock = hold_the_lock(&store);
    let mut racers = Racers::new(store.tmp());
    for n in 0..3 {
        let changes = store.changes(&format!("waits-{n}"), &format!("{n}.txt"), "waits\n");
        let args = store.args(&agent(n), &["commit", "-m", "waits", "--changes", &changes]);
        racers.spawn(&args, &[]);
    }
    let pids = racers.pids();
    let started = Instant::now();
    let caught = panic::catch_unwind(AssertUnwindSafe(|| {
        racers.race_within(Duration::from_millis(300))
    }));
    let message = panic_message(caught.expect_err("racers past their deadline fail the test"));
    assert!(message.contains("past its deadline"), "{message}");
    let waited = started.elapsed();
    assert!(
        waited < Duration::from_secs(5),
        "killed at their deadline: {waited:?}"
    );
    for pid in pids {
        let proc = PathBuf::from(format!("/proc/{pid}"));
        assert!(!proc.exists(), "child {pid} is gone, reaped");
    }
    drop(lock);
    store.assert_clean("after commits killed while they waited for the lock");
}

/// A run still going at its deadline fails the test, where the panic is caught or not: the three
/// tests above in the one form both builds run.
#[test]
#[should_panic(expected = "past its deadline")]
fn a_run_past_its_deadline_fails_the_test() {
    let store = Store::init();
    let _lock = hold_the_lock(&store);
    let changes = store.changes("waits", "waits.txt", "waits for the lock\n");
    let args = store.args(&agent(0), &["commit", "-m", "waits", "--changes", &changes]);
    run_within(&args, &[], Duration::from_millis(300));
}

/// The same of a run whose input goes unread.
#[test]
#[should_panic(expected = "past its deadline")]
fn a_run_whose_input_goes_unread_fails_the_test_at_its_deadline() {
    let store = Store::init();
    let _lock = hold_the_lock(&store);
    let changes = store.changes("waits", "waits.txt", "waits for the lock\n");
    let args = store.args(&agent(0), &["commit", "-m", "waits", "--changes", &changes]);
    let input = "x".repeat(1 << 20);
    run_bin_within(BIN, &args, &[], &input, Duration::from_millis(300));
}

/// The same of racers.
#[test]
#[should_panic(expected = "past its deadline")]
fn racers_past_their_deadline_fail_the_test() {
    let store = Store::init();
    let _lock = hold_the_lock(&store);
    let mut racers = Racers::new(store.tmp());
    for n in 0..3 {
        let changes = store.changes(&format!("waits-{n}"), &format!("{n}.txt"), "waits\n");
        let args = store.args(&agent(n), &["commit", "-m", "waits", "--changes", &changes]);
        racers.spawn(&args, &[]);
    }
    racers.race_within(Duration::from_millis(300));
}

// ---------------------------------------------------------------------------------------------
// A failed index sync (storage spec §3, the batched sync).
// ---------------------------------------------------------------------------------------------

/// What makes the real filesystem's first `sync_data` of a file named `name` fail: what a
/// writeback error looks like to the store, reported once, to the next sync after it.
struct FailFirstSync {
    name: &'static str,
    failed: AtomicBool,
}

impl FailFirstSync {
    fn of(name: &'static str) -> Watched<FailFirstSync> {
        Watched(
            FailFirstSync {
                name,
                failed: AtomicBool::new(false),
            },
            RealFs::new(),
        )
    }
}

impl Watch for FailFirstSync {
    fn before(&self, call: &Call<'_>) -> io::Result<()> {
        let named = call
            .path()
            .file_name()
            .is_some_and(|name| name == self.name);
        if call.method == "sync_data" && named && !self.failed.swap(true, Ordering::SeqCst) {
            return Err(io::Error::other(format!(
                "injected: the writeback of {} failed",
                self.name
            )));
        }
        Ok(())
    }
}

/// A commit of one file, as the CLI makes it.
fn one_file_commit(path: &str, content: &str) -> CommitRequest {
    let who = agent(3);
    let signature = Signature::new(
        who.clone().into_bytes(),
        b"worker-3@test-swarm.swarmops.local".to_vec(),
        1_700_000_000,
        0,
        false,
    )
    .unwrap();
    CommitRequest::new(
        Vec::new(),
        vec![Change::new(
            RepoPath::new(path).unwrap(),
            ChangeOp::Put {
                kind: LeafKind::File,
                content: content.as_bytes().to_vec(),
            },
        )],
        signature.clone(),
        signature,
        b"in process".to_vec(),
        vec![("agent".to_owned(), who.into_bytes())],
        false,
        None,
    )
}

/// The 32nd commit past the checkpoint fails its batched index sync (made in this process
/// through a filesystem whose first sync of `ids.col` fails): it is committed all the same, and
/// its transaction cuts the index back to the records the checkpoint has passed, none here.
/// The store verifies clean, the changeset is found through the journal, and the next commit
/// through the binary appends the records again, syncs them and moves the checkpoint.
#[test]
fn the_next_commit_repairs_an_index_cut_back_after_a_failed_sync() {
    // Frames 0..=30 through the binary, past the checkpoint, which has passed none.
    const BEFORE: u64 = 31;
    let store = Store::init();
    for n in 0..BEFORE {
        store.commit(&agent(0), &format!("f{n}.txt"), &format!("{n}\n"), None);
    }
    let layout = Layout::new(PathBuf::from(store.path()));
    let ids_col = layout.meta_path("idx/ids.col");
    assert_eq!(fs::metadata(&ids_col).unwrap().len(), BEFORE * 32);

    let failing = Arc::new(FailFirstSync::of("ids.col"));
    let repo = LocalRepo::open_with_fs(Path::new(store.path()), Arc::clone(&failing) as _);
    let outcome = repo
        .unwrap()
        .commit(one_file_commit("in-process.txt", "x\n"))
        .unwrap();
    assert!(
        failing.failed.load(Ordering::SeqCst),
        "the sync of ids.col failed"
    );
    assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
    assert!(
        outcome.warnings[0].contains("injected"),
        "{}",
        outcome.warnings[0]
    );
    assert_eq!(
        fs::metadata(&ids_col).unwrap().len(),
        0,
        "cut back to the checkpoint"
    );
    assert_eq!(store.checkpoint(), 0, "the checkpoint did not move");
    let id = outcome.id.to_string();
    assert_eq!(store.show(&id)["seq"], BEFORE);
    store.assert_clean("after the failed sync");

    store.commit(&agent(0), "next.txt", "next\n", None);
    assert_eq!(fs::metadata(&ids_col).unwrap().len(), (BEFORE + 2) * 32);
    assert_eq!(store.checkpoint(), store.journal_len());
    assert_eq!(store.info()["changesets"], BEFORE + 2);
    assert_eq!(store.show(&id)["seq"], BEFORE);
    store.assert_clean("after the next commit");
}
