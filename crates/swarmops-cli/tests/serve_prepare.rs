//! `serve.git` prepared after every ref move (the M17 design §4.3): an operation that moved a ref
//! of a store holding `access.toml`, through the command line or the MCP server, starts a
//! detached `serve --prepare --prepare-wait zero` once its response is out, so that the next
//! fetch finds `serve.git` current and takes no writer lock. A preparation that fails, or none at
//! all, leaves the operation's envelope and exit code as they were.
//!
//! The detached runs are seen through the files they write: `git/serve.state` current
//! ([`freshness`]), and `git/serve.dirty`, the mark a run that found `serve.lock` held leaves.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::thread;
use std::time::{Duration, Instant};

use camino::Utf8PathBuf;
use serde_json::{Value, json};
use swarmops_git::serve::repo::{ServeLock, ServeRepo};
use swarmops_ops::LocalOps;
use swarmops_ops::serve::refresh::{Freshness, SERVE_REFRESH_ATTEMPTS, freshness};
use swarmops_store::MetaLock;
use swarmops_testkit::cli::retry_busy;
use swarmops_testkit::git::{GitFixture, fixture};
use swarmops_testkit::remote::{GitServer, HttpAuth};
use swarmops_testkit::serve::ServeSite;
use swarmops_testkit::store::layout_of;
use tempfile::TempDir;

use crate::support::{self, Run, Store, Swarmops};

/// The agent that fetches over ssh.
const AGENT: &str = "person/ada";

/// The agent that writes the served store through the command line and the MCP server.
const WRITER: &str = "agent/worker-1";

/// The store every site serves.
const STORE: &str = "acme";

/// The served store's access file: [`AGENT`] reads.
const ACCESS: &str = r#"version = 1

[[grant]]
who = ["person/ada"]
read = true
"#;

/// The MCP revision these tests open a session in.
const MCP_REVISION: &str = "2025-11-25";

/// How long `serve` waits for `git/serve.lock`, and the store for its writer lock: a fetch that
/// waited for a held writer lock ends after it, refused.
const SERVE_LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long a detached preparation may take to make `serve.git` current: far past its work on
/// these small stores, for a loaded host.
const PREPARED_WITHIN: Duration = Duration::from_secs(60);

/// How long a test watches for a detached preparation that must not start.
const QUIET_FOR: Duration = Duration::from_secs(2);

/// How often the files are looked at while waiting.
const POLL: Duration = Duration::from_millis(50);

/// The lands of [`prepares_coalesce`]'s burst.
const BURST: usize = 20;

/// A directory's mode that lets no preparation write in it, and the one that does again.
const READ_ONLY: u32 = 0o500;
const WRITABLE: u32 = 0o755;

/// The mark a preparation that found `serve.lock` held leaves for its holder.
const SERVE_DIRTY: &str = "git/serve.dirty";

/// The warning of a preparation whose seed could not be fetched.
const SEED_FAILED: &str = "seed_failed";

/// The repository the remote serves, and its name in the store.
const REMOTE_REPO: &str = "repo";
const ORIGIN: &str = "origin";

/// How long a connection started during a preparation's first round waits for `serve.lock`:
/// past that round's end on a loaded host, short of the writer lock wait a round that kept the
/// lock would hold it for.
const ROUND_WAIT: Duration = Duration::from_secs(8);

/// What git runs to add a commit-graph layer.
const GRAPH_WRITE: &str = "commit-graph write";

/// How many times the stand-in looks for the test's go, 50 ms apart, before it goes anyway.
const GO_POLLS: u32 = 1200;

/// A git that logs each command line, and on the first `gc --auto` lands on `main`, leaves the
/// mark, and waits for the test's go: a land acknowledged during a preparation's first round,
/// seen by its holder.
struct Stand {
    /// The stand-in's directory: the program, its log and its marks.
    dir: TempDir,
}

