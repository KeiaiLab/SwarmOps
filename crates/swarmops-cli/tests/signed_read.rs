//! Reading signatures (M42-5): `show --signed` and `log --signed` check a changeset's `gpgsig`
//! header against the signing file's keys, with the user's `ssh-keygen`, and report `good`,
//! `bad`, `unknown_key` or `none`.
//!
//! Each test runs the binary with a stand-in for `ssh-keygen` (testkit's `FakeSigner`), whose
//! verdict is a function of the bytes it is sent, so a test that expects `good` fails when the
//! payload is not the signed commit. Signed commits come from a signed land, or from a git
//! repository the test writes objects into (`git hash-object`, `git mktree`) and imports, the
//! armor made by the stand-in over the commit without its header.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use swarmops_testkit::git::{EmptyRepository, empty_repository};
use swarmops_testkit::signer::{FakeSigner, SignerCall, public_key};

use crate::support::{Store, agent};

/// The variable that names the `ssh-keygen` the binary runs.
const SSH_KEYGEN_ENV: &str = "SWARMOPS_SSH_KEYGEN";

/// The variable that names the key the binary signs with.
const SIGNING_KEY_ENV: &str = "SWARMOPS_SIGNING_KEY";

/// The time of every commit the tests write.
const WHEN: &str = "1700000000 +0000";

/// A store, a stand-in for `ssh-keygen`, and the key `lander`, every command run with both.
struct Read {
    /// The store.
    store: Store,
    /// The stand-in.
    signer: FakeSigner,
    /// Who lands.
    lander: String,
}

impl Read {
    /// A fresh store whose commands run with the stand-in and the key `lander`, its `main` at one
    /// changeset; no signing file yet.
    fn new() -> Read {
        let signer = FakeSigner::new();
        let file = signer.key("lander");
        let tool = signer.path();
        let env = [
            (SSH_KEYGEN_ENV, tool.to_str().expect("a UTF-8 path")),
            (SIGNING_KEY_ENV, file.to_str().expect("a UTF-8 path")),
        ];
        let store = Store::init().with_env(&env);
        let lander = agent(1);
        let base = store.commit(&lander, "a.txt", "a\n", None);
        let made = store.run_as(&lander, &["ref", "set", "main", &base, "--create"], &[]);
        made.ok();
        Read {
            store,
            signer,
            lander,
        }
    }

    /// Writes `signing.toml`: a `[[signer]]` for each `(who, key name)`, and a target table that
    /// has `main` landed by the lander.
    fn list(&self, signers: &[(&str, &str)]) {
        let tables: Vec<String> = (signers.iter())
            .map(|(who, key)| {
                let key = public_key(key);
                format!("\n[[signer]]\nwho = \"{who}\"\nformat = \"ssh\"\nkey = \"{key}\"\n")
            })
            .collect();
        let tables = tables.concat();
        let text =
            format!("version = 1\n{tables}\n[[target]]\nref = [\"main\"]\nland = \"lander\"\n");
        let path = Path::new(self.store.path()).join("signing.toml");
        std::fs::write(path, text).expect("write signing.toml");
    }

    /// `show <rev> --signed`'s `signed` field.
    fn signed(&self, rev: &str) -> Value {
        let shown = self.store.read(&["show", rev, "--signed"]).ok();
        shown["signed"].clone()
    }

    /// The runs of the tool that checked a signature, in order.
    fn verifies(&self) -> Vec<SignerCall> {
        let all = self.signer.calls();
        all.into_iter()
            .filter(|call| call.args.get(1).is_some_and(|mode| mode == "verify"))
            .collect()
    }

    /// Imports `oid` of `source` into the ref `into`.
    fn import(&self, source: &Source, oid: &str, into: &str) -> String {
        self.import_with(source, oid, into, &[])
    }

    /// Imports `oid` of `source` into the ref `into`, with `more` arguments.
    fn import_with(&self, source: &Source, oid: &str, into: &str, more: &[&str]) -> String {
        source.point("refs/heads/imported", oid);
        let mut line = vec![
            "git",
            "import",
            source.dir(),
            "--ref",
            "imported",
            "--into",
            into,
        ];
        line.extend_from_slice(more);
        self.store.run_as(&self.lander, &line, &[]).ok();
        self.store.show(into)["id"]
            .as_str()
            .expect("the imported head")
            .to_owned()
    }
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
    fn dir(&self) -> &str {
        self.repo.dir.to_str().expect("a UTF-8 path")
    }

