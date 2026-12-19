//! `sync` and `sync status` through the binary (M13), offline, against the test kit's loopback
//! server and its merge methods. Written by the M13 plan's task C8b.
//!
//! Each test serves a bare repository with the test kit's [`GitServer`] (git's own smart HTTP on
//! `127.0.0.1`) and runs the binary with a git environment of its own: the server's git in
//! `SWARMOPS_GIT`, an empty `HOME`, no system or global configuration. The tests that make the
//! remote or `main` move in the middle of a sync, or hold it in its fetch, put a stand-in for git
//! in `SWARMOPS_GIT`: a shell script that does its part when the sync's git runs `fetch` or
//! `push`, then runs the real git. They are written for Unix shells, and gated so.
//!
//! ```text
//!   store ── so sync origin ── fetch ─ land onto the remote's head ─ main ─ push ── GitServer
//!                                          (the stand-in moves the remote or main here)
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use swarmops_testkit::remote::{GitServer, HttpAuth, HttpServer, MergeMethod};
use tempfile::TempDir;

use crate::support::{BIN, Run, Store, run, run_bin};

/// The agent the commands that need an identity run as.
const AGENT: &str = "agent/worker-17";

/// The repository every test syncs with.
const REPO: &str = "repo";

/// The remote's name in the store.
const ORIGIN: &str = "origin";

/// A served repository and the git environment the binary runs with.
struct Remote {
    /// The remote's side.
    server: GitServer,
    /// The server's smart HTTP.
    http: HttpServer,
    /// git's empty `HOME` for the product's children, removed when the remote is dropped.
    _home: TempDir,
    /// The variables every run sets.
    env: Vec<(String, String)>,
}

impl Remote {
    /// [`REPO`] served, with two commits on `main`.
    fn new() -> Remote {
        let server = GitServer::new();
        server.create(REPO);
        let http = server.http(HttpAuth::Anonymous);
        let home = tempfile::tempdir().expect("a temp HOME");
        let git = real_git(&server);
        let env = vec![
            ("SWARMOPS_GIT".to_owned(), path_text(&git)),
            ("HOME".to_owned(), path_text(home.path())),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ];
        let remote = Remote {
            server,
            http,
            _home: home,
            env,
        };

        // Two commits, so that the remote has a history below its head.
        remote.commit("first", &[("a.txt", "a\n")]);
        remote.commit("second", &[("b.txt", "b\n")]);
        remote
    }

    /// The repository's HTTP URL.
    fn url(&self) -> String {
        self.http.url(REPO)
    }

    /// A commit on the remote's `main`, as another person pushing would; its id.
    fn commit(&self, message: &str, files: &[(&str, &str)]) -> String {
        self.server.commit_on(REPO, "main", message, files)
    }

    /// The commit the remote's `main` names.
    fn head(&self) -> String {
        self.server
            .rev_parse(REPO, "refs/heads/main")
            .expect("the remote's main")
    }