impl Stand {
    /// The stand-in for `site`, running the client side's git.
    fn new(site: &Site) -> Stand {
        let dir = TempDir::new().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        let root = site.served.store(STORE);
        let (access, dirty) = (root.join("access.toml"), root.join(SERVE_DIRTY));
        let (access, dirty) = (access.to_str().unwrap(), dirty.to_str().unwrap());
        let changes = site.changes("during.txt");

        // The land goes without access.toml: no preparation of its own starts.
        let script = format!(
            "#!/bin/sh\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             case \"$*\" in *'gc --auto'*)\n\
               if [ ! -e '{acted}' ]; then\n\
                 : > '{acted}'\n\
                 mv '{access}' '{access}.off'\n\
                 '{bin}' --repo '{store}' --as {WRITER} land main --base main --target main \
                   -m during --changes '{changes}' >/dev/null 2>&1\n\
                 mv '{access}.off' '{access}'\n\
                 : > '{dirty}'\n\
                 : > '{landed}'\n\
                 n=0\n\
                 while [ ! -e '{go}' ] && [ $n -lt {GO_POLLS} ]; do sleep 0.05; n=$((n+1)); done\n\
               fi;;\n\
             esac\n\
             exec '{git}' \"$@\"\n",
            log = path("log"),
            acted = path("acted"),
            landed = path("landed"),
            go = path("go"),
            bin = support::BIN,
            store = site.store(),
            git = real_git(site).display(),
        );
        let program = path("git");
        let written = std::process::Command::new("sh")
            .args(["-c", r#"printf '%s' "$2" > "$1" && chmod 755 "$1""#, "sh"])
            .args([&program, &script])
            .status()
            .unwrap();
        assert!(written.success(), "write the stand-in");
        Stand { dir }
    }

    /// The program, for `SWARMOPS_GIT`.
    fn program(&self) -> String {
        self.dir.path().join("git").to_str().unwrap().to_owned()
    }

    /// Whether the stand-in landed and left the mark.
    fn acted(&self) -> bool {
        self.dir.path().join("landed").exists()
    }

    /// Lets the first `gc --auto` go on.
    fn go(&self) {
        fs::write(self.dir.path().join("go"), "").unwrap();
    }

    /// How many command lines it ran that hold `what`.
    fn count(&self, what: &str) -> usize {
        let log = fs::read_to_string(self.dir.path().join("log")).unwrap_or_default();
        log.lines().filter(|line| line.contains(what)).count()
    }
}

/// The client side's git, as a path.
fn real_git(site: &Site) -> PathBuf {
    let program = PathBuf::from(site.served.command().get_program());
    if program.is_absolute() {
        return program;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(&program))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH")
}

/// A served root with the store [`STORE`] under [`ACCESS`], the `linear` fixture imported as
/// `main`, and a directory for clients.
struct Site {
    /// The root, its stand-ins and the client git.
    served: ServeSite,
    /// The clients' working directories and the change lists.
    work: TempDir,
    /// The `linear` fixture, which `git import` reads, and the preparation after it.
    linear: GitFixture,
}

impl Site {
    /// The store, served, with `main` imported before [`ACCESS`] is written: no preparation
    /// runs before the test's first connection.
    fn new() -> Site {
        let site = Site::unserved();
        site.grant();
        site
    }

    /// The store, with `main` imported, and no access file.
    fn unserved() -> Site {
        let site = Site::empty();
        site.import();
        site
    }

    /// The store, empty, and no access file.
    fn empty() -> Site {
        let served = ServeSite::new::<Swarmops>();
        served.init(STORE);
        Site {
            served,
            work: TempDir::new().unwrap(),
            linear: fixture("linear"),
        }
    }

    /// The `linear` fixture imported as `main`.
    fn import(&self) {
        let source = self.linear.repo.as_deref().unwrap().to_str().unwrap();
        self.so(&["git", "import", source, "--ref", "HEAD", "--into", "main"]);
    }

    /// The store's path.
    fn store(&self) -> String {
        self.served.store(STORE).to_str().unwrap().to_owned()
    }

    /// Writes [`ACCESS`] as the store's access file.
    fn grant(&self) {
        fs::write(self.served.store(STORE).join("access.toml"), ACCESS).unwrap();
    }

    /// `args` on the store as [`WRITER`]: the run.
    fn run(&self, args: &[&str]) -> Run {
        let store = self.store();
        let line: Vec<&str> = ["--repo", &store, "--as", WRITER]
            .iter()
            .chain(args)
            .copied()
            .collect();
        support::run(&line, &[])
    }

    /// `args` on the store as [`WRITER`], which must succeed; its result.
    fn so(&self, args: &[&str]) -> Value {
        self.run(args).ok()
    }

    /// A change list that puts `path`, in a file of the work directory: the file's path.
    fn changes(&self, path: &str) -> String {
        let file = self.work.path().join(format!("{path}.json"));
        let list = json!([{"path": path, "op": "put", "content": {"inline": format!("{path}\n")}}]);
        fs::write(&file, list.to_string()).unwrap();
        file.to_str().unwrap().to_owned()
    }

    /// `path` put on `main` and landed there in one call, as [`WRITER`]: the run.
    fn land(&self, path: &str) -> Run {
        let changes = self.changes(path);
        self.run(&[
            "land",
            "main",
            "--base",
            "main",
            "--target",
            "main",
            "-m",
            path,
            "--changes",
            &changes,
        ])
    }

    /// The store cloned into `name` over ssh as [`AGENT`]: the clone's directory.
    fn clone(&self, name: &str) -> PathBuf {
        let url = self.served.ssh_url(STORE);
        self.git(self.work.path(), &["clone", "--quiet", &url, name]);
        self.work.path().join(name)
    }

    /// git with `args` in `dir`, as [`AGENT`] over ssh: what it did.
    fn git_output(&self, dir: &Path, args: &[&str]) -> Output {
        self.served
            .command()
            .env("GIT_SSH_COMMAND", self.served.ssh_command(AGENT))
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap()
    }

    /// [`Site::git_output`], which must succeed: its stdout.
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.git_output(dir, args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            text(&output.stderr)
        );
        text(&output.stdout)
    }

    /// The commit `rev` names in the client at `dir`.
    fn rev(&self, dir: &Path, rev: &str) -> String {
        self.git(dir, &["rev-parse", "--verify", rev])
            .trim()
            .to_owned()
    }

    /// The changeset the store's `main` names.
    fn main(&self) -> String {
        let refs = self.so(&["ref", "list"]);
        let listed = refs["refs"].as_array().expect("refs");
        let main = listed.iter().find(|entry| entry["name"] == "main");
        let main = main.unwrap_or_else(|| panic!("no main: {refs}"));
        main["target"].as_str().expect("a target").to_owned()
    }

    /// The commit `serve.git`'s `main` names.
    fn served_main(&self) -> String {
        let output = self
            .served
            .command()
            .arg("--git-dir")
            .arg(self.serve_git())
            .args(["rev-parse", "--verify", "refs/heads/main"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout).trim().to_owned()
    }

    /// The store's `serve.git`.
    fn serve_git(&self) -> PathBuf {
        self.served.store(STORE).join("git/serve.git")
    }

    /// The store's serving repository, opened.
    fn serve_repo(&self) -> ServeRepo {
        ServeRepo::open(&Utf8PathBuf::from(self.store())).expect("open serve.git")
    }

    /// Whether `git/serve.dirty` is there.
    fn dirty(&self) -> bool {
        self.served.store(STORE).join(SERVE_DIRTY).exists()
    }

    /// `serve.lock`, held by the test until dropped.
    fn hold_serve_lock(&self) -> ServeLock {
        self.serve_repo()
            .lock(SERVE_LOCK_WAIT)
            .expect("take serve.lock")
    }

    /// Whether `serve.git` is current for the store as it is now, read without a lock.
    fn current(&self) -> bool {
        let ops = LocalOps::open(&Utf8PathBuf::from(self.store())).expect("open the store");
        let fresh = freshness(&ops, &self.serve_repo()).expect("read the freshness");
        matches!(fresh, Freshness::Current)
    }

    /// Waits, at most [`PREPARED_WITHIN`], until `serve.git` is current and no mark is left.
    fn wait_current(&self) {
        let deadline = Instant::now() + PREPARED_WITHIN;
        while self.dirty() || !self.current() {
            assert!(
                Instant::now() < deadline,
                "serve.git not prepared within {PREPARED_WITHIN:?} (dirty: {})",
                self.dirty()
            );
            thread::sleep(POLL);
        }
    }

    /// Waits, at most [`PREPARED_WITHIN`], until `git/serve.dirty` is there.
    fn wait_dirty(&self) {
        let deadline = Instant::now() + PREPARED_WITHIN;
        while !self.dirty() {
            assert!(
                Instant::now() < deadline,
                "no preparation marked serve.git within {PREPARED_WITHIN:?}"
            );
            thread::sleep(POLL);
        }
    }

    /// Watches for [`QUIET_FOR`] that no `git/serve.dirty` appears: no preparation started
    /// while the test holds `serve.lock`.
    fn assert_quiet(&self, what: &str) {
        let deadline = Instant::now() + QUIET_FOR;
        while Instant::now() < deadline {
            assert!(!self.dirty(), "{what}: a preparation started");
            thread::sleep(POLL);
        }
    }

    /// A land whose preparation finds `serve.lock` held: `serve.git` is behind the store, with
    /// the mark left.
    fn land_behind(&self, path: &str) {
        let held = self.hold_serve_lock();
        self.land(path).ok();
        self.wait_dirty();
        drop(held);
    }

    /// Tool `name` called with `arguments` through the MCP server as [`WRITER`], in a session
    /// of its own, which must succeed.
    fn mcp(&self, name: &str, arguments: &Value) {
        let messages = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": MCP_REVISION,
                "capabilities": {},
                "clientInfo": {"name": "prepare-test", "version": "1"},
            }}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": name,
                "arguments": arguments,
            }}),
        ];
        let lines: Vec<String> = messages.iter().map(Value::to_string).collect();
        let input = lines.join("\n") + "\n";
        let store = self.store();
        let line = ["mcp", "--repo", &store, "--as", WRITER];
        let run = support::run_bin(support::BIN, &line, &[], &input);
        assert_eq!(run.exit(), 0, "{run}");
        let called: Value = run
            .stdout
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|reply| reply["id"] == 2)
            .unwrap_or_else(|| panic!("a tools/call reply: {run}"));
        assert_eq!(called["result"]["isError"], false, "{run}");
    }

    /// `serve --prepare` with `stand` as its git: the result.
    fn prepare_with(&self, stand: &Stand) -> Value {
        let store = self.store();
        let line = ["--repo", store.as_str(), "serve", "--prepare"];
        support::run(&line, &[("SWARMOPS_GIT", &stand.program())]).ok()
    }

    /// A `git fetch` in `dir` while the test holds the store's writer lock: it succeeds, and
    /// ends inside [`SERVE_LOCK_WAIT`].
    fn fetch_while_locked(&self, dir: &Path) {
        let root = Utf8PathBuf::from(self.store());
        let held = MetaLock::acquire(&layout_of(root), Duration::from_secs(1)).expect("meta/lock");
        let started = Instant::now();
        let output = self.git_output(dir, &["fetch", "--quiet"]);
        let took = started.elapsed();
        drop(held);
        assert!(
            output.status.success(),
            "a fetch behind the writer lock: {}",
            text(&output.stderr)
        );
        assert!(took < SERVE_LOCK_WAIT, "the fetch took {took:?}");
    }
}

