//! Intake by signature (M42-6): a ref move that is no land (`ref set`, `ref txn`, a push through
//! `serve`, the native wire's move, either sync's move of `main`) onto a target `signing.toml`
//! marks is refused unless every new first-parent commit it brings is `good`; a fetch moves only
//! a tracking ref and is not judged.
//!
//! Each test runs the binary with testkit's stand-in for `ssh-keygen` (`FakeSigner`), whose
//! verdict is a function of the bytes it is sent: a test that expects `good` fails when the
//! payload is not the signed commit, and each one that admits a commit also asserts that the
//! verify run's stdin is `git cat-file commit <oid>` without its `gpgsig` header. Signed commits
//! are written into a git repository (`git hash-object`), signed by the stand-in over the commit
//! without its header, and imported or pushed.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use camino::Utf8Path;
use serde_json::{Value, json};
use swarmops_core::{ChangesetId, ObjectId};
use swarmops_repo::LocalRepo;
use swarmops_testkit::git::{EmptyRepository, empty_repository};
use swarmops_testkit::remote::{GitServer, HttpAuth, HttpServer};
use swarmops_testkit::serve::ServeSite;
use swarmops_testkit::signer::{FakeSigner, SignerCall, public_key};
use tempfile::TempDir;

use crate::support::{Run, Store, Swarmops, agent, run, swarmops};

/// The variable that names the `ssh-keygen` the binary runs.
const SSH_KEYGEN_ENV: &str = "SWARMOPS_SSH_KEYGEN";

/// The variable that names the key the binary signs with.
const SIGNING_KEY_ENV: &str = "SWARMOPS_SIGNING_KEY";

/// The time of every commit the tests write.
const WHEN: &str = "1700000000 +0000";

/// Who writes every commit the tests write.
const WHO: &str = "Tester <tester@example.test>";

/// `path` as UTF-8.
fn path_text(path: &Path) -> String {
    path.to_str().expect("a UTF-8 path").to_owned()
}

/// The changeset id `hex` writes.
fn changeset_id(hex: &str) -> ChangesetId {
    ChangesetId::new(ObjectId::from_hex(hex).expect("a changeset id"))
}