    /// The variables every run sets, then `extra`, which a later reading takes over.
    fn vars<'a>(&'a self, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let own = self.env.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        own.chain(extra.iter().copied()).collect()
    }

    /// A store that records the remote as [`ORIGIN`], following `main`, without asking it.
    fn added(&self) -> Store {
        let store = Store::init().with_env(&self.vars(&[]));
        let url = self.url();
        let line = ["remote", "add", ORIGIN, url.as_str(), "--branch", "main"];
        store.read(&line).ok();
        store
    }

    /// A store that fetched the remote and whose `main` is at the remote's `main`, as a clone
    /// leaves it.
    fn cloned(&self) -> Store {
        let store = self.added();
        let fetched = store.read(&["fetch", ORIGIN]).ok();
        let head = fetched["head"]["changeset"].as_str().expect("a head");
        let line = ["ref", "set", "main", head, "--create"];
        store.run_as(AGENT, &line, &[]).ok();
        store
    }

    /// The files of the remote's `main`, by path, each with its contents.
    fn files(&self) -> Vec<(String, String)> {
        let bare = self.server.bare(REPO);
        let listed = git_out(
            &self.server,
            &bare,
            &["ls-tree", "-r", "--name-only", "main"],
        );
        listed
            .lines()
            .map(|path| {
                let blob = format!("main:{path}");
                let contents = git_out(&self.server, &bare, &["cat-file", "-p", &blob]);
                (path.to_owned(), contents)
            })
            .collect()
    }

    /// The first parents of the remote's `main`, newest first.
    fn first_parents(&self) -> Vec<String> {
        let bare = self.server.bare(REPO);
        let listed = git_out(&self.server, &bare, &["rev-list", "--first-parent", "main"]);
        listed.lines().map(str::to_owned).collect()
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

/// `path` as text.
fn path_text(path: &Path) -> String {
    path.to_str().expect("UTF-8 temp paths").to_owned()
}

/// What plain git with `args` prints on the repository `git_dir`; a failure fails the test.
fn git_out(server: &GitServer, git_dir: &Path, args: &[&str]) -> String {
    let output = server
        .command()
        .arg("--git-dir")
        .arg(git_dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8")
        .trim_end()
        .to_owned()
}

/// The changeset `main` names in `store`, if it exists.
fn main_at(store: &Store) -> Option<String> {
    let refs = store.read(&["ref", "list"]).ok();
    let listed = refs["refs"].as_array().expect("refs");
    let main = listed.iter().find(|entry| entry["name"] == "main")?;
    Some(main["target"].as_str().expect("a target").to_owned())
}

/// Commits `content` at `path` on `main` and moves `main` to it; the changeset.
fn land(store: &Store, path: &str, content: &str) -> String {
    let old = main_at(store);
    let new = store.commit(AGENT, path, content, old.as_deref());

    // main moved from what it named, or made.
    let mut line = vec!["ref", "set", "main", new.as_str()];
    match &old {
        Some(old) => line.extend(["--expect", old.as_str()]),
        None => line.push("--create"),
    }
    store.run_as(AGENT, &line, &[]).ok();
    new
}

/// `sync <args…>` on `store` as [`AGENT`].
fn sync(store: &Store, args: &[&str]) -> Run {
    let mut line = vec!["sync", ORIGIN];
    line.extend_from_slice(args);
    store.run_as(AGENT, &line, &[])
}

/// `sync <args…>` on `store` as [`AGENT`], with `remote`'s variables and then `env` set.
fn sync_with(remote: &Remote, store: &Store, args: &[&str], env: &[(&str, &str)]) -> Run {
    let mut line = vec!["--repo", store.path(), "--as", AGENT, "sync", ORIGIN];
    line.extend_from_slice(args);
    run(&line, &remote.vars(env))
}

/// The parents of changeset `id` in `store`.
fn parents(store: &Store, id: &str) -> Vec<String> {
    let shown = store.show(id);
    let listed = shown["parents"].as_array().expect("parents");
    listed
        .iter()
        .map(|parent| parent.as_str().expect("an id").to_owned())
        .collect()
}

/// The changeset of the remote's head, as a fetch of it reports.
fn changeset_of(store: &Store) -> String {
    let fetched = store.read(&["fetch", ORIGIN]).ok();
    fetched["head"]["changeset"]
        .as_str()
        .expect("a head")
        .to_owned()
}

/// A stand-in for git: `script` runs first, with `$@` git's arguments, then the real git. The
/// value for `SWARMOPS_GIT`.
#[cfg(unix)]
fn stand_in(remote: &Remote, dir: &Path, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt as _;

    let program = dir.join("git");
    let real = real_git(&remote.server);
    let text = format!("#!/bin/sh\n{script}\nexec '{}' \"$@\"\n", path_text(&real));
    fs::write(&program, text).expect("write the stand-in");
    let mut mode = fs::metadata(&program).expect("the stand-in").permissions();
    mode.set_mode(0o755);
    fs::set_permissions(&program, mode).expect("make the stand-in runnable");
    path_text(&program)
}

/// The shell test that holds when git's arguments name the subcommand `verb` and the stand-in
/// has not acted yet (`mark` absent): then it marks that it acts.
#[cfg(unix)]
fn first(verb: &str, mark: &Path) -> String {
    format!(
        "act=no\nfor arg in \"$@\"; do [ \"$arg\" = {verb} ] && act=yes; done\n\
         if [ $act = yes ] && [ ! -e '{mark}' ]; then\n  : > '{mark}'\n",
        mark = path_text(mark)
    )
}

/// A stand-in that moves the remote's `main` to `to`, by force, just before the sync's first
/// push: another writer pushing between the sync's fetch and its push.
#[cfg(unix)]
fn moving_remote(remote: &Remote, dir: &Path, to: &str) -> String {
    let real = path_text(&real_git(&remote.server));
    let bare = path_text(&remote.server.bare(REPO));
    let script = format!(
        "{}  '{real}' --git-dir '{bare}' update-ref refs/heads/main {to} >/dev/null 2>&1\nfi",
        first("push", &dir.join("moved"))
    );
    stand_in(remote, dir, &script)
}

/// A stand-in that moves `store`'s `main` from `from` to `to` during the sync's first fetch:
/// another agent landing while the sync works.
#[cfg(unix)]
fn moving_main(remote: &Remote, store: &Store, dir: &Path, from: &str, to: &str) -> String {
    let script = format!(
        "{}  '{BIN}' --repo '{}' --as agent/other ref set main {to} --expect {from} \
         >/dev/null 2>&1\nfi",
        first("fetch", &dir.join("moved")),
        store.path()
    );
    stand_in(remote, dir, &script)
}

/// A commit on the remote's side branch `next`, cut at the remote's head, holding `path`: what
/// another writer pushes to `main` while a sync runs; its id.
fn side_commit(remote: &Remote, path: &str, contents: &str) -> String {
    let head = remote.head();
    remote.server.move_to(REPO, "next", &head);
    remote
        .server
        .commit_on(REPO, "next", "theirs, later", &[(path, contents)])
}

/// A sync with nothing on either side changes nothing: `up_to_date`, `main` and the remote as
/// they were, nothing landed or dropped.
#[test]
fn sync_up_to_date_changes_nothing() {
    let remote = Remote::new();
    let store = remote.cloned();
    let main = main_at(&store).expect("main");
    let head = remote.head();

    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "up_to_date", "{synced}");
    assert_eq!(synced["attempts"], 1);
    assert_eq!(synced["published"], json!([]));
    assert_eq!(synced["dropped"], json!([]));
    assert_eq!(synced["main"], json!({"old": main, "new": main}));
    assert_eq!(synced["remote_head"], json!({"old": head, "new": head}));
    assert_eq!(main_at(&store), Some(main));
    assert_eq!(remote.head(), head);
}

/// When only the remote moved, `main` fast-forwards to the remote's head and nothing is sent.
#[test]
fn sync_fast_forwards_main_when_only_the_remote_moved() {
    let remote = Remote::new();
    let store = remote.cloned();
    let main = main_at(&store).expect("main");
    let theirs = remote.commit("theirs", &[("c.txt", "c\n")]);

    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    assert_eq!(synced["published"], json!([]));
    assert_eq!(synced["remote_head"]["new"], theirs.as_str());
    assert_eq!(synced["main"]["old"], main.as_str());
    let now = main_at(&store).expect("main");
    assert_eq!(synced["main"]["new"], now.as_str());
    assert_eq!(now, changeset_of(&store));
    assert_eq!(remote.head(), theirs);
}

/// When only `main` moved, its changes are pushed as they are: nothing is landed again.
#[test]
fn sync_pushes_when_only_main_moved() {
    let remote = Remote::new();
    let store = remote.cloned();
    let old_head = remote.head();
    let mine = land(&store, "mine.txt", "mine\n");

    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    let published = synced["published"].as_array().expect("published");
    assert_eq!(published.len(), 1, "{synced}");
    assert_eq!(published[0]["changeset"], mine.as_str());
    assert_eq!(published[0]["landed_as"], mine.as_str());
    assert_eq!(published[0]["sha"], remote.head().as_str());
    assert_eq!(main_at(&store), Some(mine));
    assert_eq!(synced["remote_head"]["old"], old_head.as_str());
    assert_eq!(synced["remote_head"]["new"], remote.head().as_str());
}

/// When both moved, `main`'s change lands onto the remote's head as a new changeset, `main`
/// moves there, and the push sends it: the remote's first parents hold the change once, above
/// the remote's own commit, and its tree holds both sides.
#[test]
fn sync_lands_onto_the_remote_head_and_pushes() {
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "mine.txt", "mine\n");
    let theirs = remote.commit("theirs", &[("theirs.txt", "theirs\n")]);

    // 1. The sync.
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_eq!(synced["attempts"], 1);
    let published = synced["published"].as_array().expect("published");
    assert_eq!(published.len(), 1, "{synced}");
    let landed = published[0]["landed_as"].as_str().expect("landed_as");
    assert_eq!(published[0]["changeset"], mine.as_str());
    assert_ne!(landed, mine);
    assert_eq!(published[0]["sha"], remote.head().as_str());

    // 2. main names the landed change, on the remote's head.
    assert_eq!(main_at(&store).as_deref(), Some(landed));
    assert_eq!(synced["main"]["new"], landed);
    let onto = parents(&store, landed);
    assert_eq!(onto.len(), 1);
    assert_eq!(remote.first_parents()[1], theirs);

    // 3. The remote holds both sides.
    let files = remote.files();
    assert!(
        files.contains(&("mine.txt".to_owned(), "mine".to_owned())),
        "{files:?}"
    );
    assert!(
        files.contains(&("theirs.txt".to_owned(), "theirs".to_owned())),
        "{files:?}"
    );
}

/// `--no-push` lands onto the remote's head and moves `main`, and sends nothing.
#[test]
fn sync_no_push_moves_main_only() {
    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    let theirs = remote.commit("theirs", &[("theirs.txt", "theirs\n")]);

    let synced = sync(&store, &["--no-push"]).ok();
    assert_eq!(synced["status"], "landed_locally", "{synced}");
    let published = synced["published"].as_array().expect("published");
    assert_eq!(published.len(), 1, "{synced}");
    let landed = published[0]["landed_as"].as_str().expect("landed_as");
    assert_eq!(main_at(&store).as_deref(), Some(landed));
    assert_eq!(remote.head(), theirs);
    assert_eq!(synced["remote_head"], json!({"old": theirs, "new": theirs}));
}