/// Every directory under `dir`, `dir` included, given `mode`.
fn chmod_dirs(dir: &Path, mode: u32) {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            }
        }
    }
}

/// The loose objects under `objects`: files of its two-hex-digit directories.
fn loose(objects: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(objects).unwrap() {
        let dir = entry.unwrap().path();
        let name = dir.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if name.len() != 2 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        found.extend(
            fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().path()),
        );
    }
    found
}

/// `bytes` as text.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A land on a served store is prepared before the next fetch: once the detached run is done,
/// `serve.git` is current, and a fetch ends while the test holds `meta/lock`, with the land.
#[test]
fn a_local_land_is_prepared_before_the_next_fetch() {
    let site = Site::new();
    let clone = site.clone("local");
    site.wait_current();

    site.land("local.txt").ok();
    site.wait_current();
    site.fetch_while_locked(&clone);
    assert_eq!(site.rev(&clone, "origin/main"), site.served_main());
    assert_eq!(
        site.git(&clone, &["show", "origin/main:local.txt"]),
        "local.txt\n"
    );
}

/// A land through the MCP server is prepared the same way, after its response line.
#[test]
fn an_mcp_land_is_prepared() {
    let site = Site::new();
    let clone = site.clone("mcp");
    site.wait_current();

    // 1. One land with its changes, in a session of its own.
    let changes = json!([{"path": "mcp.txt", "op": "put", "content": {"inline": "mcp\n"}}]);
    let arguments = json!({"head": "main", "base": "main", "target": "main",
                           "message": "mcp", "changes": changes});
    site.mcp("land", &arguments);

    // 2. Prepared: the next fetch takes no writer lock.
    site.wait_current();
    site.fetch_while_locked(&clone);
    assert_eq!(site.git(&clone, &["show", "origin/main:mcp.txt"]), "mcp\n");
}