/// `env` borrowed as a run takes it.
fn vars(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// The text of `signing.toml` that lists the key `key` for `who`, marks `refs` (a TOML array's
/// inside) and adds `extra` to the target's table.
fn marking(who: &str, key: &str, refs: &str, extra: &str) -> String {
    format!(
        "version = 1\n\n[[signer]]\nwho = \"{who}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
         [[target]]\nref = [{refs}]\nland = \"lander\"\n{extra}",
        public_key(key)
    )
}

/// The runs of the stand-in that checked a signature (`-Y verify`), in their order.
fn verifies(signer: &FakeSigner) -> Vec<SignerCall> {
    (signer.calls().into_iter())
        .filter(|call| call.args.get(1).is_some_and(|mode| mode == "verify"))
        .collect()
}

/// The runs of the stand-in that signed (`-Y sign`), in their order.
fn signs(signer: &FakeSigner) -> Vec<SignerCall> {
    (signer.calls().into_iter())
        .filter(|call| call.args.get(1).is_some_and(|mode| mode == "sign"))
        .collect()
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

/// `commit` with `armor` as its `gpgsig` header (or under the key `key`), after the committer:
/// the first line after `<key> `, each next line after a space.
fn with_header_as(commit: &str, key: &str, armor: &[u8]) -> String {
    let (head, message) = commit.split_once("\n\n").expect("a commit's headers");
    let armor = String::from_utf8(armor.to_vec()).expect("a UTF-8 armor");
    let lines: Vec<String> = (armor.trim_end_matches('\n').lines())
        .enumerate()
        .map(|(n, line)| match n {
            0 => format!("{key} {line}"),
            _ => format!(" {line}"),
        })
        .collect();
    format!("{head}\n{}\n\n{message}", lines.join("\n"))
}

/// `commit` without its `gpgsig` headers and the lines that continue them.
fn without_header(commit: &str) -> String {
    let (head, message) = commit.split_once("\n\n").expect("a commit's headers");
    let mut kept: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in head.lines() {
        if line.starts_with("gpgsig") {
            inside = true;
        } else if inside && line.starts_with(' ') {
        } else {
            inside = false;
            kept.push(line);
        }
    }
    format!("{}\n\n{message}", kept.join("\n"))
}

/// Runs git with `args` and `stdin`, which must succeed: what it prints, trimmed.
fn git_in(mut git: Command, args: &[&str], stdin: &[u8]) -> String {
    let mut child = git
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run git");
    (child.stdin.take().expect("a piped stdin"))
        .write_all(stdin)
        .expect("write git's stdin");
    let output = child.wait_with_output().expect("wait for git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8 output")
        .trim()
        .to_owned()
}

/// How a commit a test writes is signed.
#[derive(Clone, Copy)]
enum Sign<'a> {
    /// No header.
    Not,
    /// Signed by the stand-in's key of this name.
    By(&'a str),
    /// Signed by the key of this name, then its message changed: a real mismatch.
    Changed(&'a str),
    /// Two `gpgsig` headers, each a good signature by the key of this name.
    Twice(&'a str),
    /// A good `gpgsig` by the key of this name, and a `gpgsig-sha256` of no meaning beside it.
    WithSha256(&'a str),
}

/// The commit, with `parents`, its `message` and the tree `tree`, as `sign` says, written by
/// `write`: its id, and the bytes a check of it is sent (the commit without its headers).
fn signed_commit(
    signer: &FakeSigner,
    write: impl Fn(&[u8]) -> String,
    (tree, parents): (&str, &[&str]),
    message: &str,
    sign: Sign<'_>,
) -> (String, String) {
    let mut unsigned = format!("tree {tree}\n");
    for parent in parents {
        unsigned.push_str("parent ");
        unsigned.push_str(parent);
        unsigned.push('\n');
    }
    let rest = format!("author {WHO} {WHEN}\ncommitter {WHO} {WHEN}\n\n{message}\n");
    unsigned.push_str(&rest);
    let armor = |key: &str, bytes: &str| signer.sign(&signer.key(key), bytes.as_bytes());
    let bytes = match sign {
        Sign::Not => unsigned.clone(),
        Sign::By(key) => with_header_as(&unsigned, "gpgsig", &armor(key, &unsigned)),
        Sign::Changed(key) => {
            let whole = with_header_as(&unsigned, "gpgsig", &armor(key, &unsigned));
            whole.replace(&format!("\n\n{message}\n"), &format!("\n\n{message}!\n"))
        }
        Sign::Twice(key) => {
            let once = with_header_as(&unsigned, "gpgsig", &armor(key, &unsigned));
            let (head, rest) = once.split_once("\n\n").expect("headers");
            let again = with_header_as(&format!("{head}\n\n"), "gpgsig", &armor(key, &unsigned));
            let (head, _) = again.split_once("\n\n").expect("headers");
            format!("{head}\n\n{rest}")
        }
        Sign::WithSha256(key) => {
            let once = with_header_as(&unsigned, "gpgsig", &armor(key, &unsigned));
            let other = armor("someone-else", &unsigned);
            with_header_as(&once, "gpgsig-sha256", &other)
        }
    };
    let oid = write(bytes.as_bytes());
    (oid, without_header(&bytes))
}

/// A git repository the tests write commits into, with one tree.
struct Source {
    /// The repository.
    repo: EmptyRepository,
    /// A tree of one file.
    tree: String,
}

impl Source {
    fn new() -> Source {
        let repo = empty_repository();
        let source = Source {
            repo,
            tree: String::new(),
        };
        let blob = source.git(&["hash-object", "-w", "--stdin"], b"a\n");
        let entry = format!("100644 blob {blob}\ta.txt\n");
        let tree = source.git(&["mktree"], entry.as_bytes());
        Source { tree, ..source }
    }

    /// The repository's path.
    fn dir(&self) -> String {
        path_text(&self.repo.dir)
    }

    /// git on the repository with `stdin`: what it prints, trimmed.
    fn git(&self, args: &[&str], stdin: &[u8]) -> String {
        let mut git = Command::new("git");
        git.args(["--git-dir", &self.dir()]);
        git_in(git, args, stdin)
    }

    /// A commit on `parents` as `sign` says: its id, and the bytes a check of it is sent.
    fn commit(
        &self,
        signer: &FakeSigner,
        parents: &[&str],
        message: &str,
        sign: Sign<'_>,
    ) -> (String, String) {
        let write = |bytes: &[u8]| {
            let line = [
                "hash-object",
                "-t",
                "commit",
                "--literally",
                "-w",
                "--stdin",
            ];
            self.git(&line, bytes)
        };
        signed_commit(signer, write, (&self.tree, parents), message, sign)
    }
}

/// A store whose commands run with the stand-in, the key `lander` and a git repository to import
/// commits from; `main` made of an unsigned root commit, no signing file.
struct Intake {
    /// The store.
    store: Store,
    /// The stand-in.
    signer: FakeSigner,
    /// The repository commits come from.
    source: Source,
    /// Who moves refs.
    who: String,
    /// The root commit and its changeset.
    root: (String, String),
    /// The imports so far, each into a ref of its own.
    imports: std::cell::Cell<usize>,
}

impl Intake {
    /// The store, with `main` at the root commit's changeset when `with_main`.
    fn new(with_main: bool) -> Intake {
        let signer = FakeSigner::new();
        let file = signer.key("lander");
        let tool = signer.path();
        let env = [
            (SSH_KEYGEN_ENV, tool.to_str().expect("a UTF-8 path")),
            (SIGNING_KEY_ENV, file.to_str().expect("a UTF-8 path")),
        ];
        let store = Store::init().with_env(&env);
        let source = Source::new();
        let mut made = Intake {
            store,
            signer,
            source,
            who: agent(1),
            root: (String::new(), String::new()),
            imports: std::cell::Cell::new(0),
        };
        let (oid, _) = made.commit(None, "root", Sign::Not);
        let id = made.import(&oid);
        if with_main {
            made.run(&["ref", "set", "main", &id, "--create"]).ok();
        }
        made.root = (oid, id);
        made
    }

    /// A commit on `parent` as `sign` says, in the source: its id and what a check is sent.
    fn commit(&self, parent: Option<&str>, message: &str, sign: Sign<'_>) -> (String, String) {
        self.source
            .commit(&self.signer, parent.as_slice(), message, sign)
    }

    /// A commit on `parents` as `sign` says, imported: its oid, its changeset and the bytes a
    /// check of it is sent.
    fn merged(&self, parents: &[&str], message: &str, sign: Sign<'_>) -> (String, String, String) {
        let (oid, payload) = self.source.commit(&self.signer, parents, message, sign);
        let id = self.import(&oid);
        (oid, id, payload)
    }

    /// The commit `oid` of the source imported into a ref no signing file marks: its changeset.
    fn import(&self, oid: &str) -> String {
        let n = self.imports.get();
        self.imports.set(n + 1);
        let into = format!("work/in-{n}");
        let branch = format!("refs/heads/in-{n}");
        self.source.git(&["update-ref", &branch, oid], b"");
        let dir = self.source.dir();
        let line = [
            "git",
            "import",
            dir.as_str(),
            "--ref",
            &format!("in-{n}"),
            "--into",
            &into,
        ];
        self.run(&line).ok();
        self.store.show(&into)["id"]
            .as_str()
            .expect("the imported head")
            .to_owned()
    }

    /// A commit on `parent` as `sign` says, imported: its oid, its changeset and the bytes a check
    /// of it is sent.
    fn made(&self, parent: &str, message: &str, sign: Sign<'_>) -> (String, String, String) {
        let (oid, payload) = self.commit(Some(parent), message, sign);
        let id = self.import(&oid);
        (oid, id, payload)
    }

    /// Writes `text` as `signing.toml`.
    fn write_file(&self, text: &str) {
        fs::write(Path::new(self.store.path()).join("signing.toml"), text)
            .expect("write signing.toml");
    }

    /// Marks `refs` (a TOML array's inside), the key `lander` listed, `extra` in the table.
    fn mark(&self, refs: &str, extra: &str) {
        self.write_file(&marking(&self.who, "lander", refs, extra));
    }

    /// Runs `args` as the one who moves refs.
    fn run(&self, args: &[&str]) -> Run {
        self.store.run_as(&self.who, args, &[])
    }

    /// What ref `name` names, if anything.
    fn target(&self, name: &str) -> Option<String> {
        let refs = self.store.read(&["ref", "list"]).ok();
        let listed = refs["refs"].as_array().expect("refs");
        let found = listed.iter().find(|entry| entry["name"] == name)?;
        Some(found["target"].as_str().expect("a target").to_owned())
    }
}

/// Asserts that `refused` is `E_POLICY_DENIED` `unsigned_commit` on the ref `name`, naming the
/// changeset `id`, the commit `oid` and the status `status`, with the spec's hint.
fn assert_unsigned(refused: &Run, name: &str, (id, oid): (&str, &str), status: &str) {
    let envelope = refused.err("E_POLICY_DENIED");
    let details = &envelope["details"];
    assert_eq!(details["reason"], "unsigned_commit", "{refused}");
    assert_eq!(details["ref"], name, "{refused}");
    assert_eq!(details["changeset"], id, "{refused}");
    assert_eq!(details["commit"], oid, "{refused}");
    assert_eq!(details["status"], status, "{refused}");
    let hint = envelope["hint"].as_str().expect("a hint");
    assert_eq!(
        hint,
        format!(
            "swarmops show --signed {id}; sign it where it is made, or set since in signing.toml"
        )
    );
}

/// `ref set` onto a marked `main` moves it only to commits that are `good` for a listed key:
/// one with no header is `none` and runs no tool, one by a key no table lists is `unknown_key`
/// and runs no tool, one whose message changed after it was signed is `bad`; each refused with
/// no frame. A good one moves `main`, its one verify run sent the commit without its header.
#[test]
fn ref_set_onto_a_marked_target_needs_good_commits() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    s.mark("\"main\"", "");
    let cases = [
        ("unsigned", Sign::Not, "none", 0),
        ("stranger", Sign::By("stranger"), "unknown_key", 0),
        ("changed", Sign::Changed("lander"), "bad", 1),
    ];
    let mut runs = 0;
    for (message, sign, status, verified) in cases {
        let (oid, id, _) = s.made(&root_oid, message, sign);
        let journal = s.store.journal_len();
        let refused = s.run(&["ref", "set", "main", &id, "--expect", &root]);
        assert_unsigned(&refused, "main", (&id, &oid), status);
        assert_eq!(s.store.journal_len(), journal, "{message}: no frame");
        runs += verified;
        assert_eq!(verifies(&s.signer).len(), runs, "{message}");
        assert_eq!(s.target("main").as_deref(), Some(root.as_str()));
    }

    let (_, good, payload) = s.made(&root_oid, "good", Sign::By("lander"));
    let moved = s
        .run(&["ref", "set", "main", &good, "--expect", &root])
        .ok();
    assert_eq!(moved["new"], good.as_str(), "{moved}");
    let checks = verifies(&s.signer);
    assert_eq!(checks.len(), runs + 1);
    assert_eq!(
        checks[runs].stdin,
        payload.as_bytes(),
        "the commit without its header"
    );
    s.store.assert_clean("after the judged moves");
}

/// `ref txn` judges each of its moves: one bad move refuses the whole transaction, nothing
/// moves; a creation of a marked release at a changeset `main` reaches brings nothing new.
#[test]
fn ref_txn_judges_each_move() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    s.mark("\"main\", \"release/*\"", "");
    let (_, good, payload) = s.made(&root_oid, "good", Sign::By("lander"));
    let (oid, unsigned, _) = s.made(&root_oid, "unsigned", Sign::Not);

    // 1. main to a good commit, and a release made at an unsigned one: refused whole.
    let main = format!("main={root}:{good}");
    let release = format!("release/1=new:{unsigned}");
    let journal = s.store.journal_len();
    let refused = s.run(&["ref", "txn", "--move", &main, "--move", &release]);
    assert_unsigned(&refused, "release/1", (&unsigned, &oid), "none");
    assert_eq!(s.store.journal_len(), journal, "no frame");
    assert_eq!(s.target("main").as_deref(), Some(root.as_str()));
    assert_eq!(s.target("release/1"), None);

    // 2. main to the good commit, a release made at main's head: both move.
    let release = format!("release/1=new:{root}");
    s.run(&["ref", "txn", "--move", &main, "--move", &release])
        .ok();
    assert_eq!(s.target("main").as_deref(), Some(good.as_str()));
    assert_eq!(s.target("release/1").as_deref(), Some(root.as_str()));
    let checks = verifies(&s.signer);
    assert_eq!(checks.len(), 2, "the good commit, once per transaction");
    assert!(checks.iter().all(|run| run.stdin == payload.as_bytes()));
}

/// A move is judged down to the ref's old head only: unsigned commits below it, which `main`
/// held before the file was written, run no tool; the two new ones run one each, newest first.
#[test]
fn a_chain_is_judged_down_to_the_old_head_only() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    let (old_oid, old, _) = s.made(&root_oid, "old", Sign::Not);
    s.run(&["ref", "set", "main", &old, "--expect", &root]).ok();
    s.mark("\"main\"", "");

    let (one_oid, _, one) = s.made(&old_oid, "one", Sign::By("lander"));
    let (_, two, two_payload) = s.made(&one_oid, "two", Sign::By("lander"));
    s.run(&["ref", "set", "main", &two, "--expect", &old]).ok();
    let stdins: Vec<Vec<u8>> = verifies(&s.signer)
        .into_iter()
        .map(|run| run.stdin)
        .collect();
    assert_eq!(stdins, [two_payload.into_bytes(), one.into_bytes()]);
}

/// A creation of `main` in a store with a file is judged down to the root: over a history that
/// predates signing it is `unsigned_commit`; with `since` naming the newest unsigned commit,
/// the walk ends there and the creation passes.
#[test]
fn since_ends_the_walk() {
    let s = Intake::new(false);
    let (root_oid, _) = s.root.clone();
    let (old_oid, old, _) = s.made(&root_oid, "old", Sign::Not);
    let (_, good, payload) = s.made(&old_oid, "good", Sign::By("lander"));

    // 1. No since: the unsigned commit below the good one is refused.
    s.mark("\"main\"", "");
    let refused = s.run(&["ref", "set", "main", &good, "--create"]);
    assert_unsigned(&refused, "main", (&old, &old_oid), "none");
    assert_eq!(s.target("main"), None);

    // 2. since at it: the walk ends there.
    s.mark("\"main\"", &format!("since = \"{old_oid}\"\n"));
    s.run(&["ref", "set", "main", &good, "--create"]).ok();
    assert_eq!(s.target("main").as_deref(), Some(good.as_str()));
    let checks = verifies(&s.signer);
    assert_eq!(checks.len(), 2, "the good commit, once per move");
    assert_eq!(checks[1].stdin, payload.as_bytes());
}

/// A marked release cut from `main`, at its head or below it, brings no new commit: no tool
/// runs. One cut at an unsigned commit `main` does not reach is judged and refused.
#[test]
fn a_release_cut_from_main_brings_nothing_new() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    let (_, head, _) = s.made(&root_oid, "head", Sign::Not);
    s.run(&["ref", "set", "main", &head, "--expect", &root])
        .ok();
    s.mark("\"main\", \"release/*\"", "");

    s.run(&["ref", "set", "release/1", &head, "--create"]).ok();
    s.run(&["ref", "set", "release/2", &root, "--create"]).ok();
    let (side_oid, side, _) = s.made(&root_oid, "side", Sign::Not);
    let refused = s.run(&["ref", "set", "release/3", &side, "--create"]);
    assert_unsigned(&refused, "release/3", (&side, &side_oid), "none");
    assert!(
        s.signer.calls().iter().all(|run| run.args[1] == "sign"),
        "no verify ran"
    );
}

/// A forced move of a marked branch from a merge to a chain above the merge's other parent
/// judges only what is above that parent: the old head reaches it over its second parent, so
/// the unsigned commit there, and the root below it, are not new and run no tool.
#[test]
fn a_forced_move_is_judged_down_to_what_the_old_head_reaches_over_any_parent() {
    let s = Intake::new(true);
    let (root_oid, _) = s.root.clone();
    let (first_oid, _, _) = s.made(&root_oid, "first", Sign::Not);
    let (side_oid, _, _) = s.made(&root_oid, "side", Sign::Not);
    let (_, merge, _) = s.merged(&[&first_oid, &side_oid], "merge", Sign::Not);
    s.run(&["ref", "set", "feature/x", &merge, "--create"]).ok();
    s.mark("\"feature/*\"", "");

    let (one_oid, _, one) = s.made(&side_oid, "one", Sign::By("lander"));
    let (_, two, two_payload) = s.made(&one_oid, "two", Sign::By("lander"));
    s.run(&["ref", "set", "feature/x", &two, "--expect", &merge])
        .ok();
    let stdins: Vec<Vec<u8>> = verifies(&s.signer)
        .into_iter()
        .map(|run| run.stdin)
        .collect();
    assert_eq!(stdins, [two_payload.into_bytes(), one.into_bytes()]);
}

/// Only first parents are judged: an unsigned commit that a signed merge brings by its second
/// parent is not checked, and the move passes, as the rule of first parents says.
#[test]
fn a_merge_s_other_parent_is_not_judged() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    s.mark("\"main\"", "");
    let (good_oid, _, good) = s.made(&root_oid, "good", Sign::By("lander"));
    let (side_oid, _, side) = s.made(&root_oid, "side", Sign::Not);
    let (_, merge, merge_payload) = s.merged(&[&good_oid, &side_oid], "merge", Sign::By("lander"));
    s.run(&["ref", "set", "main", &merge, "--expect", &root])
        .ok();
    let stdins: Vec<Vec<u8>> = verifies(&s.signer)
        .into_iter()
        .map(|run| run.stdin)
        .collect();
    assert_eq!(stdins, [merge_payload.into_bytes(), good.into_bytes()]);
    assert!(
        !stdins.iter().any(|stdin| *stdin == side.as_bytes()),
        "the side commit is never sent"
    );
}

