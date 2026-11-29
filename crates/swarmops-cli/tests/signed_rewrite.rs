//! Signatures and rewriting (M42-4): onto a target `signing.toml` marks, `revert`, `land group`
//! and either sync's relocation sign what they make as a land does, by the one who asked, outside
//! the writer lock; a git `sync` makes an unsigned changeset it has not published again, signed;
//! `rebase` makes an unsigned changeset whose land signs; `commit --advance` and `git import`
//! stay refused.
//!
//! Each test runs the binary with testkit's stand-in for `ssh-keygen` (`FakeSigner`), whose
//! signature is a function of what it signs, and reads what was written through the repository,
//! git through `git cat-file`, and the stand-in's record of its runs. The sync tests mark `main`
//! with `intake = false`: a sync's move of `main` is judged by another unit, and these pin the
//! signing alone.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use camino::Utf8Path;
use swarmops_core::{Changeset, ChangesetId, ObjectId};
use swarmops_repo::LocalRepo;
use swarmops_testkit::remote::{GitServer, HttpAuth, HttpServer};
use swarmops_testkit::serve::ServeSite;
use swarmops_testkit::signer::{FakeSigner, SignerCall, public_key};
use tempfile::TempDir;

use crate::support::{Run, Store, Swarmops, agent, run};

/// The variable that names the `ssh-keygen` the binary runs.
const SSH_KEYGEN_ENV: &str = "SWARMOPS_SSH_KEYGEN";

/// The variable that names the key the binary signs with.
const SIGNING_KEY_ENV: &str = "SWARMOPS_SIGNING_KEY";

/// The agent a syncing host's commands run as.
const AGENT: &str = "agent/worker-17";

/// The remote's name in a store.
const ORIGIN: &str = "origin";

/// The repository a git sync syncs with.
const REPO: &str = "repo";

/// The trailer every land's commit carries once: the chain it squashed.
const SQUASHED_TRAILER: &str = "SwarmOps-Squashed-From:";

/// The stand-in and the key `name`, as the variables a run sets.
fn signer_env(signer: &FakeSigner, name: &str) -> Vec<(String, String)> {
    let file = signer.key(name);
    vec![
        (SSH_KEYGEN_ENV.to_owned(), path_text(&signer.path())),
        (SIGNING_KEY_ENV.to_owned(), path_text(&file)),
    ]
}