/// The remote moved by another writer between the sync's fetch and its push: the lease fails,
/// and the next attempt fetches, lands onto the new head and pushes. The remote holds the
/// change once.
#[cfg(unix)]
#[test]
fn sync_retries_when_the_remote_moves_between_fetch_and_push() {
    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    let later = side_commit(&remote, "later.txt", "later\n");
    let dir = tempfile::tempdir().expect("a temp dir");
    let git = moving_remote(&remote, dir.path(), &later);

    let synced = sync_with(&remote, &store, &[], &[("SWARMOPS_GIT", &git)]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_eq!(synced["attempts"], 2, "{synced}");

    // The remote: the change once, on top of the other writer's commit.
    let chain = remote.first_parents();
    assert_eq!(chain[1], later, "{chain:?}");
    let files = remote.files();
    assert!(
        files.contains(&("mine.txt".to_owned(), "mine".to_owned())),
        "{files:?}"
    );
    assert!(
        files.contains(&("later.txt".to_owned(), "later".to_owned())),
        "{files:?}"
    );
    assert_eq!(chain.len(), 4, "{chain:?}");
}

/// `main` moved by another agent while the sync works: its compare-and-swap fails, and the next
/// attempt lands `main`'s new changes too, without a new fetch.
#[cfg(unix)]
#[test]
fn sync_retries_when_main_moves_under_it() {
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "mine.txt", "mine\n");
    let other = store.commit(AGENT, "other.txt", "other\n", Some(&mine));
    remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let dir = tempfile::tempdir().expect("a temp dir");
    let git = moving_main(&remote, &store, dir.path(), &mine, &other);

    let synced = sync_with(&remote, &store, &[], &[("SWARMOPS_GIT", &git)]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_eq!(synced["attempts"], 2, "{synced}");
    let published = synced["published"].as_array().expect("published");
    let changes: Vec<&str> = published
        .iter()
        .map(|change| change["changeset"].as_str().expect("an id"))
        .collect();
    assert_eq!(changes, [mine.as_str(), other.as_str()], "{synced}");
    assert_eq!(synced["main"]["old"], mine.as_str());

    // The remote holds both.
    let files = remote.files();
    assert!(
        files.contains(&("mine.txt".to_owned(), "mine".to_owned())),
        "{files:?}"
    );
    assert!(
        files.contains(&("other.txt".to_owned(), "other".to_owned())),
        "{files:?}"
    );
}

/// Attempts used up: a remote that moved is `E_REMOTE_DIVERGED` `remote_moved` with
/// `main_moved: true` (main names the landed change), and a `main` that moved is
/// `E_CAS_RETRY_EXHAUSTED` with `main_moved: false` (main is the other agent's).
#[cfg(unix)]
#[test]
fn sync_exhausted_reports_main_moved() {
    // 1. The remote moved before the one push, main landed onto it.
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "mine.txt", "mine\n");
    remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let later = side_commit(&remote, "later.txt", "later\n");
    let dir = tempfile::tempdir().expect("a temp dir");
    let git = moving_remote(&remote, dir.path(), &later);
    let failed = sync_with(
        &remote,
        &store,
        &["--max-attempts", "1"],
        &[("SWARMOPS_GIT", &git)],
    );
    let error = failed.err("E_REMOTE_DIVERGED");
    assert_eq!(error["details"]["reason"], "remote_moved", "{failed}");
    assert_eq!(error["details"]["main_moved"], true, "{failed}");
    let main = main_at(&store).expect("main");
    assert_ne!(main, mine);
    assert_eq!(remote.head(), later);

    // 2. main moved before its one move.
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "mine.txt", "mine\n");
    let other = store.commit(AGENT, "other.txt", "other\n", Some(&mine));
    let theirs = remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let dir = tempfile::tempdir().expect("a temp dir");
    let git = moving_main(&remote, &store, dir.path(), &mine, &other);
    let failed = sync_with(
        &remote,
        &store,
        &["--max-attempts", "1"],
        &[("SWARMOPS_GIT", &git)],
    );
    let error = failed.err("E_CAS_RETRY_EXHAUSTED");
    assert_eq!(error["details"]["main_moved"], false, "{failed}");
    assert_eq!(main_at(&store), Some(other));
    assert_eq!(remote.head(), theirs);
}

/// The golden envelope of `E_CAS_RETRY_EXHAUSTED` (exit 4, retryable): a sync of one attempt
/// whose git stand-in moves `main` before the sync's own move. Its details name the remote, the
/// branch, the attempts and `main_moved`, and no id, so the envelope without its `meta` is the
/// same in every run.
#[cfg(unix)]
#[test]
fn cas_retry_exhausted_golden() {
    // 1. A change landed on main, another agent's change on it, and the remote moved.
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "mine.txt", "mine\n");
    let other = store.commit(AGENT, "other.txt", "other\n", Some(&mine));
    remote.commit("theirs", &[("theirs.txt", "theirs\n")]);

    // 2. The sync's one attempt loses main to the stand-in.
    let dir = tempfile::tempdir().expect("a temp dir");
    let git = moving_main(&remote, &store, dir.path(), &mine, &other);
    let failed = sync_with(
        &remote,
        &store,
        &["--max-attempts", "1"],
        &[("SWARMOPS_GIT", &git)],
    );
    let error = failed.err("E_CAS_RETRY_EXHAUSTED");
    assert_eq!(
        (&error["exit"], &error["retryable"]),
        (&4.into(), &true.into())
    );

    // 3. The golden: the envelope without its `meta`.
    let mut envelope = failed.envelope();
    let meta = envelope.as_object_mut().expect("an object").remove("meta");
    assert!(meta.is_some(), "{failed}");
    insta::assert_json_snapshot!(envelope);
}

/// A push the remote refuses leaves `main` landed on the remote's head: the error says so, and
/// hints at a push to another branch for a pull request.
#[test]
fn sync_push_refused_leaves_main_landed() {
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "mine.txt", "mine\n");
    let theirs = remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    remote
        .server
        .decline(REPO, "main", "main is protected: open a pull request");

    let failed = sync(&store, &[]);
    let error = failed.err("E_REMOTE_REJECTED");
    assert_eq!(error["details"]["reason"], "declined", "{failed}");
    assert_eq!(error["details"]["main_moved"], true, "{failed}");
    // The way back is a land: main moves only forward (the M15 design §4).
    assert_eq!(
        error["hint"],
        "main holds the landed changes: swarmops push origin main:<a branch of yours>, then have \
         it merged or landed on the remote (a pull request on a git host; on a SwarmOps remote, \
         whoever holds the land grant); to take main back, land a change that reverts them",
        "{failed}"
    );

    // main names the landed change, on the remote's head; the remote did not move.
    let main = main_at(&store).expect("main");
    assert_ne!(main, mine);
    assert_eq!(remote.head(), theirs);
    assert_eq!(parents(&store, &main), [changeset_of(&store)]);
}

/// A change that conflicts with the remote's head is `E_CONFLICT`, naming the change and what it
/// landed onto; nothing moves and nothing is sent.
#[test]
fn sync_conflict_moves_nothing() {
    let remote = Remote::new();
    let store = remote.cloned();
    let mine = land(&store, "a.txt", "mine\n");
    let theirs = remote.commit("theirs", &[("a.txt", "theirs\n")]);

    let failed = sync(&store, &[]);
    let error = failed.err("E_CONFLICT");
    assert_eq!(error["details"]["change"], mine.as_str(), "{failed}");
    assert_eq!(error["details"]["onto"], changeset_of(&store).as_str());
    assert_eq!(main_at(&store), Some(mine));
    assert_eq!(remote.head(), theirs);
}