/// With `intake = false` a marked ref takes any commit by a move that is no land, and no tool
/// runs.
#[test]
fn intake_false_judges_nothing() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    s.mark("\"main\"", "intake = false\n");
    let (_, unsigned, _) = s.made(&root_oid, "unsigned", Sign::Not);
    s.run(&["ref", "set", "main", &unsigned, "--expect", &root])
        .ok();
    assert!(verifies(&s.signer).is_empty(), "no verify ran");
}

/// The changesets `n` changesets above `base` in the store at `store`, each changing nothing:
/// their ids, oldest first.
fn chain_above(store: &str, base: &str, n: usize) -> Vec<String> {
    let repo = LocalRepo::open(Utf8Path::new(store)).expect("open the store");
    let who = swarmops_core::Signature::new(
        b"Tester".to_vec(),
        b"tester@example.test".to_vec(),
        1_700_000_000,
        0,
        false,
    )
    .expect("a signature");
    let mut parent = changeset_id(base);
    let mut made = Vec::with_capacity(n);
    for k in 0..n {
        let req = swarmops_repo::CommitRequest::new(
            vec![parent],
            Vec::new(),
            who.clone(),
            who.clone(),
            format!("link {k}\n").into_bytes(),
            Vec::new(),
            true,
            None,
        );
        parent = repo.commit(req).expect("a link").id;
        made.push(parent.to_string());
    }
    made
}