/// `env` borrowed as a run takes it.
fn vars(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// The text of `signing.toml` that lists the key `key` for `who` and marks `main` (with
/// `intake` as given: `None` leaves the default).
fn marking(who: &str, key: &str, intake: Option<bool>) -> String {
    let intake = intake.map_or_else(String::new, |on| format!("intake = {on}\n"));
    format!(
        "version = 1\n\n[[signer]]\nwho = \"{who}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
         [[target]]\nref = [\"main\"]\nland = \"lander\"\n{intake}",
        public_key(key)
    )
}

/// Writes `text` as `signing.toml` in the store at `store`.
fn write_signing(store: &str, text: &str) {
    fs::write(Path::new(store).join("signing.toml"), text).expect("write signing.toml");
}

/// `path` as UTF-8.
fn path_text(path: &Path) -> String {
    path.to_str().expect("a UTF-8 path").to_owned()
}

/// The changeset id `hex` writes.
fn changeset_id(hex: &str) -> ChangesetId {
    ChangesetId::new(ObjectId::from_hex(hex).expect("a changeset id"))
}

/// The stored changeset `id` of the store at `store`.
fn changeset(store: &str, id: &str) -> Changeset {
    let repo = LocalRepo::open(Utf8Path::new(store)).expect("open the store");
    repo.changeset(changeset_id(id))
        .unwrap()
        .expect("the changeset")
        .changeset
}

/// The value of metadata `key` of `cs`, as text.
fn meta(cs: &Changeset, key: &str) -> Option<String> {
    (cs.metadata.iter())
        .find(|(k, _)| k == key)
        .map(|(_, value)| String::from_utf8(value.clone()).expect("UTF-8 metadata"))
}

/// The `gpgsig` header of `cs`, with the line break the tool printed after it; `None` without.
fn signature(cs: &Changeset) -> Option<Vec<u8>> {
    let (_, value) = (cs.extra_headers.iter()).find(|(key, _)| key == b"gpgsig")?;
    let mut armor = value.clone();
    armor.push(b'\n');
    Some(armor)
}

/// The runs of the stand-in that signed (`-Y sign`), in their order.
fn sign_runs(signer: &FakeSigner) -> Vec<SignerCall> {
    let calls = signer.calls();
    (calls.into_iter())
        .filter(|call| call.args.len() >= 2 && call.args[..2] == ["-Y", "sign"])
        .collect()
}

/// Whether `cs` is signed by the key `key`, its signature made by one of `runs` over what that
/// run read: the sign run it came from, if any.
fn signed_by(signer: &FakeSigner, cs: &Changeset, key: &str, runs: &[SignerCall]) -> bool {
    let Some(armor) = signature(cs) else {
        return false;
    };
    (runs.iter()).any(|run| signer.verify(&public_key(key), &armor, &run.stdin))
}

/// The git commit id of the commit `payload` signed with `armor`: the payload with the header
/// `gpgsig` after its committer, hashed by git.
fn signed_oid(payload: &[u8], armor: &[u8]) -> String {
    let payload = String::from_utf8(payload.to_vec()).expect("a UTF-8 payload");
    let (head, message) = payload.split_once("\n\n").expect("a commit's headers");
    let header: String = (String::from_utf8(armor.to_vec()).expect("a UTF-8 armor"))
        .trim_end_matches('\n')
        .lines()
        .enumerate()
        .map(|(n, line)| match n {
            0 => format!("gpgsig {line}\n"),
            _ => format!(" {line}\n"),
        })
        .collect();
    let bytes = format!("{head}\n{header}\n{message}");
    let mut git = Command::new("git")
        .args(["hash-object", "-t", "commit", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run git");
    git.stdin
        .take()
        .expect("git's stdin")
        .write_all(bytes.as_bytes())
        .expect("write to git");
    let out = git.wait_with_output().expect("git ends");
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Waits, condition-bound, until the stand-in has recorded `n` runs.
fn runs_reach(signer: &FakeSigner, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while signer.calls().len() < n {
        assert!(
            Instant::now() < deadline,
            "the stand-in never ran {n} times"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// How many changeset objects the store at `path` holds: every object file read for its kind.
fn changeset_objects(path: &str) -> usize {
    let repo = LocalRepo::open(Utf8Path::new(path)).expect("open the store");
    let mut count = 0;
    for fanout in fs::read_dir(Path::new(path).join("objects")).expect("objects/") {
        let fanout = fanout.expect("an entry");
        let prefix = fanout.file_name().into_string().expect("a UTF-8 name");
        if prefix == "tmp" {
            continue;
        }
        for file in fs::read_dir(fanout.path()).expect("a fan-out dir") {
            let rest = file
                .expect("an entry")
                .file_name()
                .into_string()
                .expect("UTF-8");
            let id = ObjectId::from_hex(&format!("{prefix}{rest}")).expect("an object id");
            let (kind, _) = repo.object(id).unwrap().expect("the object");
            count += usize::from(kind == swarmops_core::ObjectKind::Changeset);
        }
    }
    count
}

/// The changeset the external id index of the store at `store` maps git commit `oid` to.
fn entry_of(store: &str, oid: &str) -> Option<ChangesetId> {
    let repo = LocalRepo::open(Utf8Path::new(store)).expect("open the store");
    let key = swarmops_git::GitOid::from_hex(oid.as_bytes()).expect("a git oid");
    (repo.external_id("git", &key.0).unwrap()).map(|entry| entry.changeset)
}

/// A store on the store's host whose commands run with the stand-in and the lander's key, its
/// `main` at one changeset; no signing file yet.
struct Local {
    /// The store.
    store: Store,
    /// The stand-in.
    signer: FakeSigner,
    /// Who lands.
    lander: String,
}

impl Local {
    /// The store, `main` at a changeset that puts `a.txt`.
    fn new() -> Local {
        let signer = FakeSigner::new();
        let env = signer_env(&signer, "lander");
        let store = Store::init().with_env(&vars(&env));
        let lander = agent(1);
        let base = store.commit(&lander, "a.txt", "a\n", None);
        store
            .run_as(&lander, &["ref", "set", "main", &base, "--create"], &[])
            .ok();
        Local {
            store,
            signer,
            lander,
        }
    }

    /// Marks `main`, the lander's key listed.
    fn mark(&self) {
        write_signing(self.store.path(), &marking(&self.lander, "lander", None));
    }

    /// What `main` names.
    fn main(&self) -> String {
        let shown = self.store.show("main");
        shown["id"].as_str().expect("main's id").to_owned()
    }

    /// A change on `main` that puts `path`, not landed: its head.
    fn change(&self, path: &str) -> String {
        let main = self.main();
        self.store.commit(&self.lander, path, "x\n", Some(&main))
    }

    /// A change on `main` that puts `path`, `main` moved to it with no land.
    fn advanced(&self, path: &str) -> String {
        let (main, head) = (self.main(), self.change(path));
        let set = ["ref", "set", "main", &head, "--expect", &main];
        self.run(&set).ok();
        head
    }

    /// Runs `args` as the lander.
    fn run(&self, args: &[&str]) -> Run {
        self.store.run_as(&self.lander, args, &[])
    }

    /// The stored changeset `id`.
    fn changeset(&self, id: &str) -> Changeset {
        changeset(self.store.path(), id)
    }
}

/// A revert onto a marked target lands one changeset signed by the one who reverts, as a land
/// with changes is: `gpgsig`, `git.oid`, `lander` and `reverts`; one run of the tool, outside
/// the writer lock (another process moves a ref while it runs).
#[test]
fn a_revert_onto_a_marked_target_is_signed() {
    let s = Local::new();
    let b = s.advanced("b.txt");
    s.mark();

    // 1. The revert, its tool held while another process commits and moves a ref.
    s.signer.hold();
    let reverted = thread::scope(|scope| {
        let revert = scope.spawn(|| s.run(&["revert", &b, "--reason", "b was wrong"]));
        runs_reach(&s.signer, 1);
        let other = s.store.commit(&s.lander, "c.txt", "c\n", None);
        s.run(&["ref", "set", "work/x", &other, "--create"]).ok();
        s.signer.release();
        revert.join().unwrap()
    });
    let reverted = reverted.ok();

    // 2. Landed once, signed, the range recorded.
    let id = reverted["land"]["landed"]
        .as_str()
        .expect("the landed changeset");
    assert_eq!(s.main(), id, "{reverted}");
    let runs = sign_runs(&s.signer);
    assert_eq!(runs.len(), 1, "one run of the tool");
    let cs = s.changeset(id);
    assert!(signed_by(&s.signer, &cs, "lander", &runs), "{cs:?}");
    assert_eq!(meta(&cs, "lander").as_deref(), Some(s.lander.as_str()));
    assert_eq!(meta(&cs, "reverts").as_deref(), Some(b.as_str()));
    let oid = meta(&cs, "git.oid").expect("git.oid");
    let armor = signature(&cs).unwrap();
    assert_eq!(signed_oid(&runs[0].stdin, &armor), oid);
    assert_eq!(entry_of(s.store.path(), &oid), Some(changeset_id(id)));
    s.store.assert_clean("after the signed revert");
}

/// A group land onto a marked target signs each link over the one before: g runs, link k's
/// payload names link k-1's commit as its parent, each verifies, one frame, and the store gains
/// the g signed changesets and no unsigned one.
#[test]
fn a_group_land_signs_each_link_over_the_one_before() {
    let s = Local::new();
    let (one, two) = (s.change("b.txt"), s.change("c.txt"));
    s.mark();
    let newest = |n: &str| s.store.read(&["op", "log", "-n", n]).ok()["ops"].clone();
    let before = newest("1")[0]["id"].clone();
    let objects = changeset_objects(s.store.path());

    // 1. The group.
    let landed = s.run(&["land-group", &one, &two]).ok();

    // 2. Two runs, two links, each signed over the one before.
    let runs = sign_runs(&s.signer);
    assert_eq!(runs.len(), 2, "{landed}");
    let items = landed["items"].as_array().expect("items");
    let ids: Vec<&str> = (items.iter())
        .map(|item| item["landed"].as_str().expect("a landed link"))
        .collect();
    let (first, second) = (s.changeset(ids[0]), s.changeset(ids[1]));
    assert_eq!(landed["head"], ids[1]);
    assert_eq!(s.main(), ids[1]);
    assert_eq!(second.parents, [changeset_id(ids[0])]);
    for (n, cs) in [&first, &second].into_iter().enumerate() {
        assert!(signed_by(&s.signer, cs, "lander", &runs[n..=n]), "link {n}");
        let armor = signature(cs).unwrap();
        let oid = meta(cs, "git.oid").expect("git.oid");
        assert_eq!(signed_oid(&runs[n].stdin, &armor), oid, "link {n}");
        assert_eq!(entry_of(s.store.path(), &oid), Some(changeset_id(ids[n])));
    }
    let payload = String::from_utf8(runs[1].stdin.clone()).unwrap();
    let parent = format!("parent {}\n", meta(&first, "git.oid").unwrap());
    assert!(payload.contains(&parent), "{payload}");

    // 3. One frame for the group, the op before it the one before the group; no unsigned
    //    changeset object.
    let ops = newest("2");
    assert_eq!(ops[1]["id"], before, "the group's one frame: {ops}");
    assert_eq!(
        changeset_objects(s.store.path()),
        objects + 2,
        "the two signed links, no unsigned link"
    );
    s.store.assert_clean("after the signed group");
}

/// A group land whose target moves while its tool runs plans and signs again; the external id
/// entries it records are those of the links it published, none of the links it signed and
/// did not publish. The land that moves the target runs while the group's tool runs: the tool
/// holds no writer lock.
#[test]
fn a_group_land_that_moves_records_only_the_links_it_published() {
    let s = Local::new();
    let (one, two, other) = (s.change("b.txt"), s.change("c.txt"), s.change("d.txt"));
    s.mark();

    // 1. The group's first run held; a land moves main meanwhile (its own run is the second).
    s.signer.hold();
    let landed = thread::scope(|scope| {
        let group = scope.spawn(|| s.run(&["land-group", &one, &two]));
        runs_reach(&s.signer, 1);
        s.run(&["land", &other]).ok();
        s.signer.release();
        group.join().unwrap()
    });
    let landed = landed.ok();
    assert_eq!(landed["attempts"], 2, "{landed}");

    // 2. Five runs: the group's first two, the land's, the group's last two.
    let runs = sign_runs(&s.signer);
    assert_eq!(runs.len(), 5, "{landed}");
    let items = landed["items"].as_array().expect("items");
    let published: Vec<String> = (items.iter())
        .map(|item| item["landed"].as_str().expect("a landed link").to_owned())
        .collect();

    // 3. Every signed commit of the group: those published map to their links, the others to
    //    nothing.
    let repo = LocalRepo::open(Utf8Path::new(s.store.path())).unwrap();
    let mut mapped = Vec::new();
    for run in &runs {
        let armor = s.signer.sign(&s.signer.key("lander"), &run.stdin);
        let oid = signed_oid(&run.stdin, &armor);
        if let Some(id) = entry_of(s.store.path(), &oid) {
            mapped.push(id.to_string());
        }
    }
    let first = repo
        .changeset(changeset_id(&published[0]))
        .unwrap()
        .unwrap();
    let mut expected = vec![first.changeset.parents[0].to_string()];
    expected.extend(published.iter().cloned());
    mapped.sort();
    expected.sort();
    assert_eq!(mapped, expected, "only what was published has an entry");
}

/// A change rebased onto a marked target is an unsigned changeset no ref names, made with no
/// tool run; its land makes another changeset, which is signed.
#[test]
fn a_rebase_makes_an_unsigned_changeset_and_its_land_signs() {
    let s = Local::new();
    let head = s.change("b.txt");
    s.advanced("c.txt");
    s.mark();

    // 1. The rebase: no run, no signature.
    let rebased = s.run(&["rebase", &head, "--onto", "main"]).ok();
    let id = rebased["changeset"]
        .as_str()
        .expect("the rebased changeset");
    assert!(s.signer.calls().is_empty(), "no tool ran");
    assert_eq!(signature(&s.changeset(id)), None);

    // 2. Its land: signed, another changeset.
    let landed = s.run(&["land", id]).ok();
    let landed = landed["landed"].as_str().expect("the landed changeset");
    assert_ne!(landed, id);
    let runs = sign_runs(&s.signer);
    assert_eq!(runs.len(), 1);
    assert!(signed_by(&s.signer, &s.changeset(landed), "lander", &runs));
    assert_eq!(s.changeset(landed).root, s.changeset(id).root);
}

/// `commit --advance` and `git import` onto a marked target stay `signing_required`, naming the
/// ref and the writer: no frame, and no tool run.
#[test]
fn commit_advance_and_git_import_stay_refused() {
    let s = Local::new();
    let changes = s.store.changes("advance", "c.txt", "c\n");
    let git = swarmops_testkit::git::empty_repository();
    let repo = git.dir.to_str().expect("a UTF-8 path").to_owned();
    s.store.read(&["git", "export", &repo]).ok();
    s.mark();

    let advance = [
        "commit",
        "-m",
        "c",
        "--changes",
        &changes,
        "--advance",
        "main",
    ];
    let import = ["git", "import", &repo, "--into", "main"];
    let writers: [(&str, &[&str]); 2] = [("commit_advance", &advance), ("git_import", &import)];
    for (op, args) in writers {
        let journal = s.store.journal_len();
        let refused = s.run(args);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(
            envelope["details"]["reason"], "signing_required",
            "{op}: {refused}"
        );
        assert_eq!(envelope["details"]["ref"], "main", "{op}");
        assert_eq!(envelope["details"]["op"], op, "{op}");
        assert_eq!(s.store.journal_len(), journal, "{op}: no frame");
    }
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// A repository served over git's smart HTTP, and a store that fetched it with `main` at its
/// head, whose commands run with the git environment, the stand-in and [`AGENT`]'s key.
struct GitSync {
    /// The remote's side.
    server: GitServer,
    /// The server's smart HTTP.
    _http: HttpServer,
    /// git's empty `HOME`.
    _home: TempDir,
    /// The store.
    store: Store,
    /// The stand-in.
    signer: FakeSigner,
}

impl GitSync {
    /// The remote at two commits, the store at its head; no signing file.
    fn new() -> GitSync {
        let server = GitServer::new();
        server.create(REPO);
        server.commit_on(REPO, "main", "first", &[("a.txt", "a\n")]);
        server.commit_on(REPO, "main", "second", &[("b.txt", "b\n")]);
        let http = server.http(HttpAuth::Anonymous);
        let home = tempfile::tempdir().expect("a temp HOME");
        let signer = FakeSigner::new();
        let mut env = vec![
            ("SWARMOPS_GIT".to_owned(), path_text(&real_git(&server))),
            ("HOME".to_owned(), path_text(home.path())),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ];
        env.extend(signer_env(&signer, "agent"));
        let store = Store::init().with_env(&vars(&env));
        let url = http.url(REPO);
        let add = ["remote", "add", ORIGIN, url.as_str(), "--branch", "main"];
        store.read(&add).ok();
        let fetched = store.read(&["fetch", ORIGIN]).ok();
        let head = fetched["head"]["changeset"].as_str().expect("a head");
        let set = ["ref", "set", "main", head, "--create"];
        store.run_as(AGENT, &set, &[]).ok();
        GitSync {
            server,
            _http: http,
            _home: home,
            store,
            signer,
        }
    }

    /// Marks `main`, [`AGENT`]'s key listed, its intake off.
    fn mark(&self) {
        write_signing(self.store.path(), &marking(AGENT, "agent", Some(false)));
    }

    /// What `main` names.
    fn main(&self) -> String {
        let shown = self.store.show("main");
        shown["id"].as_str().expect("main's id").to_owned()
    }

    /// A change on `main` putting `path`, moved there with no land.
    fn advanced(&self, path: &str) -> String {
        let main = self.main();
        let head = self.store.commit(AGENT, path, "x\n", Some(&main));
        let set = ["ref", "set", "main", &head, "--expect", &main];
        self.store.run_as(AGENT, &set, &[]).ok();
        head
    }

    /// A change on `main` putting `path`, landed (signed, once `main` is marked).
    fn landed(&self, path: &str) -> String {
        let main = self.main();
        let head = self.store.commit(AGENT, path, "x\n", Some(&main));
        let landed = self.store.run_as(AGENT, &["land", &head], &[]).ok();
        landed["landed"].as_str().expect("landed").to_owned()
    }

    /// `sync origin` as [`AGENT`], with `args` after it.
    fn sync(&self, args: &[&str]) -> Run {
        let mut line = vec!["sync", ORIGIN];
        line.extend(args);
        self.store.run_as(AGENT, &line, &[])
    }

    /// The commit the remote's `main` names.
    fn remote_head(&self) -> String {
        (self.server.rev_parse(REPO, "refs/heads/main")).expect("the remote's main")
    }

    /// The raw commit `oid` of the remote.
    fn remote_commit(&self, oid: &str) -> String {
        let out = (self.server.command())
            .arg("--git-dir")
            .arg(self.server.bare(REPO))
            .args(["cat-file", "commit", oid])
            .output()
            .expect("run git");
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).expect("UTF-8")
    }

    /// The stored changeset `id`.
    fn changeset(&self, id: &str) -> Changeset {
        changeset(self.store.path(), id)
    }
}

/// The real git the server runs, as an absolute path.
fn real_git(server: &GitServer) -> PathBuf {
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

/// How many times `token` starts a line of `message`.
fn trailer_lines(message: &str, token: &str) -> usize {
    message
        .lines()
        .filter(|line| line.starts_with(token))
        .count()
}

/// A git sync onto a remote that moved relocates the host's signed land onto the remote's head
/// and signs what it makes, as the syncing identity, under `git/lock` and outside the writer
/// lock: the pushed commit is the signed one, and its message holds one trailer block.
#[test]
fn a_git_sync_signs_what_it_relocates() {
    let s = GitSync::new();
    s.mark();
    let mine = s.landed("mine.txt");
    s.server
        .commit_on(REPO, "main", "theirs", &[("theirs.txt", "t\n")]);
    let before = sign_runs(&s.signer).len();
    assert_eq!(before, 1, "the land signed");

    // 1. The sync, its run held: another sync is busy, a ref set is not.
    s.signer.hold();
    let synced = thread::scope(|scope| {
        let sync = scope.spawn(|| s.sync(&[]));
        runs_reach(&s.signer, 2);
        let busy = s.sync(&[]);
        assert_eq!(busy.envelope()["error"]["code"], "E_BUSY", "{busy}");
        let other = s.store.commit(AGENT, "c.txt", "c\n", None);
        let set = ["ref", "set", "work/x", &other, "--create"];
        s.store.run_as(AGENT, &set, &[]).ok();
        s.signer.release();
        sync.join().unwrap()
    });
    let synced = synced.ok();
    assert_eq!(synced["status"], "pushed", "{synced}");

    // 2. main on a changeset signed by the syncing identity, landed from the host's change.
    let runs = sign_runs(&s.signer);
    assert_eq!(runs.len(), 2, "{synced}");
    let head = s.main();
    let cs = s.changeset(&head);
    assert_ne!(head, mine);
    assert!(signed_by(&s.signer, &cs, "agent", &runs[1..]), "{cs:?}");
    assert_eq!(meta(&cs, "lander").as_deref(), Some(AGENT));
    assert_eq!(meta(&cs, "synced_from").as_deref(), Some(mine.as_str()));
    let message = String::from_utf8(cs.message.clone()).unwrap();
    assert_eq!(trailer_lines(&message, SQUASHED_TRAILER), 1, "{message}");

    // 3. The remote holds the signed commit.
    let oid = meta(&cs, "git.oid").expect("git.oid");
    assert_eq!(s.remote_head(), oid);
    let commit = s.remote_commit(&oid);
    assert!(commit.contains("\ngpgsig "), "{commit}");
    assert_eq!(trailer_lines(&commit, SQUASHED_TRAILER), 1, "{commit}");
    s.store.assert_clean("after the signed sync");
}

/// A git sync onto a remote that did not move makes the host's unpublished changeset that is
/// not signed again, signed by the syncing identity, on the one before it; a signed one below
/// it stays as it is. `main` ends on signed changesets with the same trees, and the push sends
/// them.
#[test]
fn a_sync_makes_an_unsigned_unpublished_changeset_again() {
    let s = GitSync::new();
    s.mark();
    let good = s.landed("good.txt");
    let unsigned = s.advanced("unsigned.txt");
    assert_eq!(signature(&s.changeset(&unsigned)), None);

    // 1. The sync: the remote did not move, and the unsigned changeset is made again.
    let synced = s.sync(&[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    let head = s.main();
    assert_ne!(head, unsigned, "{synced}");
    let cs = s.changeset(&head);
    assert_eq!(cs.parents, [changeset_id(&good)], "the signed one stays");
    assert_eq!(cs.root, s.changeset(&unsigned).root, "the same tree");
    let runs = sign_runs(&s.signer);
    assert_eq!(runs.len(), 2, "the land's run, and the sync's");
    assert!(signed_by(&s.signer, &cs, "agent", &runs[1..]), "{cs:?}");
    assert_eq!(meta(&cs, "synced_from").as_deref(), Some(unsigned.as_str()));

    // 2. The remote holds the signed commit.
    let oid = meta(&cs, "git.oid").expect("git.oid");
    assert_eq!(s.remote_head(), oid);

    // 3. Again: everything published, nothing made, no tool run.
    let again = s.sync(&[]).ok();
    assert_eq!(again["status"], "up_to_date", "{again}");
    assert_eq!(s.main(), head);
    assert_eq!(sign_runs(&s.signer).len(), 2);
    s.store.assert_clean("after the sync");
}

/// The identity of the served store's key.
const ADA: &str = "person/ada";

/// The served store.
const SERVED: &str = "acme";

/// The served store's grants: ada reads, pushes and lands.
const WRITE_ACCESS: &str = r#"version = 1

[[grant]]
who = ["person/ada"]
read = true
push = ["**"]
land = ["main"]
"#;

/// A change on `main` of the store at `store` putting `path`, as `who`, `main` moved to it.
fn advance(store: &str, who: &str, path: &str, env: &[(&str, &str)]) -> String {
    let dir = tempfile::tempdir().expect("a temp dir");
    let file = dir.path().join("changes.json");
    let changes = serde_json::json!([{"path": path, "op": "put", "content": {"inline": "x\n"}}]);
    fs::write(&file, changes.to_string()).expect("write the changes");
    let file = path_text(&file);
    let line = [
        "--repo",
        store,
        "--as",
        who,
        "commit",
        "-m",
        path,
        "--changes",
        &file,
        "--advance",
        "main",
    ];
    let made = run(&line, env).ok();
    made["changeset"].as_str().expect("a changeset").to_owned()
}

/// What ref `name` names in the store at `store`.
fn ref_in(store: &str, name: &str) -> Option<String> {
    let refs = run(&["--repo", store, "ref", "list"], &[]).ok();
    let listed = refs["refs"].as_array().expect("refs");
    let found = listed.iter().find(|entry| entry["name"] == name)?;
    Some(found["target"].as_str().expect("a target").to_owned())
}

/// A native sync in mode local relocates the host's change onto the upstream's head and signs
/// what it makes, as the syncing identity, outside the writer lock: `main` on the host ends on
/// the signed changeset, whose message holds one trailer block.
#[test]
fn a_native_sync_in_mode_local_signs_what_it_relocates() {
    let served = ServeSite::new::<Swarmops>();
    served.init(SERVED);
    let upstream = path_text(&served.store(SERVED));
    fs::write(served.store(SERVED).join("access.toml"), WRITE_ACCESS).expect("write access");
    advance(&upstream, &agent(2), "README.md", &[]);

    // 1. The host: a clone, a change of its own, then the file; the upstream moves.
    let git = GitServer::new();
    let home = tempfile::tempdir().expect("a temp HOME");
    let signer = FakeSigner::new();
    let mut env = vec![
        ("SWARMOPS_GIT".to_owned(), path_text(&real_git(&git))),
        ("HOME".to_owned(), path_text(home.path())),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ("GIT_SSH_COMMAND".to_owned(), served.ssh_command(ADA)),
    ];
    env.extend(signer_env(&signer, "agent"));
    let env = vars(&env);
    let host = Store::empty();
    let url = format!("so://ada@hub.example/{SERVED}");
    run(&["--as", AGENT, "clone", &url, "--into", host.path()], &env).ok();
    let mine = advance(host.path(), AGENT, "mine.txt", &env);
    write_signing(host.path(), &marking(AGENT, "agent", Some(false)));
    advance(&upstream, &agent(2), "theirs.txt", &[]);

    // 2. The sync, landed here, its run held while another process moves a ref.
    signer.hold();
    let line = [
        "--repo",
        host.path(),
        "--as",
        AGENT,
        "sync",
        ORIGIN,
        "--no-push",
    ];
    let synced = thread::scope(|scope| {
        let sync = scope.spawn(|| run(&line, &env));
        runs_reach(&signer, 1);
        let other = host.commit(AGENT, "c.txt", "c\n", None);
        let set = [
            "--repo",
            host.path(),
            "--as",
            AGENT,
            "ref",
            "set",
            "work/x",
            &other,
        ];
        run(&[&set[..], &["--create"]].concat(), &env).ok();
        signer.release();
        sync.join().unwrap()
    });
    let synced = synced.ok();
    assert_eq!(synced["status"], "landed_locally", "{synced}");

    // 3. main on the signed changeset, made of the host's change on the upstream's head.
    let runs = sign_runs(&signer);
    assert_eq!(runs.len(), 1, "{synced}");
    let head = ref_in(host.path(), "main").expect("main");
    let cs = changeset(host.path(), &head);
    assert!(signed_by(&signer, &cs, "agent", &runs), "{cs:?}");
    assert_eq!(meta(&cs, "lander").as_deref(), Some(AGENT));
    assert_eq!(meta(&cs, "synced_from").as_deref(), Some(mine.as_str()));
    let upstream_main = ref_in(&upstream, "main").expect("the upstream's main");
    assert_eq!(cs.parents, [changeset_id(&upstream_main)]);
    let message = String::from_utf8(cs.message.clone()).unwrap();
    assert_eq!(trailer_lines(&message, SQUASHED_TRAILER), 1, "{message}");
    let oid = meta(&cs, "git.oid").expect("git.oid");
    assert_eq!(entry_of(host.path(), &oid), Some(changeset_id(&head)));
    let verify = run(&["--repo", host.path(), "verify", "--deep"], &env);
    assert_eq!(verify.exit(), 0, "{verify}");
}

/// A merge changeset made in the store at `store` on `parents`, changing nothing, by [`AGENT`].
fn merge_of(store: &str, parents: &[&str]) -> String {
    let repo = LocalRepo::open(Utf8Path::new(store)).expect("open the store");
    let who = swarmops_core::Signature::new(
        AGENT.as_bytes().to_vec(),
        b"agent@test.swarmops.local".to_vec(),
        1_760_000_100,
        0,
        false,
    )
    .expect("a signature");
    let parents = parents.iter().map(|hex| changeset_id(hex)).collect();
    let req = swarmops_repo::CommitRequest::new(
        parents,
        Vec::new(),
        who.clone(),
        who,
        b"merge\n".to_vec(),
        Vec::new(),
        true,
        None,
    );
    repo.commit(req).expect("the merge").id.to_string()
}

/// A git sync onto a marked `main` whose remote did not move refuses to make again a range
/// that holds a merge (`merge_not_signable`, naming the ref, with a hint that does not say to push
/// with git): nothing is pushed, `main` and the remote stay, no tool runs. Without the merge,
/// the same kind of range is made again and pushed: the refusal is the merge's.
#[test]
fn a_sync_refuses_to_make_an_merge_not_signable_again() {
    // 1. An unsigned change and a merge above it on main, unpublished.
    let s = GitSync::new();
    s.mark();
    let base = s.main();
    let one = s.advanced("one.txt");
    let side = s.store.commit(AGENT, "side.txt", "s\n", Some(&base));
    let merge = merge_of(s.store.path(), &[&one, &side]);
    let set = ["ref", "set", "main", &merge, "--expect", &one];
    s.store.run_as(AGENT, &set, &[]).ok();
    let remote = s.remote_head();
    let journal = s.store.journal_len();

    let refused = s.sync(&[]);
    assert_eq!(s.store.journal_len(), journal, "nothing recorded");
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "merge_not_signable",
        "{refused}"
    );
    assert_eq!(envelope["details"]["ref"], "main", "{refused}");
    assert_eq!(
        envelope["details"]["changeset"],
        merge.as_str(),
        "{refused}"
    );
    let hint = envelope["hint"].as_str().expect("a hint");
    assert!(!hint.contains("git"), "{hint}");
    assert!(hint.contains("since"), "{hint}");
    assert_eq!(s.main(), merge, "main stays");
    assert_eq!(s.remote_head(), remote, "nothing pushed");
    assert!(sign_runs(&s.signer).is_empty(), "no tool ran");

    // 2. A signed land below an unsigned change, and no merge: made again, and pushed.
    let s = GitSync::new();
    s.mark();
    let good = s.landed("good.txt");
    let unsigned = s.advanced("one.txt");
    let synced = s.sync(&[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    let cs = s.changeset(&s.main());
    assert_eq!(cs.parents, [changeset_id(&good)]);
    assert_eq!(meta(&cs, "synced_from").as_deref(), Some(unsigned.as_str()));
}

/// Asserts that `refused` is the signing refusal of the merge `merge` onto `main`, whose hint
/// does not say to push with git.
fn merge_refused(refused: &Run, merge: &str) {
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "merge_not_signable",
        "{refused}"
    );
    assert_eq!(envelope["details"]["ref"], "main", "{refused}");
    assert_eq!(envelope["details"]["changeset"], merge, "{refused}");
    let hint = envelope["hint"].as_str().expect("a hint");
    assert!(!hint.contains("git"), "{hint}");
}

/// A git sync onto a marked `main` whose remote moved, a merge among the changes it would land
/// onto the remote's head, is the signing refusal too: nothing pushed, nothing recorded, no tool.
#[test]
fn a_sync_onto_a_moved_remote_refuses_a_merge_it_would_sign() {
    let s = GitSync::new();
    s.mark();
    let base = s.main();
    let one = s.advanced("one.txt");
    let side = s.store.commit(AGENT, "side.txt", "s\n", Some(&base));
    let merge = merge_of(s.store.path(), &[&one, &side]);
    let set = ["ref", "set", "main", &merge, "--expect", &one];
    s.store.run_as(AGENT, &set, &[]).ok();
    s.server
        .commit_on(REPO, "main", "theirs", &[("theirs.txt", "t\n")]);
    let remote = s.remote_head();

    let refused = s.sync(&[]);
    merge_refused(&refused, &merge);
    assert_eq!(s.main(), merge, "main stays");
    assert_eq!(s.remote_head(), remote, "nothing pushed");
    assert!(sign_runs(&s.signer).is_empty(), "no tool ran");
}

/// A native sync in mode local onto a marked `main`, a merge among the host's changes, is the
/// signing refusal: `main` stays, no tool runs.
#[test]
fn a_native_sync_refuses_a_merge_it_would_sign() {
    let served = ServeSite::new::<Swarmops>();
    served.init(SERVED);
    let upstream = path_text(&served.store(SERVED));
    fs::write(served.store(SERVED).join("access.toml"), WRITE_ACCESS).expect("write access");
    advance(&upstream, &agent(2), "README.md", &[]);
    let git = GitServer::new();
    let home = tempfile::tempdir().expect("a temp HOME");
    let signer = FakeSigner::new();
    let mut env = vec![
        ("SWARMOPS_GIT".to_owned(), path_text(&real_git(&git))),
        ("HOME".to_owned(), path_text(home.path())),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ("GIT_SSH_COMMAND".to_owned(), served.ssh_command(ADA)),
    ];
    env.extend(signer_env(&signer, "agent"));
    let env = vars(&env);
    let host = Store::empty();
    let url = format!("so://ada@hub.example/{SERVED}");
    run(&["--as", AGENT, "clone", &url, "--into", host.path()], &env).ok();

    // A change and a merge above it on the host's main; the upstream moves.
    let base = ref_in(host.path(), "main").expect("main");
    let one = advance(host.path(), AGENT, "one.txt", &env);
    let side = host.commit(AGENT, "side.txt", "s\n", Some(&base));
    let merge = merge_of(host.path(), &[&one, &side]);
    let set = [
        "--repo",
        host.path(),
        "--as",
        AGENT,
        "ref",
        "set",
        "main",
        &merge,
    ];
    run(&[&set[..], &["--expect", &one]].concat(), &env).ok();
    write_signing(host.path(), &marking(AGENT, "agent", Some(false)));
    advance(&upstream, &agent(2), "theirs.txt", &[]);

    let line = ["--repo", host.path(), "--as", AGENT, "sync", ORIGIN];
    let refused = run(&[&line[..], &["--no-push"]].concat(), &env);
    merge_refused(&refused, &merge);
    assert_eq!(ref_in(host.path(), "main").as_deref(), Some(merge.as_str()));
    assert!(sign_runs(&signer).is_empty(), "no tool ran");
}