/// Lands in a burst, each starting a preparation: every land is acknowledged (one that met
/// `E_BUSY` behind the others runs again, as an agent's would), a preparation that
/// runs beside them stops after [`SERVE_REFRESH_ATTEMPTS`] rounds at most, and once they are done
/// `serve.git` is current with the last land.
#[test]
fn prepares_coalesce() {
    let site = Site::new();
    let clone = site.clone("burst");
    site.wait_current();

    // 1. The burst, and an operator's preparation beside it.
    let store = site.store();
    let (lands, prepared) = thread::scope(|scope| {
        let lands: Vec<_> = (0..BURST)
            .map(|n| {
                let site = &site;
                let path = format!("burst-{n}.txt");
                scope.spawn(move || retry_busy(site.land(&path), || site.land(&path)))
            })
            .collect();
        let line = ["--repo", store.as_str(), "serve", "--prepare"];
        let prepared = support::run(&line, &[]);
        let lands: Vec<Run> = lands.into_iter().map(|land| land.join().unwrap()).collect();
        (lands, prepared)
    });
    for land in &lands {
        land.ok();
    }
    let rounds = prepared.ok()["rounds"].as_u64().unwrap();
    assert!(rounds <= u64::from(SERVE_REFRESH_ATTEMPTS), "{prepared}");

    // 2. Current with every land.
    site.wait_current();
    site.fetch_while_locked(&clone);
    for n in 0..BURST {
        let path = format!("burst-{n}.txt");
        let shown = site.git(&clone, &["show", &format!("origin/main:{path}")]);
        assert_eq!(shown, format!("{path}\n"));
    }
}