/// A move of 1,001 new first-parent commits is `signature_chain_too_long`, with the bound, and
/// runs no tool; one of 1,000 is judged (its newest is not signed).
#[test]
fn a_chain_over_the_bound_is_refused() {
    let s = Intake::new(true);
    let (_, root) = s.root.clone();
    let chain = chain_above(s.store.path(), &root, 1_001);
    s.mark("\"main\"", "");

    let refused = s.run(&["ref", "set", "main", &chain[1_000], "--expect", &root]);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "signature_chain_too_long",
        "{refused}"
    );
    assert_eq!(envelope["details"]["ref"], "main");
    assert_eq!(envelope["details"]["limit"], 1_000);
    assert_eq!(
        envelope["hint"],
        "move the ref in steps of at most 1000 commits, or set since in signing.toml"
    );

    let judged = s.run(&["ref", "set", "main", &chain[999], "--expect", &root]);
    let envelope = judged.err("E_POLICY_DENIED");
    assert_eq!(envelope["details"]["reason"], "unsigned_commit", "{judged}");
    assert_eq!(envelope["details"]["changeset"], chain[999].as_str());
    assert!(verifies(&s.signer).is_empty(), "no verify ran");
    assert_eq!(s.target("main").as_deref(), Some(root.as_str()));
}

/// An invalid signing file refuses every judged move, whatever it brings and whichever ref:
/// `signing_file_invalid`, no frame, no tool run.
#[test]
fn an_invalid_file_refuses_ref_set() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    let (_, unsigned, _) = s.made(&root_oid, "unsigned", Sign::Not);
    let (_, good, _) = s.made(&root_oid, "good", Sign::By("lander"));
    s.write_file("version = 2\n");

    let moves: [&[&str]; 3] = [
        &["ref", "set", "main", &unsigned, "--expect", &root],
        &["ref", "set", "main", &good, "--expect", &root],
        &["ref", "set", "work/x", &root, "--create"],
    ];
    for args in moves {
        let journal = s.store.journal_len();
        let refused = s.run(args);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(
            envelope["details"]["reason"], "signing_file_invalid",
            "{args:?}: {refused}"
        );
        assert_eq!(s.store.journal_len(), journal, "{args:?}: no frame");
    }
    assert!(verifies(&s.signer).is_empty(), "no verify ran");
}

/// A commit with two `gpgsig` headers, each a good signature, is `bad`: its signature is no one
/// armor, and no tool runs. A good `gpgsig` beside a `gpgsig-sha256` is `good`: the other header
/// is no part of the signature or of the bytes checked, as git checks `gpgsig` alone.
#[test]
fn two_signatures_are_bad_and_a_sha256_one_is_passed_over() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    s.mark("\"main\"", "");

    let (oid, twice, _) = s.made(&root_oid, "twice", Sign::Twice("lander"));
    let refused = s.run(&["ref", "set", "main", &twice, "--expect", &root]);
    assert_unsigned(&refused, "main", (&twice, &oid), "bad");
    assert!(verifies(&s.signer).is_empty(), "no verify ran");

    let (_, beside, payload) = s.made(&root_oid, "beside", Sign::WithSha256("lander"));
    s.run(&["ref", "set", "main", &beside, "--expect", &root])
        .ok();
    let checks = verifies(&s.signer);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].stdin, payload.as_bytes());
}