/// `envelope` without its `meta`, each id of `ids` replaced by its name: ids that change from
/// run to run, kept out of a golden.
fn masked(mut envelope: Value, ids: &[(&str, &str)]) -> Value {
    let meta = envelope.as_object_mut().expect("an object").remove("meta");
    assert!(meta.is_some(), "{envelope}");
    let mut text = envelope.to_string();
    for (id, name) in ids {
        text = text.replace(id, name);
    }
    serde_json::from_str(&text).expect("JSON")
}

/// A sync that the remote's state refuses moves nothing: `main` and the remote as they were,
/// no frame (the fetch before it imported the remote's head already).
fn refused_whole(remote: &Remote, store: &Store, main: &str, head: &str) -> Run {
    let journal = store.journal_len();
    let failed = sync(store, &[]);
    failed.err("E_REF_PROTECTED");
    assert_eq!(main_at(store).as_deref(), Some(main), "{failed}");
    assert_eq!(remote.head(), head, "{failed}");
    assert_eq!(store.journal_len(), journal, "{failed}");
    failed
}

/// The remote's `main` forced back to `to`, then on to a commit of another writer; that commit.
fn forced_back(remote: &Remote, to: &str) -> String {
    remote.server.move_to(REPO, "next", to);
    let files = [("forced.txt", "forced\n")];
    let forced = (remote.server).commit_on(REPO, "next", "forced", &files);
    remote.server.move_to(REPO, "main", &forced);
    forced
}

/// A remote forced back below a change a sync published: the next sync refuses to move `main`
/// below what it published (the M16 design §3), `E_REF_PROTECTED` naming the remote; nothing
/// moves, the fetch's tracking ref stays, and a rerun refuses again. A merge on the remote that
/// keeps the old head as its first parent lets the sync go on.
#[test]
fn sync_refuses_after_a_remote_force_push() {
    // 1. A change published by a sync.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    let mine = land(&store, "mine.txt", "mine\n");
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    let published = remote.head();

    // 2. The remote forced back to the commit below it, then on to another.
    let forced = forced_back(&remote, &before);
    let target = changeset_of(&store);

    // 3. Refused whole, naming main's change, the remote's head and the remote; again on a rerun.
    let failed = refused_whole(&remote, &store, &mine, &forced);
    let error = failed.err("E_REF_PROTECTED");
    assert_eq!(
        (&error["exit"], &error["retryable"]),
        (&1.into(), &false.into())
    );
    let details = json!({"name": "main", "changeset": mine, "target": target, "remote": ORIGIN});
    assert_eq!(error["details"], details, "{failed}");
    let again = refused_whole(&remote, &store, &mine, &forced);
    assert_eq!(again.err("E_REF_PROTECTED")["details"], details, "{again}");

    // 4. The fetch's result stays: the tracking ref names the forced head.
    let status = store.read(&["sync", "status", ORIGIN]).ok();
    assert_eq!(status["remote_head"]["sha"], forced.as_str(), "{status}");

    // 5. The golden.
    let ids = [(mine.as_str(), "[main]"), (target.as_str(), "[target]")];
    insta::assert_json_snapshot!(masked(failed.envelope(), &ids));

    // 6. The way on: a merge that keeps the old head as its first parent.
    remote.server.move_to(REPO, "main", &published);
    let merged = (remote.server).merge(REPO, MergeMethod::Commit, "next", "main");
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    assert_eq!(remote.head(), merged);
    assert_eq!(parents(&store, &main_at(&store).expect("main"))[0], mine);
}

/// A `push` of `main` to the followed branch sets the floor as a sync does: forced back below
/// it, the remote is refused by the next sync (the M16 design §3).
#[test]
fn sync_refuses_after_a_pushed_main_was_forced_back() {
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    let mine = land(&store, "mine.txt", "mine\n");
    let pushed = store.read(&["push", ORIGIN, "main"]).ok();
    assert_eq!(pushed["status"], "pushed", "{pushed}");
    let forced = forced_back(&remote, &before);
    changeset_of(&store);

    let failed = refused_whole(&remote, &store, &mine, &forced);
    let error = failed.err("E_REF_PROTECTED");
    assert_eq!(error["details"]["changeset"], mine.as_str(), "{failed}");
}

/// Without the published ref (dropped here with its remote by `remote remove`, lost as a rebuilt
/// mirror loses it) the floor is the sync's base (the M16 design §3): after a remote force push
/// the sync lands `main`'s change again onto the forced head, as before.
#[test]
fn sync_without_a_published_ref_keeps_the_base_floor() {
    // 1. A change published by a sync, the remote forced below it.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    land(&store, "mine.txt", "mine\n");
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    let forced = forced_back(&remote, &before);

    // 2. The remote removed and added again: its mirror refs, the published one too, are gone.
    store.read(&["remote", "remove", ORIGIN]).ok();
    let url = remote.url();
    let line = ["remote", "add", ORIGIN, url.as_str(), "--branch", "main"];
    store.read(&line).ok();

    // 3. The sync lands main's change onto the forced head.
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_eq!(remote.first_parents()[1], forced);
}

/// The store's git mirror, below the store's root.
const MIRROR: &str = "git/mirror.git";

/// The mirror ref that holds the floor of [`ORIGIN`]'s `branch`.
fn floor_ref(branch: &str) -> String {
    format!("refs/published/{ORIGIN}/{branch}")
}

/// The floors `store`'s mirror holds, by ref name, each with the commit it names.
fn floors(remote: &Remote, store: &Store) -> Vec<(String, String)> {
    let mirror = Path::new(store.path()).join(MIRROR);
    let format = "--format=%(refname) %(objectname)";
    let listed = git_out(
        &remote.server,
        &mirror,
        &["for-each-ref", format, "refs/published"],
    );
    listed
        .lines()
        .map(|line| {
            let (name, commit) = line.split_once(' ').expect("a ref and its commit");
            (name.to_owned(), commit.to_owned())
        })
        .collect()
}

/// A sync that only fast-forwards `main` sets the floor too (the M16 design §3): the remote
/// forced back below the head `main` was moved to is refused by the next sync, which would
/// otherwise land the remote's own dropped commit onto the forced head and push it back.
#[test]
fn sync_after_a_fast_forward_meets_a_forced_remote() {
    // 1. Only the remote moved: main fast-forwards, and the floor is the remote's head.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    let theirs = remote.commit("theirs", &[("c.txt", "c\n")]);
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    let main = main_at(&store).expect("main");
    assert_eq!(floors(&remote, &store), [(floor_ref("main"), theirs)]);

    // 2. The remote forced back to the commit below it, then on to another.
    let forced = forced_back(&remote, &before);
    let target = changeset_of(&store);

    // 3. Refused whole, naming main, the remote's head and the remote.
    let failed = refused_whole(&remote, &store, &main, &forced);
    let error = failed.err("E_REF_PROTECTED");
    let details = json!({"name": "main", "changeset": main, "target": target, "remote": ORIGIN});
    assert_eq!(error["details"], details, "{failed}");
}