/// A preparation that cannot write `serve.git` leaves the land as it is without one: acknowledged,
/// with the envelope and the exit code of a land on a store without `access.toml`. The next
/// connection refreshes once `serve.git` is writable again.
#[test]
fn a_failed_prepare_leaves_the_land_acknowledged() {
    let site = Site::new();
    let clone = site.clone("failed");
    site.wait_current();

    // 1. The land, every directory of serve.git read-only while its preparation runs.
    chmod_dirs(&site.serve_git(), READ_ONLY);
    let served = site.land("failed.txt");
    thread::sleep(QUIET_FOR);
    chmod_dirs(&site.serve_git(), WRITABLE);

    // 2. The same land on a store without access.toml.
    let unserved = Site::unserved().land("failed.txt");
    assert_eq!(served.exit(), unserved.exit(), "{served}\n{unserved}");
    let (served, unserved) = (served.envelope(), unserved.envelope());
    assert_eq!(served["ok"], true, "{served}");
    assert_eq!(keys(&served), keys(&unserved));
    assert_eq!(keys(&served["result"]), keys(&unserved["result"]));
    assert_eq!(keys(&served["meta"]), keys(&unserved["meta"]));
    assert_eq!(served["result"]["status"], unserved["result"]["status"]);

    // 3. The next connection serves the land.
    site.git(&clone, &["fetch", "--quiet"]);
    assert_eq!(
        site.git(&clone, &["show", "origin/main:failed.txt"]),
        "failed.txt\n"
    );
}