/// A verify that does not end is killed at its bound and refuses the move: never an admission.
#[test]
fn a_verify_that_does_not_end_refuses_the_move() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    s.mark("\"main\"", "");
    let (_, good, _) = s.made(&root_oid, "good", Sign::By("lander"));
    s.signer.hang();
    let refused = s.run(&["ref", "set", "main", &good, "--expect", &root]);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(envelope["details"]["reason"], "signing_failed", "{refused}");
    assert_eq!(envelope["details"]["timed_out"], true, "{refused}");
    assert_eq!(s.target("main").as_deref(), Some(root.as_str()));
}

/// The identity that pushes to the served store.
const ADA: &str = "person/ada";

/// The served store.
const SERVED: &str = "acme";

/// The served store's grants: ada reads, pushes `main` and feature branches.
const PUSH_ACCESS: &str = r#"version = 1

[[grant]]
who = ["person/ada"]
read = true
push = ["main", "feature/**"]
"#;

/// A served store whose `main` is one unsigned commit, ada's grants, `main` marked with ada's
/// key listed; a clone of it; the serving side runs the stand-in.
struct Pushed {
    /// The serving side.
    served: ServeSite,
    /// The stand-in.
    signer: FakeSigner,
    /// The clients' working directories.
    work: TempDir,
}

impl Pushed {
    fn new() -> Pushed {
        let signer = FakeSigner::new();
        let tool = path_text(&signer.path());
        let served = ServeSite::new::<Swarmops>().with_env(&[(SSH_KEYGEN_ENV, &tool)]);
        served.init(SERVED);
        let store = path_text(&served.store(SERVED));
        let changes =
            serde_json::json!([{"path": "a.txt", "op": "put", "content": {"inline": "a\n"}}]);
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join("changes.json");
        fs::write(&file, changes.to_string()).expect("write the changes");
        let file = path_text(&file);
        let line = [
            "--repo",
            &store,
            "--as",
            "agent/worker-1",
            "commit",
            "-m",
            "a",
            "--changes",
            &file,
            "--advance",
            "main",
        ];
        run(&line, &[]).ok();
        fs::write(served.store(SERVED).join("access.toml"), PUSH_ACCESS).expect("access");
        let signing = marking(ADA, "ada", "\"main\"", "");
        fs::write(served.store(SERVED).join("signing.toml"), signing).expect("signing");
        Pushed {
            served,
            signer,
            work: TempDir::new().expect("a temp dir"),
        }
    }

    /// git with `args` in `dir` as `who`: what it did.
    fn git_as(&self, who: &str, dir: &Path, args: &[&str]) -> Output {
        (self.served.command())
            .env("GIT_SSH_COMMAND", self.served.ssh_command(who))
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git")
    }

    /// git with `args` in `dir` as ada, which must succeed: its stdout, trimmed.
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.git_as(ADA, dir, args);
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// The store cloned into `name`.
    fn clone(&self, name: &str) -> PathBuf {
        let url = self.served.ssh_url(SERVED);
        self.git(self.work.path(), &["clone", "--quiet", &url, name]);
        self.work.path().join(name)
    }

    /// A commit on `HEAD` of the clone `dir`, as `sign` says, `HEAD`'s branch moved to it: its
    /// id and what a check of it is sent.
    fn commit(&self, dir: &Path, message: &str, sign: Sign<'_>) -> (String, String) {
        let head = self.git(dir, &["rev-parse", "HEAD"]);
        let tree = self.git(dir, &["rev-parse", "HEAD^{tree}"]);
        let write = |bytes: &[u8]| {
            let mut git = self.served.command();
            git.current_dir(dir);
            git_in(
                git,
                &["hash-object", "-t", "commit", "-w", "--stdin"],
                bytes,
            )
        };
        let made = signed_commit(
            &self.signer,
            write,
            (&tree, &[head.as_str()]),
            message,
            sign,
        );
        self.git(dir, &["update-ref", "HEAD", &made.0]);
        made
    }

    /// Whether `serve.git` holds the object `oid`.
    fn serves_object(&self, oid: &str) -> bool {
        let git = self.served.store(SERVED).join("git/serve.git");
        (self.served.command())
            .arg("--git-dir")
            .arg(git)
            .args(["cat-file", "-e", oid])
            .status()
            .expect("run git")
            .success()
    }

    /// The served store's `main`: its changeset, and the commit it was imported from, if any.
    fn main_oid(&self) -> (Value, Value) {
        let store = path_text(&self.served.store(SERVED));
        let shown = run(&["--repo", &store, "show", "main"], &[]).ok();
        (shown["id"].clone(), shown["metadata"]["git.oid"].clone())
    }
}

/// A push of an unsigned commit onto a marked `main` is refused in `pre-receive`: the push is
/// rejected, `serve.git` holds none of its objects, the store's `main` stays, and no tool runs.
#[test]
fn a_push_of_an_unsigned_commit_is_refused_in_pre_receive() {
    let p = Pushed::new();
    let work = p.clone("work");
    let before = p.main_oid();
    let (oid, _) = p.commit(&work, "unsigned", Sign::Not);
    let pushed = p.git_as(ADA, &work, &["push", "origin", "main"]);
    let stderr = String::from_utf8_lossy(&pushed.stderr);
    assert!(!pushed.status.success(), "{stderr}");
    assert!(stderr.contains("pre-receive hook declined"), "{stderr}");
    assert!(
        !p.serves_object(&oid),
        "the commit never left the quarantine"
    );
    assert_eq!(p.main_oid(), before);
    assert!(verifies(&p.signer).is_empty(), "no verify ran");
}

/// A push of two signed commits onto a marked `main` moves it: each hook checks each new commit
/// once, over the commit without its header, and `serve.git`'s `main` is the pushed commit.
#[test]
fn a_push_of_signed_commits_moves_the_ref() {
    let p = Pushed::new();
    let work = p.clone("work");
    let (_, first) = p.commit(&work, "one", Sign::By("ada"));
    let (two_oid, two) = p.commit(&work, "two", Sign::By("ada"));
    p.git(&work, &["push", "--quiet", "origin", "main"]);
    assert_eq!(p.main_oid().1, two_oid.as_str());
    let stdins: Vec<Vec<u8>> = verifies(&p.signer)
        .into_iter()
        .map(|run| run.stdin)
        .collect();
    let once = [two.into_bytes(), first.into_bytes()];
    assert_eq!(
        stdins,
        [once.clone(), once].concat(),
        "pre-receive, then proc-receive"
    );
    assert!(p.serves_object(&two_oid));
}