    /// Runs git on the repository with `stdin`: what it prints, trimmed.
    fn git(&self, args: &[&str], stdin: &[u8]) -> String {
        let mut child = Command::new("git")
            .args(["--git-dir", self.dir()])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run git");
        child
            .stdin
            .take()
            .expect("a piped stdin")
            .write_all(stdin)
            .expect("write git's stdin");
        let output = child.wait_with_output().expect("wait for git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout)
            .expect("UTF-8 output")
            .trim()
            .to_owned()
    }

    /// Writes `commit` as a commit object: its id.
    fn write(&self, commit: &[u8]) -> String {
        // Literally: git's own check refuses a time written with a leading zero.
        let line = [
            "hash-object",
            "-t",
            "commit",
            "--literally",
            "-w",
            "--stdin",
        ];
        self.git(&line, commit)
    }

    /// Makes the ref `name` name `oid`.
    fn point(&self, name: &str, oid: &str) {
        self.git(&["update-ref", name, oid], b"");
    }

    /// The commit `oid`'s bytes, as `git cat-file commit` prints them.
    fn cat(&self, oid: &str) -> String {
        let output = Command::new("git")
            .args(["--git-dir", self.dir(), "cat-file", "commit", oid])
            .output()
            .expect("run git");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("a UTF-8 commit")
    }

    /// The commit a changeset of the same bytes would be signed as: the headers, with `time`
    /// in the author line, a blank line, `message`. `parent` is its first parent.
    fn unsigned(&self, parent: Option<&str>, time: &str, message: &str) -> String {
        let parent = parent.map(|parent| format!("parent {parent}\n"));
        let who = "Tester <tester@example.test>";
        format!(
            "tree {}\n{}author {who} {time}\ncommitter {who} {WHEN}\n\n{message}",
            self.tree,
            parent.unwrap_or_default()
        )
    }

    /// `unsigned`, signed by the key `key` of `signer`, written: the commit's id, and the bytes
    /// that were signed.
    fn signed(&self, signer: &FakeSigner, key: &str, unsigned: &str) -> (String, String) {
        let armor = signer.sign(&signer.key(key), unsigned.as_bytes());
        (
            self.write(&with_header(unsigned, &armor)),
            unsigned.to_owned(),
        )
    }
}

/// `commit` with `armor` as its `gpgsig` header, after the committer: the first line after
/// `gpgsig `, each next line after a space.
fn with_header(commit: &str, armor: &[u8]) -> Vec<u8> {
    let (head, message) = commit.split_once("\n\n").expect("a commit's headers");
    let armor = String::from_utf8(armor.to_vec()).expect("a UTF-8 armor");
    let lines: Vec<String> = (armor.trim_end_matches('\n').lines())
        .enumerate()
        .map(|(n, line)| match n {
            0 => format!("gpgsig {line}"),
            _ => format!(" {line}"),
        })
        .collect();
    format!("{head}\n{}\n\n{message}", lines.join("\n")).into_bytes()
}

/// `commit` without its `gpgsig` header and the lines that continue it.
fn without_header(commit: &str) -> String {
    let (head, message) = commit.split_once("\n\n").expect("a commit's headers");
    let mut kept: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in head.lines() {
        if line.starts_with("gpgsig ") {
            inside = true;
        } else if inside && line.starts_with(' ') {
        } else {
            inside = false;
            kept.push(line);
        }
    }
    format!("{}\n\n{message}", kept.join("\n"))
}

/// Each of the four statuses: no header is `none`, a signed land is `good` with the table's
/// `who` as written and the key, a key no table lists is `unknown_key` with no signer, and a
/// signed commit whose message byte was changed after it was signed is `bad`. The tool runs for
/// the two that name a listed key, over exactly the commit without its header, and only then.
#[test]
fn show_signed_gives_each_status() {
    let r = Read::new();
    r.list(&[("test-swarm/*", "lander")]);
    let source = Source::new();

    // 1. No header: none, and no tool.
    let none = r.signed("main");
    assert_eq!(none, serde_json::json!({"status": "none"}));
    assert!(r.signer.calls().is_empty(), "no tool ran");

    // 2. A signed land, good: its commit is the signed payload and the header.
    let head = r.store.commit(&r.lander, "b.txt", "b\n", Some("main"));
    let landed = r.store.run_as(&r.lander, &["land", &head], &[]).ok();
    let id = landed["landed"].as_str().expect("the land").to_owned();
    let good = r.signed(&id);
    assert_eq!(good["status"], "good", "{good}");
    assert_eq!(good["format"], "ssh");
    assert_eq!(good["signer"], "test-swarm/*");
    assert_eq!(good["key"], public_key("lander"));
    let checks = r.verifies();
    assert_eq!(checks.len(), 1, "one check");
    let signed_by_the_land = r.signer.calls()[0].stdin.clone();
    assert_eq!(
        checks[0].stdin, signed_by_the_land,
        "the bytes that were signed"
    );
    let git = empty_repository();
    r.store
        .read(&["git", "export", git.dir.to_str().unwrap()])
        .ok();
    let oid = r.store.show(&id)["metadata"]["git.oid"]
        .as_str()
        .unwrap()
        .to_owned();
    let exported = Source {
        repo: git,
        tree: String::new(),
    }
    .cat(&oid);
    assert_eq!(without_header(&exported).as_bytes(), checks[0].stdin);

    // 3. A key no table lists: unknown_key, no signer, the key named, no new run.
    let unsigned = source.unsigned(None, "1700000000 +0000", "stranger\n");
    let (stranger, _) = source.signed(&r.signer, "stranger", &unsigned);
    r.import(&source, &stranger, "work/stranger");
    let unknown = r.signed("work/stranger");
    let expected = serde_json::json!({
        "status": "unknown_key", "format": "ssh", "key": public_key("stranger"),
    });
    assert_eq!(unknown, expected);
    assert_eq!(r.verifies().len(), 1, "an unknown key runs no tool");

    // 4. A listed key, and a message that is not what was signed: bad.
    let unsigned = source.unsigned(None, "1700000000 +0000", "as signed\n");
    let armor = r.signer.sign(&r.signer.key("lander"), unsigned.as_bytes());
    let altered = unsigned.replace("as signed", "as signeD");
    let forged = source.write(&with_header(&altered, &armor));
    r.import(&source, &forged, "work/forged");
    let bad = r.signed("work/forged");
    assert_eq!(bad["status"], "bad", "{bad}");
    assert_eq!(bad["signer"], "test-swarm/*");
    assert_eq!(bad["key"], public_key("lander"));
    let checks = r.verifies();
    assert_eq!(checks.len(), 2);
    assert_eq!(
        checks[1].stdin,
        altered.as_bytes(),
        "over the commit as imported"
    );

    // 5. Without the flag: no field, no tool.
    let plain = r.store.show("work/forged");
    assert!(plain.get("signed").is_none(), "{plain}");
    assert_eq!(r.verifies().len(), 2);
}

/// A signed commit imported from git reads as a land's does: `good` for a listed key, the tool
/// sent exactly what `git cat-file commit` prints without its `gpgsig` header.
#[test]
fn an_imported_signed_commit_reads_the_same_way() {
    let r = Read::new();
    r.list(&[("test-swarm/*", "lander")]);
    let source = Source::new();
    let unsigned = source.unsigned(None, "1700000000 +0000", "imported\n");
    let (oid, _) = source.signed(&r.signer, "lander", &unsigned);
    r.import(&source, &oid, "work/in");

    let report = r.signed("work/in");
    assert_eq!(report["status"], "good", "{report}");
    assert_eq!(report["signer"], "test-swarm/*");
    let checks = r.verifies();
    assert_eq!(checks.len(), 1);
    assert_eq!(
        checks[0].stdin,
        without_header(&source.cat(&oid)).as_bytes()
    );
    assert_eq!(checks[0].stdin, unsigned.as_bytes());
}

/// An import that exports to a new commit (a time written with a leading zero renders back as
/// another) cannot be the commit that was signed: `bad`, though the key is listed.
#[test]
fn a_lossy_import_s_signature_is_bad() {
    let r = Read::new();
    r.list(&[("test-swarm/*", "lander")]);
    let source = Source::new();
    let unsigned = source.unsigned(None, "01700000000 +0000", "lossy\n");
    let (oid, _) = source.signed(&r.signer, "lander", &unsigned);
    r.import_with(&source, &oid, "work/lossy", &["--lossy", "nonstandard"]);

    let shown = r.store.show("work/lossy");
    assert!(shown["metadata"].get("git.lossy").is_some(), "{shown}");
    let report = r.signed("work/lossy");
    assert_eq!(report["status"], "bad", "{report}");
    assert_eq!(report["signer"], "test-swarm/*");
    assert_eq!(r.verifies().len(), 1, "the tool was asked, and refused");
}

/// `log --signed` gives each entry its report, and runs the tool once for each entry whose key
/// the file lists: not for an unsigned entry, not for an unknown key. Without the flag no entry
/// has the field and no tool runs.
#[test]
fn log_signed_runs_the_tool_once_per_known_key_entry() {
    let r = Read::new();
    r.list(&[("test-swarm/*", "lander")]);
    let source = Source::new();

    // 1. Four commits, oldest first: signed by a listed key, by a stranger, unsigned, signed.
    let first = source.unsigned(None, "1700000000 +0000", "one\n");
    let (one, _) = source.signed(&r.signer, "lander", &first);
    let second = source.unsigned(Some(&one), "1700000001 +0000", "two\n");
    let (two, _) = source.signed(&r.signer, "stranger", &second);
    let third = source.unsigned(Some(&two), "1700000002 +0000", "three\n");
    let three = source.write(third.as_bytes());
    let fourth = source.unsigned(Some(&three), "1700000003 +0000", "four\n");
    let (four, _) = source.signed(&r.signer, "lander", &fourth);
    r.import(&source, &four, "work/chain");
    let before = r.signer.calls().len();

    // 2. Without the flag.
    let plain = r.store.read(&["log", "work/chain"]).ok();
    for entry in plain["entries"].as_array().expect("entries") {
        assert!(entry.get("signed").is_none(), "{entry}");
    }
    assert_eq!(r.signer.calls().len(), before, "no tool ran");

    // 3. With it.
    let page = r.store.read(&["log", "work/chain", "--signed"]).ok();
    let entries = page["entries"].as_array().expect("entries");
    let statuses: Vec<&str> = entries
        .iter()
        .map(|entry| entry["signed"]["status"].as_str().expect("a status"))
        .collect();
    assert_eq!(statuses, ["good", "none", "unknown_key", "good"], "{page}");
    assert_eq!(entries[2]["signed"].get("signer"), None);
    assert_eq!(entries[0]["signed"]["signer"], "test-swarm/*");
    assert_eq!(r.verifies().len(), 2, "one run for each listed key");
    assert_eq!(r.signer.calls().len(), before + 2);
}

/// A signature whose key no table lists runs no tool: the armor names the key. So it answers
/// `unknown_key` with no tool to run (none named), with no signing file at all, and for an
/// OpenPGP signature, which this build does not check.
#[test]
fn an_unknown_ssh_key_runs_no_tool() {
    // 1. No tool is named, and no file: a signature is unknown, not a refusal.
    let store = Store::init();
    let signer = FakeSigner::new();
    let source = Source::new();
    let unsigned = source.unsigned(None, "1700000000 +0000", "no file\n");
    let (oid, _) = source.signed(&signer, "stranger", &unsigned);
    source.point("refs/heads/imported", &oid);
    let line = [
        "git",
        "import",
        source.dir(),
        "--ref",
        "imported",
        "--into",
        "work/x",
    ];
    store.run_as(&agent(1), &line, &[]).ok();
    let shown = store.read(&["show", "work/x", "--signed"]).ok();
    let expected = serde_json::json!({
        "status": "unknown_key", "format": "ssh", "key": public_key("stranger"),
    });
    assert_eq!(shown["signed"], expected, "{shown}");
    assert!(signer.calls().iter().all(|call| call.args[1] != "verify"));

    // 2. A file that lists another key, with the tool there: no run.
    let r = Read::new();
    r.list(&[("test-swarm/*", "lander")]);
    let (oid, _) = source.signed(&r.signer, "stranger", &unsigned);
    r.import(&source, &oid, "work/y");
    assert_eq!(r.signed("work/y")["status"], "unknown_key");
    assert!(r.verifies().is_empty(), "no tool ran");

    // 3. OpenPGP: not checked here, so unknown, and no tool.
    let pgp = b"-----BEGIN PGP SIGNATURE-----\n\niQEzBAABCAAdFiEE\n-----END PGP SIGNATURE-----\n";
    let pgp_commit = source.write(&with_header(&source.unsigned(None, WHEN, "pgp\n"), pgp));
    r.import(&source, &pgp_commit, "work/pgp");
    let report = r.signed("work/pgp");
    let expected = serde_json::json!({"status": "unknown_key", "format": "openpgp"});
    assert_eq!(report, expected);

    // 4. A header that is no signature, though it starts as one: bad, and no tool.
    let junk =
        b"-----BEGIN SSH SIGNATURE-----\nbm90IGEgc2lnbmF0dXJl\n-----END SSH SIGNATURE-----\n";
    let junk_commit = source.write(&with_header(&source.unsigned(None, WHEN, "junk\n"), junk));
    r.import(&source, &junk_commit, "work/junk");
    let report = r.signed("work/junk");
    assert_eq!(report["status"], "bad", "{report}");
    assert!(r.verifies().is_empty(), "no tool ran");

    // 5. A listed key and no tool to check it: refused, not guessed.
    let bare = Store::init().with_env(&[(SSH_KEYGEN_ENV, "/nonexistent/ssh-keygen")]);
    let list = bare.path().to_owned();
    let (oid, _) = source.signed(&r.signer, "lander", &unsigned);
    source.point("refs/heads/imported", &oid);
    let line = [
        "git",
        "import",
        source.dir(),
        "--ref",
        "imported",
        "--into",
        "work/z",
    ];
    bare.run_as(&agent(1), &line, &[]).ok();
    let text = format!(
        "version = 1\n\n[[signer]]\nwho = \"test-swarm/*\"\nformat = \"ssh\"\nkey = \"{}\"\n",
        public_key("lander")
    );
    std::fs::write(Path::new(&list).join("signing.toml"), text).expect("write signing.toml");
    let refused = bare.read(&["show", "work/z", "--signed"]);
    let envelope = refused.err("E_INVALID_ARG");
    assert_eq!(
        envelope["details"]["reason"], "signer_tool_missing",
        "{refused}"
    );
}

/// A signed land's message is the commit's, so `show` prints its trailer block, which an
/// unsigned land's message has none of.
#[test]
fn a_signed_land_s_message_shows_its_trailers() {
    let r = Read::new();
    r.list(&[("test-swarm/*", "lander")]);
    let key = "0190a5b2-7c3d-7e4f-8a5b-6c7d8e9f0a1b";

    let head = r.store.commit(&r.lander, "b.txt", "b\n", Some("main"));
    let landed = r
        .store
        .run_as(&r.lander, &["land", &head, "--key", key], &[])
        .ok();
    let shown = r.store.show(landed["landed"].as_str().expect("the land"));
    let message = shown["message"].as_str().expect("a message");
    assert!(
        message.contains(&format!("SwarmOps-Land-Key: {key}")),
        "{message}"
    );
    assert!(message.contains("SwarmOps-Squashed-From: "), "{message}");

    // An unsigned land, onto a target the file does not name, has neither.
    let other = r.store.commit(&r.lander, "c.txt", "c\n", Some("main"));
    let main = r.store.show("main")["id"]
        .as_str()
        .expect("main")
        .to_owned();
    let made = ["ref", "set", "release/1", &main, "--create"];
    r.store.run_as(&r.lander, &made, &[]).ok();
    let other_key = "0190a5b2-7c3d-7e4f-8a5b-6c7d8e9f0a1c";
    let line = ["land", &other, "--target", "release/1", "--key", other_key];
    let plain = r.store.run_as(&r.lander, &line, &[]).ok();
    let shown = r.store.show(plain["landed"].as_str().expect("the land"));
    let message = shown["message"].as_str().expect("a message");
    assert!(!message.contains("SwarmOps-"), "{message}");
}