/// A `git import` on a served store is prepared from the repository it read: once the
/// detached run is done, `serve.git` is current and holds the history packed, no loose object.
#[test]
fn an_import_is_prepared_from_its_source() {
    let site = Site::empty();
    site.grant();
    site.clone("empty");
    site.wait_current();

    site.import();
    site.wait_current();
    let objects = site.serve_git().join("objects");
    assert_eq!(loose(&objects), Vec::<PathBuf>::new());
}

/// The member names of `value`, an object, in order.
fn keys(value: &Value) -> Vec<String> {
    let object = value
        .as_object()
        .unwrap_or_else(|| panic!("an object: {value}"));
    object.keys().cloned().collect()
}

/// No preparation starts after an operation that failed, or on a store without `access.toml`;
/// one does after a land that succeeded (seen as the mark it leaves while the test holds
/// `serve.lock`).
#[test]
fn no_prepare_without_access_or_success() {
    let site = Site::new();
    site.clone("quiet");
    site.wait_current();
    let held = site.hold_serve_lock();

    // 1. A land that fails: no head of that name.
    let changes = site.changes("refused.txt");
    let refused = site.run(&[
        "land",
        "no-such-head",
        "-m",
        "refused",
        "--changes",
        &changes,
    ]);
    assert_ne!(refused.exit(), 0, "{refused}");
    site.assert_quiet("after a failed land");

    // 2. A land on the store without access.toml.
    let access = site.served.store(STORE).join("access.toml");
    fs::remove_file(&access).unwrap();
    site.land("unserved.txt").ok();
    site.assert_quiet("without access.toml");

    // 3. A land with access.toml: the preparation found serve.lock held, and marked it.
    site.grant();
    site.land("served.txt").ok();
    site.wait_dirty();
    drop(held);
}

/// A connection started during a preparation's first round takes `serve.lock` before a second
/// round ends: the rounds let it go in between, and around their wait for the writer lock.
#[test]
fn rounds_let_go_between_rounds() {
    let site = Site::new();
    site.clone("rounds");
    site.wait_current();
    site.land_behind("behind.txt");
    let stand = Stand::new(&site);

    thread::scope(|scope| {
        let preparing = scope.spawn(|| site.prepare_with(&stand));

        // 1. During the first round: a land and its mark, then the writer lock held, so that
        //    a second round cannot end while the test looks.
        let deadline = Instant::now() + PREPARED_WITHIN;
        while !stand.acted() {
            assert!(Instant::now() < deadline, "the first round ran no gc");
            thread::sleep(POLL);
        }
        let root = Utf8PathBuf::from(site.store());
        let writer = MetaLock::acquire(&layout_of(root), SERVE_LOCK_WAIT).expect("meta/lock");

        // 2. The connection, started before the first round ends: serve.lock, while serve.git
        //    is still behind the land.
        let connecting = scope.spawn(|| {
            let lock = site.serve_repo().lock(ROUND_WAIT);
            let current = site.current();
            (lock, current)
        });
        thread::sleep(POLL);
        stand.go();
        let (lock, current) = connecting.join().unwrap();
        let lock = lock.expect("serve.lock held past the first round");
        assert!(!current, "a second round ended before the connection");
        drop(lock);
        drop(writer);
        let prepared = preparing.join().unwrap();
        assert!(prepared["rounds"].as_u64().unwrap() <= 2, "{prepared}");
    });
}

/// A preparation of two rounds, each writing objects, writes one commit-graph layer.
#[test]
fn the_graph_is_written_once_a_run() {
    let site = Site::new();
    site.clone("graph");
    site.wait_current();
    site.land_behind("behind.txt");
    let stand = Stand::new(&site);
    stand.go();

    let prepared = site.prepare_with(&stand);
    assert_eq!(prepared["rounds"], 2, "{prepared}");
    assert!(stand.acted());
    assert_eq!(stand.count(GRAPH_WRITE), 1, "{prepared}");
    assert!(site.current());
}