/// The tool a push runs, runs under no `serve.lock`: while `pre-receive`'s check of a signed
/// commit is held, another push takes the lock and moves its branch; then the first lands.
#[test]
fn a_push_s_tool_never_runs_under_serve_lock() {
    let p = Pushed::new();
    let (work, other) = (p.clone("work"), p.clone("other"));
    let (oid, _) = p.commit(&work, "signed", Sign::By("ada"));
    let feature = p.commit(&other, "feature", Sign::Not).0;

    p.signer.hold();
    let first = thread::scope(|scope| {
        let first = scope.spawn(|| p.git_as(ADA, &work, &["push", "origin", "main"]));
        // The commit's own sign, then pre-receive's check of it, held.
        runs_reach(&p.signer, 2);
        let second = p.git_as(
            ADA,
            &other,
            &["push", "origin", "HEAD:refs/heads/feature/x"],
        );
        assert!(second.status.success(), "{second:?}");
        p.signer.release();
        first.join().unwrap()
    });
    assert!(first.status.success(), "{first:?}");
    assert_eq!(p.main_oid().1, oid.as_str());
    let store = path_text(&p.served.store(SERVED));
    let shown = run(&["--repo", &store, "show", "feature/x"], &[]).ok();
    assert_eq!(shown["metadata"]["git.oid"], feature.as_str());
}

/// One push of two marked refs to the same two new signed commits checks each commit once per
/// hook: the hook's gate keeps what it judged good across the push's commands.
#[test]
fn a_push_of_two_refs_checks_their_shared_commits_once_per_hook() {
    let p = Pushed::new();
    let signing = marking(ADA, "ada", "\"main\", \"feature/*\"", "");
    fs::write(p.served.store(SERVED).join("signing.toml"), signing).expect("signing");
    let work = p.clone("work");
    let (_, first) = p.commit(&work, "one", Sign::By("ada"));
    let (_, two) = p.commit(&work, "two", Sign::By("ada"));
    let line = [
        "push",
        "--quiet",
        "origin",
        "main",
        "HEAD:refs/heads/feature/x",
    ];
    p.git(&work, &line);
    let stdins: Vec<Vec<u8>> = verifies(&p.signer)
        .into_iter()
        .map(|run| run.stdin)
        .collect();
    let once = [two.into_bytes(), first.into_bytes()];
    assert_eq!(
        stdins,
        [once.clone(), once].concat(),
        "each commit once in pre-receive, once in proc-receive"
    );
}

/// An invalid signing file refuses a push too, whatever it brings: the push is declined in
/// `pre-receive`, and no tool runs.
#[test]
fn an_invalid_file_refuses_a_push() {
    let p = Pushed::new();
    fs::write(p.served.store(SERVED).join("signing.toml"), "version = 2\n").expect("signing");
    let work = p.clone("work");
    let before = p.main_oid();
    let (oid, _) = p.commit(&work, "signed", Sign::By("ada"));
    let pushed = p.git_as(ADA, &work, &["push", "origin", "main"]);
    let stderr = String::from_utf8_lossy(&pushed.stderr);
    assert!(!pushed.status.success(), "{stderr}");
    assert!(stderr.contains("pre-receive hook declined"), "{stderr}");
    assert!(
        stderr.contains("signing_file_invalid") || stderr.contains("signing.toml"),
        "{stderr}"
    );
    assert!(!p.serves_object(&oid));
    assert_eq!(p.main_oid(), before);
    assert_eq!(verifies(&p.signer).len(), 0, "no verify ran");
}

/// The native wire's move onto a marked `main` is `ref set`'s: refused for an unsigned commit,
/// made for a good one, whose one verify run is sent the commit without its header.
#[test]
fn wire_move_onto_a_marked_target_needs_good_commits() {
    let s = Intake::new(true);
    let (root_oid, root) = s.root.clone();
    let (oid, unsigned, _) = s.made(&root_oid, "unsigned", Sign::Not);
    let (_, good, payload) = s.made(&root_oid, "good", Sign::By("lander"));
    // The store is served from the directory it lives in, under its own name.
    let served = Path::new(s.store.path()).to_path_buf();
    let access = format!(
        "version = 1\n\n[[grant]]\nwho = [\"{}\"]\nread = true\npush = [\"**\"]\n",
        s.who
    );
    fs::write(served.join("access.toml"), access).expect("write access.toml");
    s.mark("\"main\"", "");

    let tool = path_text(&s.signer.path());
    let root_dir = path_text(s.store.tmp());
    let wire = |new: &str| {
        let request = json!({
            "op": "wire_move", "api": swarmops_api::API_VERSION,
            "protocol": swarmops_api::WIRE_PROTOCOL,
            "req": {"name": "main", "old": root, "new": new},
        });
        let env = [
            (SSH_KEYGEN_ENV, tool.as_str()),
            ("SSH_ORIGINAL_COMMAND", "swarmops serve --stdio 'store'"),
        ];
        let mut child = swarmops(
            &["serve", "--root", root_dir.as_str(), "--as", &s.who],
            &env,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run serve");
        let mut line = serde_json::to_vec(&request).unwrap();
        line.push(b'\n');
        (child.stdin.take().unwrap()).write_all(&line).unwrap();
        let output = child.wait_with_output().expect("serve ends");
        let text = String::from_utf8(output.stdout).expect("UTF-8");
        let answer = text.lines().last().expect("an answer").to_owned();
        serde_json::from_str::<Value>(&answer).expect("an envelope")
    };

    let refused = wire(&unsigned);
    assert_eq!(refused["error"]["code"], "E_POLICY_DENIED", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "unsigned_commit", "{refused}");
    assert_eq!(details["changeset"], unsigned.as_str());
    assert_eq!(details["commit"], oid.as_str());
    assert_eq!(verifies(&s.signer).len(), 0, "no verify ran");

    let moved = wire(&good);
    assert_eq!(moved["ok"], true, "{moved}");
    let checks = verifies(&s.signer);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].stdin, payload.as_bytes());
    assert_eq!(s.target("main").as_deref(), Some(good.as_str()));
}

/// The agent a syncing host's commands run as.
const AGENT: &str = "agent/worker-17";

/// The repository a git sync syncs with.
const REPO: &str = "repo";