/// A `push` of `main` to the followed branch sets the floor, whether it sends nothing or moves
/// the remote, and moves a floor that is there: forced back to the older floor, which the forced
/// head still holds, the remote is refused by the next sync.
#[test]
fn a_push_to_main_sets_the_floor() {
    // 1. No floor after a clone; a push with nothing to send sets it.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    assert_eq!(floors(&remote, &store), Vec::new());
    let pushed = store.read(&["push", ORIGIN, "main"]).ok();
    assert_eq!(pushed["status"], "up_to_date", "{pushed}");
    assert_eq!(
        floors(&remote, &store),
        [(floor_ref("main"), before.clone())]
    );

    // 2. A push that moves the remote moves the floor to the remote's new head.
    let mine = land(&store, "mine.txt", "mine\n");
    let pushed = store.read(&["push", ORIGIN, "main"]).ok();
    assert_eq!(pushed["status"], "pushed", "{pushed}");
    assert_eq!(
        floors(&remote, &store),
        [(floor_ref("main"), remote.head())]
    );

    // 3. Forced back to the older floor and on: refused, by the floor the push set.
    let forced = forced_back(&remote, &before);
    changeset_of(&store);
    let failed = refused_whole(&remote, &store, &mine, &forced);
    let error = failed.err("E_REF_PROTECTED");
    assert_eq!(error["details"]["changeset"], mine.as_str(), "{failed}");
}

/// Only `main` pushed to the followed branch sets the floor. `main` pushed to another branch
/// writes no floor for that branch and leaves the followed one's; another ref pushed to the
/// followed branch leaves it too, so a remote forced back below that push is synced onto, as
/// one whose head `main` was never matched to.
#[test]
fn a_push_to_another_branch_leaves_the_floor() {
    // 1. The floor of an up-to-date sync.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "up_to_date", "{synced}");
    let floor = [(floor_ref("main"), before.clone())];
    assert_eq!(floors(&remote, &store), floor);

    // 2. main to another branch: the remote's branch is made, and the floors are as they were.
    let mine = land(&store, "mine.txt", "mine\n");
    let pushed = store.read(&["push", ORIGIN, "main:feature"]).ok();
    assert_eq!(pushed["status"], "created", "{pushed}");
    assert!(
        remote
            .server
            .rev_parse(REPO, "refs/heads/feature")
            .is_some()
    );
    assert_eq!(floors(&remote, &store), floor);

    // 3. Another ref to the followed branch: the remote moves, and the floors are as they were.
    let line = ["ref", "set", "side", mine.as_str(), "--create"];
    store.run_as(AGENT, &line, &[]).ok();
    let pushed = store.read(&["push", ORIGIN, "side:main"]).ok();
    assert_eq!(pushed["status"], "pushed", "{pushed}");
    assert_ne!(remote.head(), before);
    assert_eq!(floors(&remote, &store), floor);

    // 4. Forced back below that push: the forced head holds the floor, and main lands onto it.
    let forced = forced_back(&remote, &before);
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_eq!(remote.first_parents()[1], forced);
}

/// A floor that names a commit the store never imported (a mirror another tool wrote to) is no
/// floor: the sync goes on from its base, and sets the floor to the remote's head.
#[test]
fn an_unknown_floor_is_no_refusal() {
    // 1. A commit in the mirror alone, and the floor naming it.
    let remote = Remote::new();
    let store = remote.cloned();
    let mirror = Path::new(store.path()).join(MIRROR);
    let tracking = format!("refs/remotes/{ORIGIN}/main");
    let tree = format!("{tracking}^{{tree}}");
    let made = ["commit-tree", tree.as_str(), "-m", "unknown"];
    let unknown = git_out(&remote.server, &mirror, &made);
    let floor = floor_ref("main");
    let set = ["update-ref", floor.as_str(), unknown.as_str()];
    git_out(&remote.server, &mirror, &set);
    assert_eq!(floors(&remote, &store), [(floor.clone(), unknown)]);

    // 2. The remote moved: main fast-forwards, and the floor is the remote's head.
    let theirs = remote.commit("theirs", &[("c.txt", "c\n")]);
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    assert_eq!(main_at(&store), Some(changeset_of(&store)));
    assert_eq!(floors(&remote, &store), [(floor, theirs)]);
}

/// A floor the store knows but `main` does not hold on its first-parent chain (`main` was never
/// moved to that fetched commit) is no floor (the M16 design §3): a remote forced below it is
/// synced onto from the base, and the floor is then the pushed head.
#[test]
fn a_floor_off_main_s_chain_is_no_refusal() {
    // 1. The remote's next commit fetched, main left below it, and the floor naming it.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    let theirs = remote.commit("theirs", &[("c.txt", "c\n")]);
    changeset_of(&store);
    let mirror = Path::new(store.path()).join(MIRROR);
    let floor = floor_ref("main");
    let set = ["update-ref", floor.as_str(), theirs.as_str()];
    git_out(&remote.server, &mirror, &set);
    assert_eq!(floors(&remote, &store), [(floor.clone(), theirs)]);

    // 2. The remote forced back below that commit: main's change lands onto the forced head.
    let forced = forced_back(&remote, &before);
    land(&store, "mine.txt", "mine\n");
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_eq!(remote.first_parents()[1], forced);
    assert_eq!(floors(&remote, &store), [(floor, remote.head())]);
}

/// A sync that makes `main` (a store with none yet) sets the floor to the remote's head, and a
/// remote forced back below it is refused by the next sync (the M16 design §3).
#[test]
fn a_sync_that_makes_main_sets_the_floor() {
    // 1. No main: the sync makes it at the remote's head, which is the floor.
    let remote = Remote::new();
    let store = remote.added();
    let head = remote.head();
    let below = remote.first_parents()[1].clone();
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    let main = main_at(&store).expect("main");
    assert_eq!(floors(&remote, &store), [(floor_ref("main"), head)]);

    // 2. Forced back below it and on: refused, naming main.
    let forced = forced_back(&remote, &below);
    changeset_of(&store);
    let failed = refused_whole(&remote, &store, &main, &forced);
    let error = failed.err("E_REF_PROTECTED");
    assert_eq!(error["details"]["changeset"], main.as_str(), "{failed}");
}

/// A `sync --no-push` that lands `main`'s change onto the remote's head sets the floor to that
/// head, the remote commit `main` now holds as its first parent (the M16 design §3): forced back
/// below it, the remote is refused by the next sync, which names that commit's changeset.
#[test]
fn a_sync_landed_locally_meets_a_forced_remote() {
    // 1. Both sides moved; landed without a push, the floor is the remote's head.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    land(&store, "mine.txt", "mine\n");
    let theirs = remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let synced = sync(&store, &["--no-push"]).ok();
    assert_eq!(synced["status"], "landed_locally", "{synced}");
    let main = main_at(&store).expect("main");
    let held = parents(&store, &main)[0].clone();
    assert_eq!(floors(&remote, &store), [(floor_ref("main"), theirs)]);

    // 2. Forced back below that head and on: refused whole, by the floor.
    let forced = forced_back(&remote, &before);
    let target = changeset_of(&store);
    let failed = refused_whole(&remote, &store, &main, &forced);
    let error = failed.err("E_REF_PROTECTED");
    let details = json!({"name": "main", "changeset": held, "target": target, "remote": ORIGIN});
    assert_eq!(error["details"], details, "{failed}");
}

