//! `so queue` (the M22 core design §6): the landing queue's commands run as the real binary on a
//! store whose `main` names a check, each envelope pinned as a golden.
//!
//! ```text
//!   so queue enqueue ──▶ entry durable ──▶ detached `so queue run main` (lane free)
//!                                              │ check in a workspace of its own
//!                                              ▼
//!   so queue wait ◀── poll, start a runner when none holds the lane ── main moved: landed
//! ```
//!
//! The check reads the candidate's tree: `bad` fails it, `slow` makes it sleep first.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use swarmops_ops::NOW_ENV;
use swarmops_store::LaneLock;
use swarmops_testkit::store::grant_checks;

use crate::mcp::{Names, Server};
use crate::ws::{AGENT, Lab, Out, run_in};

/// The repository's check: fails on `bad`, sleeps [`SLOW_S`] seconds on `slow`.
const CHECK: &str = "if [ -e slow ]; then sleep 3; fi; if [ -e bad ]; then exit 1; fi; exit 0";

/// How long a slow check sleeps, in seconds.
const SLOW_S: u64 = 3;

/// The most a test waits for an entry to land.
const LAND_WITHIN: Duration = Duration::from_secs(60);

/// A store whose `main` names [`CHECK`] as its check.
pub(crate) fn checked_lab() -> Lab {
    let lab = Lab::new();
    let config = json!({"check": {"argv": ["sh", "-c", CHECK], "timeout_s": 60}});
    lab.publish(".swarmops/workspaces.json", &config.to_string());
    lab
}

/// `main`'s head.
fn main_of(lab: &Lab) -> String {
    let resolved = lab.so(&["resolve", "main"]).ok();
    resolved["id"].as_str().expect("an id").to_owned()
}

/// A change on `main`'s head putting `content` at `path`, on no ref: its changeset id.
pub(crate) fn change(lab: &Lab, path: &str, content: &str) -> String {
    let main = main_of(lab);
    lab.store.commit(AGENT, path, content, Some(&main))
}

/// `queue enqueue main --head <head>`, then `extra`.
fn enqueue(lab: &Lab, head: &str, extra: &[&str]) -> Out {
    let mut line = vec!["queue", "enqueue", "main", "--head", head];
    line.extend(extra);
    lab.so(&line)
}