/// A seed the preparation cannot fetch from costs the seed only: the run still refreshes, and
/// says why it seeded nothing, naming no host path.
#[test]
fn a_failed_seed_still_refreshes() {
    // 1. A store never prepared, seeded from a directory that holds no repository.
    let site = Site::new();
    let nowhere = site.work.path().join("no-repository");
    fs::create_dir(&nowhere).unwrap();
    let (store, seed) = (site.store(), nowhere.to_str().unwrap().to_owned());
    let line = ["--repo", &store, "serve", "--prepare", "--seed-from", &seed];
    let prepared = support::run(&line, &[]).ok();

    // 2. Refreshed, the seed's failure a warning.
    assert_eq!(prepared["seeded"], 0, "{prepared}");
    assert!(prepared["rounds"].as_u64().unwrap() >= 1, "{prepared}");
    let warnings = prepared["warnings"].to_string();
    assert!(warnings.contains(SEED_FAILED), "{prepared}");
    assert!(!warnings.contains(&seed), "{prepared}");
    assert!(site.current(), "{prepared}");
}

/// Every way a ref moves starts a preparation (seen as the mark it leaves while the test holds
/// `serve.lock`): a commit with `--advance` through the command line and the MCP server, a
/// revert, and a `ws land` run inside its workspace.
#[test]
fn every_ref_move_starts_a_preparation() {
    let site = Site::new();
    site.clone("moves");
    site.wait_current();
    let held = site.hold_serve_lock();
    let dirty = site.served.store(STORE).join(SERVE_DIRTY);
    let marked = |what: &str| take_mark(&dirty, what);

    // 1. A commit that advances main, through the command line, then the MCP server.
    let changes = site.changes("advanced.txt");
    let line = [
        "commit",
        "-m",
        "advanced",
        "--changes",
        &changes,
        "--advance",
        "main",
    ];
    site.so(&line);
    marked("commit --advance");
    let changes = json!([{"path": "mcp.txt", "op": "put", "content": {"inline": "mcp\n"}}]);
    let parent = site.main();
    let arguments = json!({"message": "mcp", "parent": parent, "advance": "main",
                           "changes": changes});
    site.mcp("commit", &arguments);
    marked("an MCP commit with advance");

    // 2. A land, then its revert.
    let landed = site.land("reverted.txt").ok()["landed"]
        .as_str()
        .unwrap()
        .to_owned();
    marked("land");
    site.so(&["revert", &landed, "--reason", "not yet"]);
    marked("revert");

    // 3. A workspace's land, from inside it.
    let dir = site.work.path().join("ws");
    let path = dir.to_str().unwrap();
    site.so(&["ws", "create", "w1", "--path", path, "--all"]);
    fs::write(dir.join("ws.txt"), "ws\n").unwrap();
    let output = support::swarmops(&["--as", WRITER, "ws", "land", "-m", "ws"], &[])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "ws land: {}", text(&output.stdout));
    marked("ws land");
    drop(held);
}