/// A sync whose every change the remote holds already (a pull request merged by rebase) ends as
/// a fast-forward after its lands are dropped, and sets the floor to the remote's head as the
/// other endings do (the M16 design §3): forced back below it, the remote is refused.
#[test]
fn a_sync_that_drops_every_change_sets_the_floor() {
    // 1. main's change pushed to a feature branch, which the remote rebases onto its main.
    let remote = Remote::new();
    let store = remote.cloned();
    let before = remote.head();
    land(&store, "mine.txt", "mine\n");
    store.read(&["push", ORIGIN, "main:feature"]).ok();
    (remote.server).commit_on(REPO, "main", "theirs", &[("theirs.txt", "theirs\n")]);
    let rebased = (remote.server).merge(REPO, MergeMethod::Rebase, "feature", "main");

    // 2. Nothing left to land: main fast-forwards, and the floor is the remote's head.
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    assert_eq!(synced["dropped"].as_array().map(Vec::len), Some(1));
    assert_eq!(synced["published"], json!([]), "{synced}");
    let main = main_at(&store).expect("main");
    assert_eq!(floors(&remote, &store), [(floor_ref("main"), rebased)]);

    // 3. Forced back below it and on: refused, naming main.
    let forced = forced_back(&remote, &before);
    changeset_of(&store);
    let failed = refused_whole(&remote, &store, &main, &forced);
    let error = failed.err("E_REF_PROTECTED");
    assert_eq!(error["details"]["changeset"], main.as_str(), "{failed}");
}

/// With nothing unpublished, a remote head that holds the published `main` only as a merge's
/// second parent is refused: a fast-forward there would take `main` off its first-parent history
/// (the M16 design §3).
#[test]
fn sync_refuses_a_fast_forward_that_drops_main_to_a_second_parent() {
    // 1. main published by an up-to-date sync; the remote's head then a merge whose first parent
    //    is a side commit cut below main.
    let remote = Remote::new();
    let store = remote.cloned();
    let main = main_at(&store).expect("main");
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "up_to_date", "{synced}");
    let below = remote.first_parents()[1].clone();
    remote.server.move_to(REPO, "next", &below);
    (remote.server).commit_on(REPO, "next", "side", &[("side.txt", "side\n")]);
    let merged = (remote.server).merge(REPO, MergeMethod::Commit, "main", "next");
    remote.server.move_to(REPO, "main", &merged);
    let target = changeset_of(&store);

    // 2. Refused whole, naming main itself.
    let failed = refused_whole(&remote, &store, &main, &merged);
    let error = failed.err("E_REF_PROTECTED");
    let details = json!({"name": "main", "changeset": main, "target": target, "remote": ORIGIN});
    assert_eq!(error["details"], details, "{failed}");
    let ids = [(main.as_str(), "[main]"), (target.as_str(), "[target]")];
    insta::assert_json_snapshot!(masked(failed.envelope(), &ids));
}

/// A pull request merged by a merge commit above what a sync published: the merge holds the
/// unpublished lands only as its second parent and the published head on its first-parent
/// chain, so the sync fast-forwards (the M16 design §3).
#[test]
fn sync_fast_forwards_a_merge_commit_above_the_published_head() {
    // 1. A change published by a sync, then two pushed to a feature branch only.
    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    land(&store, "feature/one.txt", "one\n");
    let feature = land(&store, "feature/two.txt", "two\n");
    store.read(&["push", ORIGIN, "main:feature"]).ok();

    // 2. Another writer on main, then the feature merged by a merge commit.
    let files = [("theirs.txt", "theirs\n")];
    (remote.server).commit_on(REPO, "main", "theirs", &files);
    let merged = (remote.server).merge(REPO, MergeMethod::Commit, "feature", "main");

    // 3. A fast-forward to the merge, the feature kept as its second parent.
    let synced = sync(&store, &[]).ok();
    assert_eq!(synced["status"], "fast_forwarded", "{synced}");
    assert_eq!(remote.head(), merged);
    assert_eq!(parents(&store, &main_at(&store).expect("main"))[1], feature);
}

/// A sync moves `main`, so it needs an identity.
#[test]
fn sync_needs_an_identity() {
    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    let head = remote.head();

    let failed = store.read(&["sync", ORIGIN]);
    failed.err("E_IDENTITY_REQUIRED");
    assert_eq!(remote.head(), head);
}

/// The remote's `main` naming a tree: the sync's fetch refuses its import with
/// `E_GIT_REF_NOT_FOUND`, whose `details.git_ref` is the incoming ref the import read.
#[test]
fn sync_of_a_tree_names_the_incoming_ref() {
    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    let before = main_at(&store);

    // 1. The remote's main at its own tree, written past git's refusal to.
    let bare = remote.server.bare(REPO);
    let tree = git_out(&remote.server, &bare, &["rev-parse", "main^{tree}"]);
    let main_file = bare.join("refs").join("heads").join("main");
    fs::write(main_file, format!("{tree}\n")).expect("write the remote's main");

    // 2. Refused at the import, by the ref it read.
    let failed = sync(&store, &[]);
    let error = failed.err("E_GIT_REF_NOT_FOUND");
    let incoming = format!("refs/incoming/{ORIGIN}/heads/main");
    assert_eq!(error["details"]["git_ref"], incoming.as_str(), "{failed}");
    assert_eq!(error["details"]["kind"], "tree", "{failed}");
    assert_eq!(main_at(&store), before);
}

/// A fetch whose import committed but whose tracking ref could not move (the mirror's
/// `refs/remotes/origin` made read-only at the closure check) fails `E_GIT_WRITE`; the next
/// fetch imports nothing again and moves the tracking ref to the remote's head. Skipped where a
/// read-only directory takes writes (root).
#[cfg(unix)]
#[test]
fn fetch_finishes_one_cut_before_promote() {
    // 1. Root writes into a read-only directory all the same: nothing here can fail the promote.
    let dir = tempfile::tempdir().expect("a temp dir");
    if !read_only_refuses(dir.path()) {
        eprintln!("skipped: a read-only directory takes writes (running as root?)");
        return;
    }

    let remote = Remote::new();
    let store = remote.cloned();
    let mirror = Path::new(store.path()).join("git").join("mirror.git");
    let tracking = format!("refs/remotes/{ORIGIN}/main");
    let old = git_out(&remote.server, &mirror, &["rev-parse", &tracking]);
    remote.commit("third", &[("c.txt", "c\n")]);
    let count = store.info()["changesets"].as_u64().expect("a count");

    // 2. A stand-in that makes the tracking refs read-only at the closure check; writable again
    //    when the test ends, failed or not.
    let refs = mirror.join("refs").join("remotes").join(ORIGIN);
    let writable = Writable(refs.clone());
    let script = format!(
        "{}  mkdir -p '{refs}' && chmod {READ_ONLY:o} '{refs}'\nfi",
        first("rev-list", &dir.path().join("cut")),
        refs = path_text(&refs)
    );
    let git = stand_in(&remote, dir.path(), &script);

    // 3. The import committed, the tracking ref where it was.
    let line = ["--repo", store.path(), "fetch", ORIGIN];
    let failed = run(&line, &remote.vars(&[("SWARMOPS_GIT", &git)]));
    failed.err("E_GIT_WRITE");
    let after = store.info()["changesets"].as_u64().expect("a count");
    assert_eq!(after, count + 1, "{failed}");
    let kept = git_out(&remote.server, &mirror, &["rev-parse", &tracking]);
    assert_eq!(kept, old);

    // 4. Writable again: the next fetch imports nothing and moves the tracking ref.
    drop(writable);
    let fetched = store.read(&["fetch", ORIGIN]).ok();
    assert_eq!(fetched["imported"], 0, "{fetched}");
    assert_eq!(fetched["head"]["sha"], remote.head().as_str(), "{fetched}");
    let moved = git_out(&remote.server, &mirror, &["rev-parse", &tracking]);
    assert_eq!(moved, remote.head());
    store.read(&["verify", "--deep"]).ok();
}