/// A repository served over git's smart HTTP, and a store that fetched it with `main` at its
/// head (an unsigned commit), whose commands run with the git environment, the stand-in and
/// [`AGENT`]'s key; `main` marked, its intake on.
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
    fn new() -> GitSync {
        let server = GitServer::new();
        server.create(REPO);
        server.commit_on(REPO, "main", "first", &[("a.txt", "a\n")]);
        let http = server.http(HttpAuth::Anonymous);
        let home = tempfile::tempdir().expect("a temp HOME");
        let signer = FakeSigner::new();
        let key = signer.key("agent");
        let env = vec![
            ("SWARMOPS_GIT".to_owned(), path_text(&real_git(&server))),
            ("HOME".to_owned(), path_text(home.path())),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
            (SSH_KEYGEN_ENV.to_owned(), path_text(&signer.path())),
            (SIGNING_KEY_ENV.to_owned(), path_text(&key)),
        ];
        let store = Store::init().with_env(&vars(&env));
        let url = http.url(REPO);
        let add = ["remote", "add", "origin", url.as_str(), "--branch", "main"];
        store.read(&add).ok();
        let fetched = store.read(&["fetch", "origin"]).ok();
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

    /// Marks `main`, [`AGENT`]'s key listed, its intake on.
    fn mark(&self) {
        let text = marking(AGENT, "agent", "\"main\"", "");
        fs::write(Path::new(self.store.path()).join("signing.toml"), text).expect("write");
    }

    /// What `main` names.
    fn main(&self) -> String {
        let shown = self.store.show("main");
        shown["id"].as_str().expect("main's id").to_owned()
    }

    /// `sync origin` as [`AGENT`].
    fn sync(&self) -> Run {
        self.store.run_as(AGENT, &["sync", "origin"], &[])
    }

    /// The commit the remote's `main` names.
    fn remote_head(&self) -> String {
        (self.server.rev_parse(REPO, "refs/heads/main")).expect("the remote's main")
    }

    /// A commit on the remote's `main` as `sign` says, `main` moved to it: its id and what a
    /// check of it is sent.
    fn remote_commit(&self, message: &str, sign: Sign<'_>) -> (String, String) {
        let head = self.remote_head();
        let git = || {
            let mut git = self.server.command();
            git.arg("--git-dir").arg(self.server.bare(REPO));
            git
        };
        let tree = git_in(git(), &["rev-parse", &format!("{head}^{{tree}}")], b"");
        let write = |bytes: &[u8]| {
            git_in(
                git(),
                &["hash-object", "-t", "commit", "-w", "--stdin"],
                bytes,
            )
        };
        let made = signed_commit(
            &self.signer,
            write,
            (&tree, &[head.as_str()]),
            message,
            sign,
        );
        git_in(
            git(),
            &["update-ref", "refs/heads/main", &made.0, &head],
            b"",
        );
        made
    }

    /// A change on `main` putting `path`, landed (signed, `main` being marked).
    fn landed(&self, path: &str) -> String {
        let main = self.main();
        let head = self.store.commit(AGENT, path, "x\n", Some(&main));
        let landed = self.store.run_as(AGENT, &["land", &head], &[]).ok();
        landed["landed"].as_str().expect("landed").to_owned()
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

/// A fetch of unsigned commits onto a store whose `main` is marked moves the tracking ref only:
/// it is not judged, and no tool runs; `main` stays.
#[test]
fn a_fetch_of_unsigned_commits_moves_only_the_tracking_ref() {
    let s = GitSync::new();
    s.mark();
    let main = s.main();
    let (theirs, _) = s.remote_commit("theirs", Sign::Not);
    let fetched = s.store.read(&["fetch", "origin"]).ok();
    let tracked = fetched["head"]["changeset"].as_str().expect("a head");
    assert_ne!(tracked, main, "{fetched}");
    let shown = s.store.show(tracked);
    assert_eq!(shown["metadata"]["git.oid"], theirs.as_str(), "{shown}");
    assert_eq!(s.main(), main);
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// A git sync onto a marked `main` whose remote holds an unsigned commit is `unsigned_commit`,
/// naming the remote's commit, whether it would fast-forward or relocate a signed land of the
/// host's: `main` stays, nothing is pushed, no sign runs.
#[test]
fn a_git_sync_onto_unsigned_remote_commits_is_refused_and_main_stays() {
    // 1. A fast-forward.
    let s = GitSync::new();
    s.mark();
    let main = s.main();
    let (theirs, _) = s.remote_commit("theirs", Sign::Not);
    let refused = s.sync();
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "unsigned_commit",
        "{refused}"
    );
    assert_eq!(envelope["details"]["commit"], theirs.as_str(), "{refused}");
    assert_eq!(s.main(), main);

    // 2. A relocation of the host's signed land onto it.
    let mine = s.landed("mine.txt");
    let refused = s.sync();
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "unsigned_commit",
        "{refused}"
    );
    assert_eq!(envelope["details"]["commit"], theirs.as_str(), "{refused}");
    assert_eq!(s.main(), mine);
    assert_eq!(s.remote_head(), theirs, "nothing pushed");
    assert_eq!(signs(&s.signer).len(), 1, "the land's sign only");
    assert!(
        verifies(&s.signer).is_empty(),
        "an unsigned commit runs no verify"
    );
}

/// A git sync onto a marked `main`, its intake on, whose remote did not move and whose
/// unpublished range holds an unsigned merge, is `merge_not_signable`: the head it would make the
/// range again onto brings nothing new, and the relocation refuses the merge.
#[test]
fn a_git_sync_with_intake_on_refuses_a_merge_it_would_sign() {
    let s = GitSync::new();
    let base = s.main();
    let one = s.store.commit(AGENT, "one.txt", "1\n", Some(&base));
    let side = s.store.commit(AGENT, "side.txt", "s\n", Some(&base));
    let merge = merge_of(s.store.path(), &[&one, &side]);
    let set = ["ref", "set", "main", &merge, "--expect", &base];
    s.store.run_as(AGENT, &set, &[]).ok();
    s.mark();

    let refused = s.sync();
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "merge_not_signable",
        "{refused}"
    );
    assert_eq!(
        envelope["details"]["changeset"],
        merge.as_str(),
        "{refused}"
    );
    assert_eq!(s.main(), merge);
    assert!(signs(&s.signer).is_empty(), "no sign ran");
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

/// A git sync that relocates a signed land of the host's onto two good remote commits checks
/// each remote commit once: when it admits the head it lands onto, and not again when it moves
/// `main` above them; what it signed is not checked. The sync pushes the signed relocation.
#[test]
fn a_sync_verifies_each_remote_commit_once() {
    let s = GitSync::new();
    s.mark();
    let mine = s.landed("mine.txt");
    let (_, one) = s.remote_commit("one", Sign::By("agent"));
    let (_, two) = s.remote_commit("two", Sign::By("agent"));

    let synced = s.sync().ok();
    assert_eq!(synced["status"], "pushed", "{synced}");
    assert_ne!(s.main(), mine);
    let stdins: Vec<Vec<u8>> = verifies(&s.signer)
        .into_iter()
        .map(|run| run.stdin)
        .collect();
    assert_eq!(
        stdins,
        [two.into_bytes(), one.into_bytes()],
        "each once, newest first"
    );
    // The land's, the test's own two for the remote commits, and the relocation's.
    assert_eq!(signs(&s.signer).len(), 4, "one sign by the sync");
    s.store.assert_clean("after the judged sync");
}

/// The served store a native sync syncs with.
const UPSTREAM: &str = "acme";

/// The upstream's grants: ada reads, pushes and lands.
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
    let changes = json!([{"path": path, "op": "put", "content": {"inline": "x\n"}}]);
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

/// A native sync onto a marked `main` whose upstream moved by an unsigned changeset is
/// `unsigned_commit` naming it: the host's `main` stays, and no tool runs.
#[test]
fn a_native_sync_onto_unsigned_remote_commits_is_refused_and_main_stays() {
    let served = ServeSite::new::<Swarmops>();
    served.init(UPSTREAM);
    let upstream = path_text(&served.store(UPSTREAM));
    fs::write(served.store(UPSTREAM).join("access.toml"), WRITE_ACCESS).expect("write access");
    advance(&upstream, &agent(2), "README.md", &[]);

    let git = GitServer::new();
    let home = tempfile::tempdir().expect("a temp HOME");
    let signer = FakeSigner::new();
    let key = signer.key("agent");
    let env = vec![
        ("SWARMOPS_GIT".to_owned(), path_text(&real_git(&git))),
        ("HOME".to_owned(), path_text(home.path())),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ("GIT_SSH_COMMAND".to_owned(), served.ssh_command(ADA)),
        (SSH_KEYGEN_ENV.to_owned(), path_text(&signer.path())),
        (SIGNING_KEY_ENV.to_owned(), path_text(&key)),
    ];
    let env = vars(&env);
    let host = Store::empty();
    let url = format!("so://ada@hub.example/{UPSTREAM}");
    run(&["--as", AGENT, "clone", &url, "--into", host.path()], &env).ok();
    let signing = marking(AGENT, "agent", "\"main\"", "");
    fs::write(Path::new(host.path()).join("signing.toml"), signing).expect("write the file");
    let before = host.show("main")["id"].clone();
    let theirs = advance(&upstream, &agent(2), "theirs.txt", &[]);

    let line = ["--repo", host.path(), "--as", AGENT, "sync", "origin"];
    let refused = run(&line, &env);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "unsigned_commit",
        "{refused}"
    );
    assert_eq!(
        envelope["details"]["changeset"],
        theirs.as_str(),
        "{refused}"
    );
    assert_eq!(host.show("main")["id"], before);
    assert!(signer.calls().is_empty(), "no tool ran");
}