/// A fetch and a sync of a remote start a preparation too.
#[test]
fn a_fetch_and_a_sync_start_a_preparation() {
    // 1. A remote of one commit, and a served store that follows it.
    let server = GitServer::new();
    server.create(REMOTE_REPO);
    server.commit_on(REMOTE_REPO, "main", "first", &[("a.txt", "a\n")]);
    let http = server.http(HttpAuth::Anonymous);
    let home = TempDir::new().unwrap();
    let git = server_git(&server);
    let env = [
        ("SWARMOPS_GIT", git.to_str().unwrap()),
        ("HOME", home.path().to_str().unwrap()),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ];
    let store = Store::init().with_env(&env);
    let url = http.url(REMOTE_REPO);
    store
        .read(&["remote", "add", ORIGIN, &url, "--branch", "main"])
        .ok();
    let root = Path::new(store.path());
    fs::write(root.join("access.toml"), ACCESS).unwrap();
    let repo = ServeRepo::open(&Utf8PathBuf::from(store.path())).expect("open serve.git");
    let held = repo.lock(SERVE_LOCK_WAIT).expect("take serve.lock");
    let dirty = root.join(SERVE_DIRTY);
    let marked = |what: &str| take_mark(&dirty, what);

    // 2. The fetch, main set on what it brought, and a sync with nothing to do.
    let fetched = store.read(&["fetch", ORIGIN]).ok();
    marked("fetch");
    let tip = fetched["head"]["changeset"].as_str().unwrap();
    store
        .run_as(WRITER, &["ref", "set", "main", tip, "--create"], &[])
        .ok();
    marked("ref set");
    let synced = store.run_as(WRITER, &["sync", ORIGIN], &[]).ok();
    assert_eq!(synced["status"], "up_to_date", "{synced}");
    marked("sync");
    drop(held);
}

/// Waits, at most [`PREPARED_WITHIN`], for the mark `dirty` that `what` left, and removes it.
fn take_mark(dirty: &Path, what: &str) {
    let deadline = Instant::now() + PREPARED_WITHIN;
    while !dirty.exists() {
        assert!(
            Instant::now() < deadline,
            "{what}: no preparation marked serve.git"
        );
        thread::sleep(POLL);
    }
    fs::remove_file(dirty).unwrap();
}

/// The real git the remote's server runs, as a path.
fn server_git(server: &GitServer) -> PathBuf {
    let program = server.git_program();
    if program.is_absolute() {
        return program.to_path_buf();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH")
}

/// A signed land's head is no imported commit (M42-3): it holds the id of the commit it exports
/// to, but a land made it here. Without the store's memo key its preparation is skipped as for
/// a native head; with one, it is prepared, and a seed is asked for no commit, so that a seed
/// that holds nothing makes no `seed_failed` warning.
#[test]
fn a_signed_head_is_not_an_imported_tip() {
    use swarmops_testkit::signer::{FakeSigner, public_key};

    // 1. A store whose main is a signed land.
    let signer = FakeSigner::new();
    let key = signer.key("writer");
    let tool = signer.path();
    let env = [
        ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
    ];
    let store = Store::init().with_env(&env);
    let base = store.commit(WRITER, "a.txt", "a\n", None);
    store
        .run_as(WRITER, &["ref", "set", "main", &base, "--create"], &[])
        .ok();
    let head = store.commit(WRITER, "b.txt", "b\n", Some(&base));
    let signing = format!(
        "version = 1\n\n[[signer]]\nwho = \"{WRITER}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
         [[target]]\nref = [\"main\"]\nland = \"lander\"\n",
        public_key("writer")
    );
    fs::write(Path::new(store.path()).join("signing.toml"), signing).unwrap();
    store.run_as(WRITER, &["land", &head], &[]).ok();
    assert_eq!(signer.calls().len(), 1, "the land was signed");
    fs::write(Path::new(store.path()).join("access.toml"), ACCESS).unwrap();

    // 2. Without a memo key: skipped, as for a native head.
    let keyless = [
        ("SWARMOPS_MEMO_KEY_DIR", ""),
        ("HOME", ""),
        ("XDG_STATE_HOME", ""),
    ];
    let skipped = store.run_as(WRITER, &["serve", "--prepare"], &keyless).ok();
    assert!(skipped["skipped"].is_string(), "{skipped}");

    // 3. With one, prepared from a seed that holds nothing: no commit asked of it.
    let seed = swarmops_testkit::git::empty_repository();
    let line = [
        "serve",
        "--prepare",
        "--seed-from",
        seed.dir.to_str().unwrap(),
    ];
    let prepared = store.run_as(WRITER, &line, &[]).ok();
    assert!(prepared["skipped"].is_null(), "{prepared}");
    let warnings = prepared["warnings"].to_string();
    assert!(!warnings.contains(SEED_FAILED), "{prepared}");
}