/// Whether a read-only directory under `dir` refuses a new file: no for root, whom no mode stops.
#[cfg(unix)]
fn read_only_refuses(dir: &Path) -> bool {
    let probe = dir.join("probe");
    fs::create_dir(&probe).expect("make the probe");
    let probed = Writable(probe.clone());
    set_mode(&probe, READ_ONLY);
    let refused = fs::write(probe.join("file"), "").is_err();
    drop(probed);
    refused
}

/// A directory made writable again (mode 755) when dropped, so that a failed test leaves no
/// read-only directory behind; one that does not exist is left as it is. A failure to set the
/// mode is ignored: a drop during a panic must not panic again.
#[cfg(unix)]
struct Writable(PathBuf);

#[cfg(unix)]
impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        let writable = fs::Permissions::from_mode(WRITABLE);
        let _ = fs::set_permissions(&self.0, writable);
    }
}

/// The mode the stand-in gives the tracking refs' directory, and the probe.
#[cfg(unix)]
const READ_ONLY: u32 = 0o555;

/// The mode [`Writable`] gives back.
#[cfg(unix)]
const WRITABLE: u32 = 0o755;

/// Sets the permission bits of `path` to `mode`.
#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set the mode");
}

/// The sync takes the mirror's lock once, at its start, and runs its fetch and push under it:
/// while a stand-in holds the sync in its fetch, a second handle on `git/lock` would block, and
/// the sync then completes without `E_BUSY`.
#[cfg(unix)]
#[test]
fn sync_holds_one_mirror_lock() {
    use std::fs::{File, TryLockError};
    use std::time::{Duration, Instant};
    use swarmops_process::Stdio;

    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    let dir = tempfile::tempdir().expect("a temp dir");
    let started = dir.path().join("started");
    let release = dir.path().join("release");
    let script = format!(
        "{}  while [ ! -e '{}' ]; do sleep 0.05; done\nfi",
        first("fetch", &started),
        path_text(&release)
    );
    let git = stand_in(&remote, dir.path(), &script);

    // 1. The sync, held in its fetch.
    let line = ["--repo", store.path(), "--as", AGENT, "sync", ORIGIN];
    let vars = remote.vars(&[("SWARMOPS_GIT", &git)]);
    let child = crate::support::swarmops(&line, &vars)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the sync");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !started.exists() {
        assert!(Instant::now() < deadline, "the sync never fetched");
        std::thread::sleep(Duration::from_millis(20));
    }

    // 2. The mirror's lock is the sync's.
    let lock = File::open(Path::new(store.path()).join("git").join("lock")).expect("git/lock");
    let second = lock.try_lock();
    assert!(
        matches!(second, Err(TryLockError::WouldBlock)),
        "{second:?}"
    );
    drop(lock);

    // 3. Released, it completes, its push under the same lock.
    fs::write(&release, "").expect("release the fetch");
    let output = child.wait_with_output().expect("the sync ends");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let envelope: Value = serde_json::from_str(stdout.trim()).expect("one envelope");
    assert_eq!(envelope["ok"], true, "{envelope}");
    assert_eq!(envelope["result"]["status"], "pushed", "{envelope}");
}

/// `sync status` counts what is ahead and behind from what the last fetch saw, offline: the
/// server stopped, it still answers.
#[test]
fn sync_status_offline_counts_ahead_and_behind() {
    let mut remote = Remote::new();
    let store = remote.cloned();
    let base = main_at(&store).expect("main");
    let one = land(&store, "one.txt", "1\n");
    let two = land(&store, "two.txt", "2\n");
    for n in 0..3 {
        remote.commit(&format!("theirs {n}"), &[(&format!("t{n}.txt"), "t\n")]);
    }
    let head = remote.head();
    store.read(&["fetch", ORIGIN]).ok();
    remote.http.stop();

    let status = store.read(&["sync", "status", ORIGIN]).ok();
    assert_eq!(status["fetched"], true, "{status}");
    assert_eq!(status["branch"], "main");
    assert_eq!(status["remote_head"]["sha"], head.as_str());
    assert_eq!(status["base"], base.as_str());
    assert_eq!(status["ahead"], 2);
    assert_eq!(status["behind"], 3);
    assert_eq!(status["truncated"], false);
    let unpublished: Vec<&str> = (status["unpublished"]
        .as_array()
        .expect("unpublished")
        .iter())
    .map(|entry| entry["id"].as_str().expect("an id"))
    .collect();
    assert_eq!(unpublished, [two.as_str(), one.as_str()], "{status}");

    // A limit lists fewer, and says so.
    let short = store.read(&["sync", "status", ORIGIN, "-n", "1"]).ok();
    assert_eq!(
        short["unpublished"].as_array().expect("unpublished").len(),
        1
    );
    assert_eq!(short["truncated"], true, "{short}");
}

/// Before any fetch, `sync status` says so, and counts all of `main` as ahead.
#[test]
fn sync_status_before_any_fetch() {
    let remote = Remote::new();
    let store = remote.added();
    land(&store, "one.txt", "1\n");
    land(&store, "two.txt", "2\n");
    land(&store, "three.txt", "3\n");

    let status = store.read(&["sync", "status", ORIGIN]).ok();
    assert_eq!(status["fetched"], false, "{status}");
    assert!(status.get("remote_head").is_none(), "{status}");
    assert!(status.get("base").is_none(), "{status}");
    assert_eq!(status["ahead"], 3);
    assert_eq!(status["behind"], 0);
    assert_eq!(
        status["unpublished"].as_array().expect("unpublished").len(),
        3
    );
}

/// `sync` and `sync_status` as MCP tools, by the remote's name.
#[test]
fn mcp_sync_and_sync_status() {
    let remote = Remote::new();
    let store = remote.cloned();
    land(&store, "mine.txt", "mine\n");
    remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "swarmops-tests", "version": "0"},
    });

    // 1. Two calls, then stdin closes.
    let call = |id: u32, name: &str| {
        let params = json!({"name": name, "arguments": {"remote": ORIGIN}, "_meta": meta});
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params})
    };
    let input = format!("{}\n{}\n", call(0, "sync"), call(1, "sync_status"));
    let served = run_bin(
        BIN,
        &["mcp", "--repo", store.path(), "--as", AGENT],
        &remote.vars(&[]),
        &input,
    );

    // 2. Their envelopes, in order.
    let replies: Vec<Value> = served
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON-RPC reply"))
        .collect();
    assert_eq!(replies.len(), 2, "{served}");
    let synced = &replies[0]["result"]["structuredContent"];
    assert_eq!(synced["ok"], true, "{served}");
    assert_eq!(synced["result"]["status"], "pushed", "{served}");
    let status = &replies[1]["result"]["structuredContent"];
    assert_eq!(status["ok"], true, "{served}");
    assert_eq!(status["result"]["ahead"], 0, "{served}");
    assert_eq!(status["result"]["behind"], 0, "{served}");
    assert_eq!(
        status["result"]["remote_head"]["sha"],
        remote.head().as_str()
    );
}