/// Polls `queue status --entry <entry>` until the entry's state is `state`.
pub(crate) fn wait_for_state(lab: &Lab, entry: &str, state: &str) {
    let deadline = Instant::now() + LAND_WITHIN;
    loop {
        let status = lab.so(&["queue", "status", "--entry", entry]).ok();
        if status["entries"][0]["state"] == state {
            return;
        }
        assert!(Instant::now() < deadline, "{entry} never {state}: {status}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `out`'s envelope with what changes from run to run named by `names`, and `elapsed_ms`
/// pinned.
fn golden(names: &mut Names, out: &Out) -> Value {
    names.redact(out.envelope())
}

/// The landing queue's commands each print their envelope (K24): an enqueue with a key, a
/// second one withdrawn while the first is checked, the first waited for until it lands, then
/// both listed.
#[test]
fn queue_commands_golden() {
    // 1. Two changes, the first slow to check.
    let lab = checked_lab();
    let mut names = Names::default();
    names.add(lab.store.tmp().to_str().expect("UTF-8"), "[tmp]");
    names.add(&main_of(&lab), "[main]");
    let first = change(&lab, "slow", "1\n");
    let second = change(&lab, "second.txt", "2\n");
    names.add(&first, "[first]");
    names.add(&second, "[second]");

    // 2. The first queued with a key; once it is checked, the second queued and withdrawn.
    let queued = enqueue(&lab, &first, &["--key", "k-1"]);
    let entry = queued.ok()["entry"]["id"].as_str().unwrap().to_owned();
    names.add(&entry, "[entry1]");
    wait_for_state(&lab, &entry, "checking");
    let other = enqueue(&lab, &second, &[]);
    let other_id = other.ok()["entry"]["id"].as_str().unwrap().to_owned();
    names.add(&other_id, "[entry2]");
    let withdrawn = lab.so(&["queue", "withdraw", &other_id]);

    // 3. The first waited for, then both listed.
    let waited = lab.so(&["queue", "wait", &entry, "--timeout", "60"]);
    let landed = waited.ok()["landed"].as_str().unwrap().to_owned();
    names.add(&landed, "[landed]");
    let status = lab.so(&["queue", "status", "main"]);
    let steps: Vec<Value> = [&queued, &other, &withdrawn, &waited, &status]
        .iter()
        .map(|out| golden(&mut names, out))
        .collect();
    insta::assert_json_snapshot!(steps);
}

/// `queue wait` past its timeout with the entry still being checked: `E_QUEUE_WAIT_TIMEOUT`,
/// exit 4, retryable; waiting again sees it land.
#[test]
fn queue_wait_times_out_retryable() {
    let lab = checked_lab();
    let head = change(&lab, "slow", "1\n");
    let entry = enqueue(&lab, &head, &[]).ok()["entry"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. One second is shorter than the check.
    let started = Instant::now();
    let out = lab.so(&["queue", "wait", &entry, "--timeout", "1"]);
    let error = out.err("E_QUEUE_WAIT_TIMEOUT", 4);
    assert!(started.elapsed() < Duration::from_secs(SLOW_S), "{out}");
    assert_eq!(error["retryable"], true, "{out}");
    assert_eq!(error["details"]["entry"], entry.as_str(), "{out}");
    assert!(
        ["waiting", "checking"].contains(&error["details"]["state"].as_str().unwrap()),
        "{out}"
    );

    // 2. Again, long enough.
    let again = lab.so(&["queue", "wait", &entry, "--timeout", "60"]);
    assert_eq!(again.ok()["state"], "landed", "{again}");
}

/// `queue wait` on an entry whose check fails ends as soon as it is removed, with the removal's
/// error (reason `check_failed`), not at its timeout and not as a retryable timeout.
#[test]
fn queue_wait_reports_removal() {
    let lab = checked_lab();
    let head = change(&lab, "bad", "1\n");
    let entry = enqueue(&lab, &head, &[]).ok()["entry"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let started = Instant::now();
    let out = lab.so(&["queue", "wait", &entry, "--timeout", "60"]);
    assert!(started.elapsed() < LAND_WITHIN, "{out}");
    let envelope = out.envelope();
    assert_eq!(envelope["ok"], false, "{out}");
    assert_ne!(envelope["error"]["code"], "E_QUEUE_WAIT_TIMEOUT", "{out}");
    assert_ne!(out.exit, 4, "{out}");
    assert_eq!(
        envelope["error"]["details"]["reason"], "check_failed",
        "{out}"
    );
    assert_eq!(
        envelope["error"]["details"]["entry"],
        entry.as_str(),
        "{out}"
    );
}

/// A second `queue run` while a runner holds the lane exits 0 at once, its check still running.
#[test]
fn a_second_runner_exits_at_once() {
    // 1. An entry whose check sleeps: the runner the enqueue started holds the lane.
    let lab = checked_lab();
    let head = change(&lab, "slow", "1\n");
    let entry = enqueue(&lab, &head, &[]).ok()["entry"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for_state(&lab, &entry, "checking");

    // 2. Another runner: done well before the check is.
    let started = Instant::now();
    let out = lab.so(&["queue", "run", "main"]);
    assert_eq!(out.exit, 0, "{out}");
    assert!(started.elapsed() < Duration::from_secs(SLOW_S), "{out}");
    assert_eq!(out.ok()["entries"][0]["state"], "checking", "{out}");

    // 3. The first runner lands it.
    let waited = lab.so(&["queue", "wait", &entry, "--timeout", "60"]);
    assert_eq!(waited.ok()["state"], "landed", "{waited}");
}

/// `queue enqueue` alone lands its entry (K26): no `run`, no `wait`, no daemon; only reads of
/// `main` follow, which start nothing.
#[test]
fn an_enqueued_entry_lands_without_a_driver() {
    let lab = checked_lab();
    let head = change(&lab, "landed.txt", "1\n");
    enqueue(&lab, &head, &[]).ok();

    let deadline = Instant::now() + LAND_WITHIN;
    loop {
        let read = lab.so(&["cat", "main:landed.txt"]);
        if read.exit == 0 {
            assert_eq!(read.ok()["content"], "1\n", "{read}");
            break;
        }
        assert!(Instant::now() < deadline, "never landed: {read}");
        std::thread::sleep(Duration::from_millis(100));
    }
    lab.store.assert_clean("after the land");
}

/// M22-C1: on a `main` that `rules.toml` marks, with no check in the repository's files, the
/// queue prepares each entry's attempt and runs nothing: both entries are `checking` with a
/// candidate and a tree, the second's candidate on the first's, the attempt writes out as a
/// workspace holding both changes, and its tree's results are `pending` with `tests` missing.
/// Every invocation has the same `SWARMOPS_TEST_NOW`.
#[test]
fn marked_queue_prepares_attempts() {
    // 1. A store whose `main` is marked and which holds no check; two changes on it.
    let lab = Lab::new();
    grant_checks(lab.path(), AGENT);
    let rules = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";
    std::fs::write(Path::new(lab.path()).join("rules.toml"), rules).unwrap();
    let now = "1760000000";
    let run = |args: &[&str]| {
        let mut line = vec!["--repo", lab.path(), "--as", AGENT];
        line.extend(args);
        run_in(lab.store.tmp(), &[(NOW_ENV, now)], &line, None)
    };
    let first = change(&lab, "one.txt", "1\n");
    let second = change(&lab, "two.txt", "2\n");

    // 2. Both enqueued with no check to run; the runner prepares them and returns.
    for head in [&first, &second] {
        let queued = run(&["queue", "enqueue", "main", "--head", head]);
        assert_eq!(queued.ok()["entry"]["state"], "waiting", "{queued}");
    }
    let ran = run(&["queue", "run", "main"]);
    ran.ok();

    // 3. Each entry is checking, with its candidate and tree; the detached runners the enqueues
    //    started finish what is left, so look until both are prepared.
    let deadline = Instant::now() + LAND_WITHIN;
    let entries = loop {
        let status = run(&["queue", "status", "main"]).ok();
        let entries = status["entries"].as_array().unwrap().clone();
        if entries.len() == 2 && entries.iter().all(|e| e["candidate"].is_string()) {
            break entries;
        }
        assert!(Instant::now() < deadline, "never prepared: {status}");
        std::thread::sleep(Duration::from_millis(100));
    };
    for entry in &entries {
        assert_eq!(entry["state"], "checking", "{entry}");
        assert!(entry["tree"].is_string(), "{entry}");
        assert!(entry.get("verdict").is_none(), "{entry}");
        assert_eq!(entry["enqueued_by"], AGENT, "{entry}");
    }
    let (one, two) = (&entries[0], &entries[1]);
    let candidate = |entry: &Value| entry["candidate"].as_str().unwrap().to_owned();
    let parents = |id: &str| run(&["show", id]).ok()["parents"].clone();
    assert_eq!(parents(&candidate(two)), json!([candidate(one)]));

    // 4. The attempt written out: both changes on `main`'s files.
    let dir = lab.beside("probe");
    let at = dir.to_str().unwrap();
    let made = run(&[
        "ws",
        "create",
        "probe",
        "--path",
        at,
        "--base",
        &candidate(two),
        "--all",
    ]);
    assert_eq!(made.ok()["created"], true, "{made}");
    for (name, text) in [
        ("one.txt", "1\n"),
        ("two.txt", "2\n"),
        ("README.md", "# acme\n"),
    ] {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
    }

    // 5. Its results: nothing recorded, so `tests` is missing and the verdict pending.
    let tree = two["tree"].as_str().unwrap();
    let status = run(&["check", "status", "--tree", tree, "--target", "main"]).ok();
    assert_eq!(status["verdict"], "pending", "{status}");
    assert_eq!(status["checks"][0]["name"], "tests", "{status}");
    assert_eq!(status["checks"][0]["state"], "missing", "{status}");
}

/// M22-C3: a store whose `main` `rules.toml` marks, requiring `tests`, which `main`'s
/// `.swarmops/checks.toml` defines (the queue runs no check: nothing reads `workspaces.json`), and
/// whose access file grants [`AGENT`]; every command it runs has the same
/// `SWARMOPS_TEST_NOW`, which the runners they start inherit.
struct Marked {
    lab: Lab,
}

/// The time every command of a [`Marked`] store runs at, and its results complete at.
const MARKED_NOW: &str = "1760000000";

impl Marked {
    fn new() -> Marked {
        let lab = Lab::new();
        let checks = "version = 1\n[check.tests]\nargv = [\"true\"]\n";
        lab.publish(".swarmops/checks.toml", checks);
        grant_checks(lab.path(), AGENT);
        let rules = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";
        std::fs::write(Path::new(lab.path()).join("rules.toml"), rules).unwrap();
        Marked { lab }
    }

    /// `args` as [`AGENT`], on the store, at [`MARKED_NOW`].
    fn run(&self, args: &[&str]) -> Out {
        let mut line = vec!["--repo", self.lab.path(), "--as", AGENT];
        line.extend(args);
        run_in(self.lab.store.tmp(), &[(NOW_ENV, MARKED_NOW)], &line, None)
    }

    /// `f`, with `main`'s lane held by this process: no command it runs starts a runner, so
    /// only the test's own `queue run` moves the queue.
    fn quiet<T>(&self, f: impl FnOnce() -> T) -> T {
        let lane = LaneLock::try_acquire(&self.lab.store.layout(), "main").unwrap();
        assert!(lane.is_some(), "no runner holds the lane");
        let out = f();
        drop(lane);
        out
    }

    /// Blocks until no runner holds `main`'s lane: one a command started has ended.
    fn runner_gone(&self) {
        let deadline = Instant::now() + LAND_WITHIN;
        while LaneLock::try_acquire(&self.lab.store.layout(), "main")
            .unwrap()
            .is_none()
        {
            assert!(Instant::now() < deadline, "a runner never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A change putting `path` on `main`'s head, enqueued with no runner started: its entry.
    fn enqueue(&self, path: &str) -> String {
        let head = change(&self.lab, path, "x\n");
        self.quiet(|| {
            let queued = self.run(&["queue", "enqueue", "main", "--head", &head]);
            queued.ok()["entry"]["id"].as_str().unwrap().to_owned()
        })
    }

    /// `queue run main`, synchronously: its listing of `main`'s queue.
    fn queue_run(&self) -> Value {
        self.run(&["queue", "run", "main"]).ok()
    }

    /// `main`'s entries, listed with no runner started.
    fn entries(&self) -> Vec<Value> {
        self.quiet(|| {
            let status = self.run(&["queue", "status", "main"]).ok();
            status["entries"].as_array().unwrap().clone()
        })
    }

    /// `check record --tree <tree> tests --state <state>`, completed at [`MARKED_NOW`].
    fn record(&self, tree: &str, state: &str) -> Out {
        self.run(&[
            "check",
            "record",
            "--tree",
            tree,
            "tests",
            "--state",
            state,
            "--summary",
            "ok",
            "--completed-at",
            MARKED_NOW,
        ])
    }

    /// What `main` names.
    fn main(&self) -> String {
        self.run(&["resolve", "main"]).ok()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// M22-C3: on a marked `main`, a prepared entry lands once its attempt's result is recorded
/// passed: the next `queue run` lands it, `main` names its candidate, and `queue wait` with no
/// time to wait answers it landed.
#[test]
fn marked_entry_lands_after_its_result_is_recorded() {
    let m = Marked::new();
    let entry = m.enqueue("one.txt");
    m.queue_run();
    let listed = m.entries();
    let tree = listed[0]["tree"].as_str().unwrap().to_owned();
    let candidate = listed[0]["candidate"].as_str().unwrap().to_owned();

    m.quiet(|| m.record(&tree, "passed")).ok();
    let ran = m.queue_run();

    assert_eq!(ran["entries"][0]["state"], "landed", "{ran}");
    assert_eq!(m.main(), candidate);
    let waited = m.run(&["queue", "wait", &entry, "--timeout", "0"]);
    assert_eq!(waited.ok()["landed"], candidate.as_str(), "{waited}");
}

/// M22-C3: an entry whose attempt's result is recorded failed is removed by the next run:
/// `queue wait` answers `E_CHECK_FAILED`, reason `check_failed`, naming the check `tests`.
#[test]
fn marked_entry_with_a_failed_result_is_removed() {
    let m = Marked::new();
    let entry = m.enqueue("one.txt");
    let base = m.main();
    m.queue_run();
    let tree = m.entries()[0]["tree"].as_str().unwrap().to_owned();

    m.quiet(|| m.record(&tree, "failed")).ok();
    m.queue_run();

    let waited = m.run(&["queue", "wait", &entry, "--timeout", "0"]);
    let envelope = waited.envelope();
    assert_eq!(envelope["error"]["code"], "E_CHECK_FAILED", "{waited}");
    let details = &envelope["error"]["details"];
    assert_eq!(details["reason"], "check_failed", "{waited}");
    assert_eq!(details["check"], "tests", "{waited}");
    assert_eq!(details["tree"], tree.as_str(), "{waited}");
    assert_eq!(m.main(), base, "main unmoved");
}

/// M22-C3: `check record` starts the queue's runner: after the record of the last result, and
/// no other command that starts one (`resolve` does not), the entry lands.
#[test]
fn check_record_starts_the_runner() {
    let m = Marked::new();
    m.enqueue("one.txt");
    m.queue_run();
    let listed = m.entries();
    let tree = listed[0]["tree"].as_str().unwrap().to_owned();
    let candidate = listed[0]["candidate"].as_str().unwrap().to_owned();

    let recorded = m.record(&tree, "passed");
    assert!(recorded.ok()["record"].is_string(), "{recorded}");

    // The result is recorded: what follows is decided, and only the runner moves `main`.
    let deadline = Instant::now() + LAND_WITHIN;
    while m.main() != candidate {
        assert!(Instant::now() < deadline, "the record started no runner");
        std::thread::sleep(Duration::from_millis(50));
    }
    m.runner_gone();
}

/// M22-C3: two entries stacked; a passed result for the second's attempt alone lands both in
/// one publish: its tree holds the first's change too.
#[test]
fn stacked_entries_land_together() {
    let m = Marked::new();
    m.enqueue("one.txt");
    m.enqueue("two.txt");
    m.queue_run();
    let listed = m.entries();
    let tree = listed[1]["tree"].as_str().unwrap().to_owned();
    let second = listed[1]["candidate"].as_str().unwrap().to_owned();
    let first = listed[0]["candidate"].as_str().unwrap().to_owned();

    m.quiet(|| m.record(&tree, "passed")).ok();
    let ran = m.queue_run();

    let entries = ran["entries"].as_array().unwrap();
    assert!(entries.iter().all(|e| e["state"] == "landed"), "{ran}");
    assert_eq!(m.main(), second);
    let parents = m.run(&["show", &second]).ok()["parents"].clone();
    assert_eq!(parents, json!([first]));
}

/// M22-C3: `check_record` through `swarmops mcp` starts the runner too: the entry lands, seen by
/// `queue_wait` calls that wait no time (`timeout_s` 0); the record's answer is the record's.
#[test]
fn mcp_check_record_lands_the_entry() {
    let m = Marked::new();
    let entry = m.enqueue("one.txt");
    m.queue_run();
    let listed = m.entries();
    let tree = listed[0]["tree"].as_str().unwrap().to_owned();
    let candidate = listed[0]["candidate"].as_str().unwrap().to_owned();

    let args = ["--repo", m.lab.path(), "--as", AGENT];
    let mut server = Server::start(&args, &[(NOW_ENV, MARKED_NOW)]);
    server.initialize();
    let completed: i64 = MARKED_NOW.parse().unwrap();
    let record = json!({
        "tree": tree, "check": "tests", "state": "passed", "summary": "ok",
        "completed_at": completed,
    });
    let recorded = server.ok("check_record", record);
    assert!(recorded["result"]["record"].is_string(), "{recorded}");

    let deadline = Instant::now() + LAND_WITHIN;
    loop {
        let waited = server.call("queue_wait", json!({"entry": entry, "timeout_s": 0}));
        if waited.envelope["ok"] == true {
            assert_eq!(waited.envelope["result"]["landed"], candidate.as_str());
            break;
        }
        let code = &waited.envelope["error"]["code"];
        assert_eq!(code, "E_QUEUE_WAIT_TIMEOUT", "{}", waited.envelope);
        assert!(Instant::now() < deadline, "never landed");
        std::thread::sleep(Duration::from_millis(50));
    }
    m.runner_gone();
}

/// The queue's publish onto a target `signing.toml` marks (M42-3): signed by the runner,
/// `swarmops/queue-runner`, once per link of the green prefix, outside the writer lock.
mod signed {
    use std::path::Path;

    use camino::Utf8Path;
    use swarmops_core::{ChangesetId, ObjectId};
    use swarmops_repo::LocalRepo;
    use swarmops_store::LaneLock;
    use swarmops_testkit::signer::{FakeSigner, public_key};

    use crate::support::queue::{TARGET, checked, enqueued, landed_once, listed};
    use crate::support::{Store, agent};

    /// The runner's identity.
    const RUNNER: &str = "swarmops/queue-runner";

    /// A store whose `main` names a check that appends a line to `checks.log` in its temp dir,
    /// every command run with the stand-in for ssh-keygen and the key `runner`; `main`'s head.
    fn store(signer: &FakeSigner) -> (Store, String) {
        let key = signer.key("runner");
        let tool = signer.path();
        let env = [
            ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
            ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
        ];
        let store = Store::init().with_env(&env);
        let log = store.tmp().join("checks.log");
        let check = format!("echo checked >> '{}'", log.display());
        let base = checked(&store, &check);
        (store, base)
    }

    /// Writes `signing.toml` with `body` after its version.
    fn file(store: &Store, body: &str) {
        let text = format!("version = 1\n\n{body}");
        std::fs::write(Path::new(store.path()).join("signing.toml"), text).unwrap();
    }

    /// The runner's key listed, and `main` signed by its lander.
    fn marked(store: &Store) {
        file(
            store,
            &format!(
                "[[signer]]\nwho = \"{RUNNER}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
                 [[target]]\nref = [\"main\"]\nland = \"lander\"\n",
                public_key("runner")
            ),
        );
    }

    /// How many checks have run.
    fn checks(store: &Store) -> usize {
        let log = store.tmp().join("checks.log");
        std::fs::read_to_string(log).map_or(0, |text| text.lines().count())
    }

    /// The stored changeset `hex`.
    fn changeset(store: &Store, hex: &str) -> swarmops_core::Changeset {
        let repo = LocalRepo::open(Utf8Path::new(store.path())).unwrap();
        let id = ChangesetId::new(ObjectId::from_hex(hex).unwrap());
        repo.changeset(id).unwrap().unwrap().changeset
    }

    /// The rounds run no tool; the publish runs it once per link, and each entry's Landed names
    /// a signed changeset, made by the runner.
    #[test]
    fn a_queue_publish_signs_the_green_prefix() {
        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        marked(&store);
        let entries = enqueued(&store, &base, 2);
        assert!(signer.calls().is_empty(), "an enqueue runs no tool");

        store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
        landed_once(&store, &base, &entries, "a signed publish");
        assert_eq!(signer.calls().len(), entries.len(), "one run per link");
        for entry in listed(&store) {
            let cs = changeset(&store, entry["landed"].as_str().unwrap());
            assert!(cs.extra_headers.iter().any(|(key, _)| key == b"gpgsig"));
            assert!(cs.metadata.iter().any(|(key, _)| key == "git.oid"));
        }
        store.assert_clean("after the signed publish");
    }

    /// A runner whose key the file lists as OpenPGP is signed for by `gpg`: each link is signed
    /// and checked once, and the rounds and the enqueue run no tool.
    #[test]
    fn a_queue_publish_signs_with_gpg() {
        let gpg = swarmops_testkit::gpg::FakeGpg::new();
        let fingerprint = gpg.key("runner");
        let tool = gpg.path();
        let env = [("SWARMOPS_GPG", tool.to_str().unwrap())];
        let store = Store::init().with_env(&env);
        let log = store.tmp().join("checks.log");
        let check = format!("echo checked >> '{}'", log.display());
        let base = checked(&store, &check);
        file(
            &store,
            &format!(
                "[[signer]]\nwho = \"{RUNNER}\"\nformat = \"openpgp\"\nkey = \"{fingerprint}\"\n\n\
                 [[target]]\nref = [\"main\"]\nland = \"lander\"\n"
            ),
        );
        let entries = enqueued(&store, &base, 2);
        assert!(gpg.calls().is_empty(), "an enqueue runs no tool");

        store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
        landed_once(&store, &base, &entries, "a publish signed with gpg");
        assert_eq!(
            gpg.calls().len(),
            2 * entries.len(),
            "a sign and a check for each link"
        );
        for entry in listed(&store) {
            let cs = changeset(&store, entry["landed"].as_str().unwrap());
            let header = cs.extra_headers.iter().find(|(key, _)| key == b"gpgsig");
            let (_, armor) = header.expect("a gpgsig header");
            assert!(armor.starts_with(b"-----BEGIN PGP SIGNATURE-----"));
        }
        store.assert_clean("after the publish signed with gpg");
    }

    /// A tool that fails at the publish ends `queue run` with `signing_failed`: the entries stay
    /// open with their verdicts and `main` where it was; a second run with a working tool lands
    /// them and runs no check again.
    #[test]
    fn a_queue_publish_whose_tool_fails_moves_nothing() {
        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        marked(&store);
        let entries = enqueued(&store, &base, 2);

        signer.fail(1);
        let failed = store.run_as(&agent(2), &["queue", "run", TARGET], &[]);
        let envelope = failed.err("E_POLICY_DENIED");
        assert_eq!(envelope["details"]["reason"], "signing_failed", "{failed}");
        assert_eq!(store.show(TARGET)["id"], base.as_str());
        // The lane held while the entries are read, so that `queue status` starts no runner.
        let lane = LaneLock::try_acquire(&store.layout(), TARGET).unwrap();
        assert!(lane.is_some(), "the failed run ended");
        let open = |entry: &serde_json::Value| entry["state"] == "waiting";
        let entries_now = listed(&store);
        assert!(entries_now.iter().all(open), "{entries_now:?}");
        drop(lane);
        let checked = checks(&store);
        assert!(checked > 0, "the round checked before its publish");

        // A second failing run finds the verdicts and checks nothing: its publish writes no
        // frame.
        signer.fail(1);
        let journal = store.journal_len();
        let again = store.run_as(&agent(2), &["queue", "run", TARGET], &[]);
        let envelope = again.err("E_POLICY_DENIED");
        assert_eq!(envelope["details"]["reason"], "signing_failed", "{again}");
        assert_eq!(store.journal_len(), journal, "no frame");

        store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
        landed_once(&store, &base, &entries, "the second run");
        assert_eq!(checks(&store), checked, "no check ran again");
    }

    /// An enqueue onto a marked target whose runner the file lists no key for is refused, and
    /// nothing waits for a runner that cannot publish.
    #[test]
    fn an_enqueue_onto_a_target_the_runner_cannot_sign_is_refused() {
        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        file(&store, "[[target]]\nref = [\"main\"]\nland = \"lander\"\n");
        let head = store.commit(&agent(1), "c.txt", "c\n", Some(&base));
        let args = ["queue", "enqueue", TARGET, "--head", head.as_str()];
        let refused = store.run_as(&agent(1), &args, &[]);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(
            envelope["details"]["reason"], "signer_not_listed",
            "{refused}"
        );
        assert_eq!(envelope["details"]["identity"], RUNNER);
        assert!(listed(&store).is_empty(), "no entry was made");
    }

    /// A target the store signs is refused at the enqueue until the store can sign.
    #[test]
    fn a_queue_on_a_store_signed_target_is_refused_until_m42_7() {
        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        file(
            &store,
            &format!(
                "[store]\nformat = \"ssh\"\nkey = \"{}\"\n\n\
                 [[target]]\nref = [\"main\"]\nland = \"store\"\n",
                public_key("store")
            ),
        );
        let head = store.commit(&agent(1), "c.txt", "c\n", Some(&base));
        let args = ["queue", "enqueue", TARGET, "--head", head.as_str()];
        let refused = store.run_as(&agent(1), &args, &[]);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(
            envelope["details"]["reason"], "store_signer_not_built",
            "{refused}"
        );
    }

    /// The runner's key and a lander's (`agent(1)`, key `lander`) listed, `main` marked.
    fn marked_with_lander(store: &Store) {
        file(
            store,
            &format!(
                "[[signer]]\nwho = \"{RUNNER}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
                 [[signer]]\nwho = \"{}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
                 [[target]]\nref = [\"main\"]\nland = \"lander\"\n",
                public_key("runner"),
                agent(1),
                public_key("lander")
            ),
        );
    }

    /// The git commit ids the store's external id index holds.
    fn entries_of(store: &Store) -> usize {
        let repo = LocalRepo::open(Utf8Path::new(store.path())).unwrap();
        repo.list_external_ids("git").unwrap().len()
    }

    /// A publish whose target moves while its tool runs finds it moved: the sealed chain stays
    /// unreferenced, with no external id entry, and the next round builds on the new head and
    /// signs again; each entry lands once, on the new head.
    #[test]
    fn a_publish_that_finds_the_target_moved_signs_again_next_round() {
        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        marked_with_lander(&store);
        let entries = enqueued(&store, &base, 1);

        // 1. The publish's sign held; a signed land moves main meanwhile.
        signer.hold();
        let lander_key = signer.key("lander");
        let lander_env = [("SWARMOPS_SIGNING_KEY", lander_key.to_str().unwrap())];
        let other = store.commit(&agent(1), "other.txt", "other\n", Some(&base));
        let (ran, moved) = std::thread::scope(|scope| {
            let run = scope.spawn(|| store.run_as(&agent(2), &["queue", "run", TARGET], &[]));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while signer.calls().is_empty() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the publish never signed"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let moved = store.run_as(&agent(1), &["land", &other], &lander_env).ok();
            signer.release();
            (run.join().unwrap(), moved)
        });
        ran.ok();

        // 2. Landed once, on the land's changeset, signed again over it.
        let new_head = moved["landed"].as_str().unwrap().to_owned();
        let listed_now = listed(&store);
        let landed = listed_now[0]["landed"].as_str().unwrap();
        assert_eq!(listed_now[0]["state"], "landed", "{listed_now:?}");
        assert_eq!(changeset(&store, landed).parents[0].to_string(), new_head);
        assert!(
            signer.calls().len() >= 3,
            "held, the land's, and the second publish's"
        );
        assert_eq!(entries.len(), 1);
        // One entry for the land, one for the published link; none for the lost chain.
        assert_eq!(
            entries_of(&store),
            2,
            "no entry for the chain that did not publish"
        );
    }

    /// Each link of a published chain has its commit's external id entry, naming it.
    #[test]
    fn a_chain_s_entries_are_recorded_after_its_publish() {
        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        marked(&store);
        let entries = enqueued(&store, &base, 2);
        assert_eq!(entries_of(&store), 0);
        store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
        landed_once(&store, &base, &entries, "the publish");
        let repo = LocalRepo::open(Utf8Path::new(store.path())).unwrap();
        for entry in listed(&store) {
            let id = entry["landed"].as_str().unwrap();
            let cs = changeset(&store, id);
            let (_, oid) = cs.metadata.iter().find(|(k, _)| k == "git.oid").unwrap();
            let oid = swarmops_git::GitOid::from_hex(oid).unwrap();
            let found = repo.external_id("git", &oid.0).unwrap().expect("an entry");
            assert_eq!(found.changeset.to_string(), id);
        }
    }

    /// A green prefix that holds an entry making no change (its change on the target already,
    /// through the entry before it) publishes signed: such an entry lands in the round's own
    /// frame and is no link, so the chain the publish seals has one link per entry it names.
    #[test]
    fn a_signed_publish_passes_over_an_entry_that_makes_no_change() {
        use swarmops_store::LaneLock as Lane;

        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        marked(&store);
        let lane = Lane::try_acquire(&store.layout(), TARGET).unwrap();
        let mut entries = Vec::new();
        for path in ["same.txt", "same.txt", "other.txt"] {
            let head = store.commit(&agent(1), path, "same\n", Some(&base));
            let args = ["queue", "enqueue", TARGET, "--head", head.as_str()];
            let queued = store.run_as(&agent(1), &args, &[]).ok();
            entries.push(queued["entry"]["id"].as_str().unwrap().to_owned());
        }
        drop(lane);
        store.run_as(&agent(2), &["queue", "run", TARGET], &[]).ok();
        let all = listed(&store);
        assert!(all.iter().all(|e| e["state"] == "landed"), "{all:?}");
        let main = store.show(TARGET)["id"].as_str().unwrap().to_owned();
        let cs = changeset(&store, &main);
        assert!(cs.extra_headers.iter().any(|(key, _)| key == b"gpgsig"));
    }

    /// A signed publish whose external id entries cannot be written after its frame lands all
    /// the same and says so: `queue run`'s result carries the warning.
    #[test]
    fn a_signed_publish_s_lost_entry_is_a_warning_of_the_run() {
        use std::os::unix::fs::PermissionsExt;

        let signer = FakeSigner::new();
        let (store, base) = store(&signer);
        marked(&store);
        let entries = enqueued(&store, &base, 1);
        let index = Path::new(store.path()).join("meta/external_ids");
        std::fs::create_dir_all(&index).unwrap();
        let mode =
            |m| std::fs::set_permissions(&index, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        let ran = store.run_as(&agent(2), &["queue", "run", TARGET], &[]);
        mode(0o755);
        let ran = ran.ok();
        let warnings = ran["warnings"].to_string();
        assert!(warnings.contains("external id entry"), "{ran}");
        landed_once(&store, &base, &entries, "a publish with a lost entry");
    }
}