/// The rules that mark `main`, requiring `tests` (M7-C2).
const RULES_MAIN: &str = "version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n";

/// M7-C2: a push through `serve` onto a `main` that `rules.toml` marks is refused in
/// `pre-receive` (`checks_required`), whatever it brings: `serve.git` holds none of its objects
/// and the store's `main` stays. Only a push to `refs/land/main` is judged.
#[test]
fn serve_push_onto_a_main_the_rules_mark_is_closed() {
    let p = Pushed::new();
    let store = p.served.store(SERVED);
    fs::remove_file(store.join("signing.toml")).expect("remove signing.toml");
    fs::write(store.join("rules.toml"), RULES_MAIN).expect("write rules.toml");
    let work = p.clone("work");
    let before = p.main_oid();
    let (oid, _) = p.commit(&work, "pushed", Sign::Not);
    let pushed = p.git_as(ADA, &work, &["push", "origin", "main"]);
    let stderr = String::from_utf8_lossy(&pushed.stderr);
    assert!(!pushed.status.success(), "{stderr}");
    assert!(stderr.contains("pre-receive hook declined"), "{stderr}");
    assert!(stderr.contains("checks_required"), "{stderr}");
    assert!(
        !p.serves_object(&oid),
        "the commit never left the quarantine"
    );
    assert_eq!(p.main_oid(), before);
}

/// The length of the journal of the store at `path`: what a sync that fetched would have grown.
fn journal_len(path: &str) -> u64 {
    let layout = swarmops_testkit::store::layout_of(path);
    fs::metadata(layout.journal_log())
        .expect("the journal")
        .len()
}

/// M7-C2: a git sync whose move of `main` `rules.toml` marks is refused (`checks_required`, op
/// `sync`) before it fetches anything: `main` stays and the store's journal does not grow.
#[test]
fn a_git_sync_move_of_a_main_the_rules_mark_is_closed() {
    let s = GitSync::new();
    fs::write(Path::new(s.store.path()).join("rules.toml"), RULES_MAIN).expect("write");
    let main = s.main();
    s.remote_commit("theirs", Sign::Not);
    let journal = journal_len(s.store.path());
    let refused = s.sync();
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "checks_required",
        "{refused}"
    );
    assert_eq!(envelope["details"]["op"], "sync", "{refused}");
    assert_eq!(envelope["details"]["ref"], "main", "{refused}");
    assert_eq!(s.main(), main);
    assert_eq!(journal_len(s.store.path()), journal, "nothing was fetched");
}

/// M7-C2: a native sync whose move of `main` `rules.toml` marks is refused (`checks_required`,
/// op `sync`) before it fetches anything: the host's `main` stays and its journal does not grow.
#[test]
fn a_native_sync_move_of_a_main_the_rules_mark_is_closed() {
    let served = ServeSite::new::<Swarmops>();
    served.init(UPSTREAM);
    let upstream = path_text(&served.store(UPSTREAM));
    fs::write(served.store(UPSTREAM).join("access.toml"), WRITE_ACCESS).expect("write access");
    advance(&upstream, &agent(2), "README.md", &[]);

    let git = GitServer::new();
    let home = tempfile::tempdir().expect("a temp HOME");
    let env = vec![
        ("SWARMOPS_GIT".to_owned(), path_text(&real_git(&git))),
        ("HOME".to_owned(), path_text(home.path())),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ("GIT_SSH_COMMAND".to_owned(), served.ssh_command(ADA)),
    ];
    let env = vars(&env);
    let host = Store::empty();
    let url = format!("so://ada@hub.example/{UPSTREAM}");
    run(&["--as", AGENT, "clone", &url, "--into", host.path()], &env).ok();
    fs::write(Path::new(host.path()).join("rules.toml"), RULES_MAIN).expect("write the file");
    let before = host.show("main")["id"].clone();
    advance(&upstream, &agent(2), "theirs.txt", &[]);
    let journal = journal_len(host.path());

    let line = ["--repo", host.path(), "--as", AGENT, "sync", "origin"];
    let refused = run(&line, &env);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(
        envelope["details"]["reason"], "checks_required",
        "{refused}"
    );
    assert_eq!(envelope["details"]["op"], "sync", "{refused}");
    assert_eq!(host.show("main")["id"], before);
    assert_eq!(journal_len(host.path()), journal, "nothing was fetched");
}