/// The test hook that names the phase log (`SWARMOPS_TEST_PHASE_LOG`).
#[cfg(feature = "test-hooks")]
const PHASE_LOG_ENV: &str = "SWARMOPS_TEST_PHASE_LOG";

/// Every phase the phase log names, in the M18 design §2.2's order.
#[cfg(feature = "test-hooks")]
const PHASES: [&str; 11] = [
    "sync.fetch",
    "sync.plan",
    "sync.recognise",
    "sync.relocate",
    "sync.move",
    "sync.publish",
    "push.export",
    "push.git",
    "export.derive",
    "export.memo",
    "import.convert",
];

/// The commits the remote's history holds for the phase log's sync.
#[cfg(feature = "test-hooks")]
const PHASE_LOG_COMMITS: usize = 20;

/// The phase log's self-check (the M18 design §2.2): one sync of a land onto a remote that moved,
/// on 20 commits, writes one `<phase> <microseconds> <count>` line for each phase, a sync
/// without the variable writes nothing, and a push alone writes the push's phases.
#[cfg(feature = "test-hooks")]
#[test]
fn a_phase_log_names_every_phase() {
    let remote = Remote::new();
    for n in 2..PHASE_LOG_COMMITS {
        let path = format!("c{n}.txt");
        remote.commit(&format!("c{n}"), &[(path.as_str(), "c\n")]);
    }
    let store = remote.cloned();

    // 1. Both sides move, and the sync runs with the log.
    land(&store, "mine.txt", "mine\n");
    remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let log = store.tmp().join("phases.log");
    let log_text = path_text(&log);
    let hook = [(PHASE_LOG_ENV, log_text.as_str())];
    let synced = sync_with(&remote, &store, &[], &hook).ok();
    assert_eq!(synced["status"], "pushed", "{synced}");

    // 2. One line a phase, each `<phase> <microseconds> <count>`.
    let written = fs::read_to_string(&log).expect("the phase log is written");
    let mut named: Vec<&str> = Vec::new();
    for line in written.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        assert_eq!(fields.len(), 3, "{line:?} in {written}");
        assert!(fields[1].parse::<u64>().is_ok(), "{line:?}: microseconds");
        assert!(fields[2].parse::<u64>().is_ok(), "{line:?}: a count");
        named.push(fields[0]);
    }
    for phase in PHASES {
        let lines = named.iter().filter(|&&name| name == phase).count();
        assert_eq!(lines, 1, "{phase} once in {written}");
    }
    assert_eq!(named.len(), PHASES.len(), "no other line: {written}");

    // 3. Both sides move again; a sync without the variable appends nothing.
    land(&store, "mine2.txt", "mine 2\n");
    remote.commit("theirs 2", &[("theirs2.txt", "theirs 2\n")]);
    let again = sync(&store, &[]).ok();
    assert_eq!(again["status"], "pushed", "{again}");
    let after = fs::read_to_string(&log).expect("the phase log");
    assert_eq!(after, written, "no line without the variable");

    // 4. A push alone: its two phases and the export's, once each.
    land(&store, "mine3.txt", "mine 3\n");
    let pushed_log = store.tmp().join("push-phases.log");
    let pushed_text = path_text(&pushed_log);
    let line = ["--repo", store.path(), "--as", AGENT, "push", ORIGIN];
    let hook = [(PHASE_LOG_ENV, pushed_text.as_str())];
    run(&line, &remote.vars(&hook)).ok();
    let pushed = fs::read_to_string(&pushed_log).expect("the push's phase log");
    let named: Vec<&str> = pushed.lines().filter_map(|l| l.split(' ').next()).collect();
    let expected = ["push.export", "push.git", "export.derive", "export.memo"];
    assert_eq!(named, expected, "{pushed}");
}

/// The phase log of `log`: each line's phase and count, in the log's order.
#[cfg(feature = "test-hooks")]
fn phase_counts(log: &Path) -> Vec<(String, u64)> {
    let written = fs::read_to_string(log).expect("the phase log is written");
    written
        .lines()
        .map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            assert_eq!(fields.len(), 3, "{line:?} in {written}");
            (fields[0].to_owned(), fields[2].parse().expect("a count"))
        })
        .collect()
}

/// The phase log's counts (the M18 design §2.2), which the perf ledger's figures rest on: a sync
/// of one land onto a remote that gained one commit counts one of each step, and the git crate's
/// inner marks count each object derived and each memo read or written (a mark dropped from a
/// blob's or a tree's derive, or from a memo read, changes them); a sync that ends before its
/// published changes writes no `sync.publish` line.
#[cfg(feature = "test-hooks")]
#[test]
fn a_phase_log_counts_what_each_phase_did() {
    let remote = Remote::new();
    let store = remote.cloned();
    let synced_with = |name: &str, args: &[&str]| {
        let log = store.tmp().join(name);
        let log_text = path_text(&log);
        let hook = [(PHASE_LOG_ENV, log_text.as_str())];
        let synced = sync_with(&remote, &store, args, &hook).ok();
        (synced, phase_counts(&log))
    };

    // 1. Both sides move by one change: each of the sync's steps once.
    land(&store, "mine.txt", "mine\n");
    remote.commit("theirs", &[("theirs.txt", "theirs\n")]);
    let (synced, first) = synced_with("first.log", &[]);
    assert_eq!(synced["status"], "pushed", "{synced}");
    let expected = [
        ("sync.fetch", 1),
        ("sync.plan", 1),
        ("sync.recognise", 0),
        ("sync.relocate", 1),
        ("sync.move", 1),
        ("sync.publish", 1),
        ("push.export", 1),
        ("push.git", 1),
        ("export.derive", FIRST_DERIVED),
        ("export.memo", FIRST_MEMOS),
        ("import.convert", 1),
    ];
    let expected: Vec<(String, u64)> = expected
        .iter()
        .map(|&(phase, count)| (phase.to_owned(), count))
        .collect();
    assert_eq!(first, expected);

    // 2. Nothing to do: the fetch and the plan alone, and no published step.
    let (synced, idle) = synced_with("idle.log", &[]);
    assert_eq!(synced["status"], "up_to_date", "{synced}");
    let named: Vec<&str> = idle.iter().map(|(phase, _)| phase.as_str()).collect();
    assert!(!named.contains(&"sync.publish"), "{idle:?}");
    let opening = [("sync.fetch".to_owned(), 0), ("sync.plan".to_owned(), 0)];
    assert_eq!(&idle[..2], opening);
}

/// The objects the first sync of [`a_phase_log_counts_what_each_phase_did`] derives, the fetch's
/// import, the published change and the push's export added up: 5 changesets, 2 trees and 5
/// blobs (measured with each mark removed in turn).
#[cfg(feature = "test-hooks")]
const FIRST_DERIVED: u64 = 12;

/// The memos that sync reads and writes, 5 of them the memo key's reads (measured the same way).
#[cfg(feature = "test-hooks")]
const FIRST_MEMOS: u64 = 29;
