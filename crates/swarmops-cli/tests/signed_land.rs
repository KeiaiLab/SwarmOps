//! A signed land (M42-3): a land on the store's host onto a target `signing.toml` marks is signed
//! by its lander outside the writer lock, and moves the ref only to the signed changeset; every
//! other writer onto such a target is refused.
//!
//! Each test runs the binary with a stand-in for `ssh-keygen` (testkit's `FakeSigner`), whose
//! signature is a function of what it signs, and reads what the land wrote through the
//! repository, git through `git cat-file`, and the stand-in's record of its runs. None of them
//! reads a signature back through SwarmOps.

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use camino::Utf8Path;
use serde_json::Value;
use swarmops_core::{Changeset, ChangesetId, ObjectId};
use swarmops_repo::LocalRepo;
use swarmops_testkit::signer::{FakeSigner, public_key};

use crate::support::{Store, agent};

/// The variable that names the `ssh-keygen` the binary runs.
const SSH_KEYGEN_ENV: &str = "SWARMOPS_SSH_KEYGEN";

/// The variable that names the key the binary signs with.
const SIGNING_KEY_ENV: &str = "SWARMOPS_SIGNING_KEY";

/// A store, a stand-in for `ssh-keygen` and the lander's key, every command run with both.
struct Signed {
    /// The store.
    store: Store,
    /// The stand-in.
    signer: FakeSigner,
    /// Who lands.
    lander: String,
}

impl Signed {
    /// A fresh store whose commands run with the stand-in and the key `key`, its `main` at one
    /// changeset; no signing file yet.
    fn new(key: &str) -> Signed {
        let signer = FakeSigner::new();
        let file = signer.key(key);
        let tool = signer.path();
        let env = [
            (SSH_KEYGEN_ENV, tool.to_str().expect("a UTF-8 path")),
            (SIGNING_KEY_ENV, file.to_str().expect("a UTF-8 path")),
        ];
        let store = Store::init().with_env(&env);
        let lander = agent(1);
        let base = store.commit(&lander, "a.txt", "a\n", None);
        let main = store.run_as(&lander, &["ref", "set", "main", &base, "--create"], &[]);
        main.ok();
        Signed {
            store,
            signer,
            lander,
        }
    }

    /// Writes `signing.toml`: the lander's key `key`, and a target table for `refs`.
    fn mark(&self, key: &str, refs: &str) {
        let text = format!(
            "version = 1\n\n[[signer]]\nwho = \"{}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
             [[target]]\nref = [{refs}]\nland = \"lander\"\n",
            self.lander,
            public_key(key)
        );
        self.write_file(&text);
    }

    /// Writes `text` as `signing.toml`.
    fn write_file(&self, text: &str) {
        std::fs::write(Path::new(self.store.path()).join("signing.toml"), text)
            .expect("write signing.toml");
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

    /// Runs `args` as the lander.
    fn run(&self, args: &[&str]) -> crate::support::Run {
        self.store.run_as(&self.lander, args, &[])
    }

    /// The stored changeset `id`.
    fn changeset(&self, id: &str) -> Changeset {
        let repo = LocalRepo::open(Utf8Path::new(self.store.path())).expect("open the store");
        let id = changeset_id(id);
        repo.changeset(id)
            .unwrap()
            .expect("the changeset")
            .changeset
    }
}

/// The changeset id `hex` writes.
fn changeset_id(hex: &str) -> ChangesetId {
    ChangesetId::new(ObjectId::from_hex(hex).expect("a changeset id"))
}

/// The value of metadata `key` of `cs`, as text.
fn meta(cs: &Changeset, key: &str) -> Option<String> {
    (cs.metadata.iter())
        .find(|(k, _)| k == key)
        .map(|(_, value)| String::from_utf8(value.clone()).expect("UTF-8 metadata"))
}

/// The `gpgsig` header of `cs`, with the line break the tool printed after it.
fn signature(cs: &Changeset) -> Vec<u8> {
    let (_, value) = (cs.extra_headers.iter())
        .find(|(key, _)| key == b"gpgsig")
        .expect("a gpgsig header");
    let mut armor = value.clone();
    armor.push(b'\n');
    armor
}

/// `envelope`'s `details.reason`.
fn reason(envelope: &Value) -> &str {
    envelope["details"]["reason"].as_str().expect("a reason")
}

/// A way a run of the tool answers, by name: the instruction queued for it.
type Answer<'a> = (&'a str, &'a dyn Fn(&FakeSigner));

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

/// A land onto a marked target writes one changeset that carries its signature: a `gpgsig`
/// header, `git.oid` and `lander`; the commit it exports to is what the tool signed with the
/// header added, and the signature is good for the lander's key over it; the tool ran once.
#[test]
fn a_land_onto_a_marked_target_is_signed() {
    let s = Signed::new("lander");
    s.mark("lander", "\"main\"");
    let head = s.change("b.txt");

    // 1. The land, signed.
    let landed = s.run(&["land", &head]).ok();
    let id = landed["landed"].as_str().expect("the landed changeset");
    assert_eq!(landed["relocated"], false, "{landed}");
    assert_eq!(s.main(), id);
    let calls = s.signer.calls();
    assert_eq!(calls.len(), 1, "one run of the tool");
    assert_eq!(calls[0].args[..2], ["-Y", "sign"]);

    // 2. The changeset carries the signature and the commit's id.
    let cs = s.changeset(id);
    let armor = signature(&cs);
    let oid = meta(&cs, "git.oid").expect("git.oid");
    assert_eq!(meta(&cs, "lander").as_deref(), Some(s.lander.as_str()));
    assert!(
        s.signer
            .verify(&public_key("lander"), &armor, &calls[0].stdin)
    );

    // 3. Exported, the commit is the payload with the header after the committer.
    let git = swarmops_testkit::git::empty_repository();
    let repo = git.dir.to_str().expect("a UTF-8 path");
    s.store.read(&["git", "export", repo]).ok();
    let shown = Command::new("git")
        .args(["-C", repo, "cat-file", "commit", &oid])
        .output()
        .expect("run git");
    assert!(shown.status.success(), "{shown:?}");
    let payload = String::from_utf8(calls[0].stdin.clone()).expect("a UTF-8 payload");
    let (head_lines, message) = payload.split_once("\n\n").expect("a commit's headers");
    let header: String = String::from_utf8(armor)
        .expect("a UTF-8 armor")
        .trim_end_matches('\n')
        .lines()
        .enumerate()
        .map(|(n, line)| match n {
            0 => format!("gpgsig {line}\n"),
            _ => format!(" {line}\n"),
        })
        .collect();
    let expected = format!("{head_lines}\n{header}\n{message}");
    assert_eq!(String::from_utf8(shown.stdout).unwrap(), expected);
}

/// A land onto a target the file does not name lands as it does without the file: the same
/// changeset as in a store without one, and no tool run.
#[test]
fn a_land_onto_an_unmarked_target_is_as_today() {
    let s = Signed::new("lander");
    let head = s.change("b.txt");
    let plain = Store::copy_of(&s.store);
    s.mark("lander", "\"release/*\"");
    let now = [(swarmops_ops::NOW_ENV, "1800000000")];

    let signed = s.store.run_as(&s.lander, &["land", &head], &now).ok();
    let unsigned = plain.run_as(&s.lander, &["land", &head], &now).ok();
    assert_eq!(signed["landed"], unsigned["landed"]);
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// A land whose target moves while its tool runs is not made anew under the lock: its next
/// attempt merges onto the new head and is signed again, over its own parent; `relocated` is
/// false. The other land, by another process, ran meanwhile: the tool held no lock.
#[test]
fn a_target_that_moves_is_signed_again() {
    let s = Signed::new("lander");
    s.mark("lander", "\"main\"");
    let (first, second) = (s.change("b.txt"), s.change("c.txt"));

    // 1. The first land's tool is held; the second lands meanwhile.
    s.signer.hold();
    let (land, other) = thread::scope(|scope| {
        let land = scope.spawn(|| s.run(&["land", &first]));
        runs_reach(&s.signer, 1);
        let other = s.run(&["land", &second]).ok();
        s.signer.release();
        (land.join().unwrap(), other)
    });
    let land = land.ok();

    // 2. Three runs: the held one, the other land's, and the held land's second attempt.
    assert_eq!(land["attempts"], 2, "{land}");
    assert_eq!(land["relocated"], false, "{land}");
    let calls = s.signer.calls();
    assert_eq!(calls.len(), 3);
    let parent = |n: usize| {
        let text = String::from_utf8(calls[n].stdin.clone()).unwrap();
        text.lines()
            .find(|l| l.starts_with("parent "))
            .unwrap()
            .to_owned()
    };
    assert_ne!(parent(0), parent(2), "signed again over the new head");
    let landed = s.changeset(land["landed"].as_str().unwrap());
    let other_id = changeset_id(other["landed"].as_str().unwrap());
    assert_eq!(landed.parents, [other_id]);
}

/// The tool runs outside the writer lock: while a land's tool is held, another process commits
/// and moves a ref, and the land then lands on what it merged.
#[test]
fn the_tool_runs_outside_the_writer_lock() {
    let s = Signed::new("lander");
    s.mark("lander", "\"main\"");
    let head = s.change("b.txt");
    s.signer.hold();
    let landed = thread::scope(|scope| {
        let land = scope.spawn(|| s.run(&["land", &head]));
        runs_reach(&s.signer, 1);
        let other = s.store.commit(&s.lander, "c.txt", "c\n", None);
        let made = ["ref", "set", "work/x", &other, "--create"];
        s.run(&made).ok();
        s.signer.release();
        land.join().unwrap()
    });
    let landed = landed.ok();
    assert_eq!(landed["attempts"], 1, "{landed}");
    assert_eq!(s.main(), landed["landed"].as_str().unwrap());
}

/// A tool that fails, or that exits 0 with no signature (nothing printed, as when a stray
/// helper holds its pipe, or bytes that are no armor, or an armor of another key), moves nothing:
/// `signing_failed`, the journal as it was, `main` where it was.
#[test]
fn a_tool_that_fails_moves_nothing() {
    let s = Signed::new("lander");
    s.mark("lander", "\"main\"");
    let head = s.change("b.txt");
    let main = s.main();
    let other = s.signer.sign(&s.signer.key("other"), b"payload");
    s.signer.key("lander");
    let answers: [Answer<'_>; 4] = [
        ("exit 1", &|f| {
            f.fail(1);
        }),
        ("no output", &|f| {
            f.print(b"");
        }),
        ("no armor", &|f| {
            f.print(b"not a signature\n");
        }),
        ("another key", &|f| {
            f.print(&other);
        }),
    ];
    for (what, queue) in answers {
        queue(&s.signer);
        let journal = s.store.journal_len();
        let changesets = changeset_objects(s.store.path());
        let refused = s.run(&["land", &head]);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(reason(&envelope), "signing_failed", "{what}: {refused}");
        assert_eq!(
            changeset_objects(s.store.path()),
            changesets,
            "{what}: no L object, and no unsigned one"
        );
        assert_eq!(s.store.journal_len(), journal, "{what}: no frame");
        assert_eq!(s.main(), main, "{what}");
    }
    s.store.assert_clean("after the refused lands");
}

/// A configured key that is not one the file lists for the lander refuses the land before any
/// tool runs: `signer_not_listed`, naming the lander.
#[test]
fn a_key_that_is_not_the_lander_s_runs_no_tool() {
    let s = Signed::new("lander");
    s.mark("someone-else", "\"main\"");
    let head = s.change("b.txt");
    let refused = s.run(&["land", &head]);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(reason(&envelope), "signer_not_listed", "{refused}");
    assert_eq!(envelope["details"]["identity"], s.lander.as_str());
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// A signing file this build does not read refuses every land: `signing_file_invalid`, with its
/// line, and no tool runs.
#[test]
fn an_invalid_file_refuses_the_land() {
    let s = Signed::new("lander");
    s.write_file("version = 2\n");
    let head = s.change("b.txt");
    let journal = s.store.journal_len();
    let refused = s.run(&["land", &head]);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(reason(&envelope), "signing_file_invalid", "{refused}");
    assert_eq!(envelope["details"]["line"], 1);
    assert_eq!(s.store.journal_len(), journal);
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// A keyed signed land run again replays what it landed: no second run of the tool.
#[test]
fn a_keyed_signed_land_replays() {
    let s = Signed::new("lander");
    s.mark("lander", "\"main\"");
    let head = s.change("b.txt");
    let key = "0190a5b2-7c3d-7e4f-8a5b-6c7d8e9f0a1b";
    let first = s.run(&["land", &head, "--key", key]).ok();
    let again = s.run(&["land", &head, "--key", key]).ok();
    assert_eq!(again["status"], "replayed", "{again}");
    assert_eq!(again["landed"], first["landed"]);
    assert_eq!(s.signer.calls().len(), 1);
}

/// Every writer onto a marked target that neither signs nor is judged in this build is
/// `signing_required`, naming the ref and the writer: no frame, and no tool run. (`revert` and
/// `land group` sign, M42-4; `ref set` and `ref txn` judge the commits they bring, M42-6.)
#[test]
fn every_other_writer_onto_a_marked_target_is_signing_required() {
    let s = Signed::new("lander");
    let changes = s.store.changes("advance", "c.txt", "c\n");
    let git = swarmops_testkit::git::empty_repository();
    let repo = git.dir.to_str().expect("a UTF-8 path").to_owned();
    s.store.read(&["git", "export", &repo]).ok();
    s.mark("lander", "\"main\"");

    let writers: [(&str, Vec<&str>); 2] = [
        (
            "commit_advance",
            vec![
                "commit",
                "-m",
                "c",
                "--changes",
                &changes,
                "--advance",
                "main",
            ],
        ),
        ("git_import", vec!["git", "import", &repo, "--into", "main"]),
    ];
    for (op, args) in writers {
        let journal = s.store.journal_len();
        let refused = s.run(&args);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(reason(&envelope), "signing_required", "{op}: {refused}");
        assert_eq!(envelope["details"]["ref"], "main", "{op}");
        assert_eq!(envelope["details"]["op"], op, "{op}");
        assert_eq!(s.store.journal_len(), journal, "{op}: no frame");
    }
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// `op undo` moves a ref back to a value no judge saw for that move, so the undo of an
/// operation that moved a ref a rule marks with `intake` on is refused before anything is
/// written: `signing_required` with `details.op` `op_undo`, and a hint to move the ref with
/// `ref set`, which is judged. The undo of an operation that moved only a ref no rule marks goes
/// on as without signing.
#[test]
fn op_undo_of_a_ref_marked_with_intake_is_refused() {
    let s = Signed::new("lander");
    let base = s.main();
    s.run(&["ref", "set", "release/1", &base, "--create"]).ok();
    let next = s.change("b.txt");
    s.run(&["ref", "set", "release/1", &next, "--expect", &base])
        .ok();
    s.run(&["ref", "set", "topic", &next, "--create"]).ok();
    let log = s.store.read(&["op", "log", "-n", "2"]).ok();
    let op_id = |n: usize| log["ops"][n]["id"].as_str().expect("an op id").to_owned();
    let (topic, release) = (op_id(0), op_id(1));
    s.mark("lander", "\"release/*\"");

    // 1. The release's move: refused, nothing written, the ref where it is.
    let journal = s.store.journal_len();
    let refused = s.run(&["op", "undo", &release]);
    let envelope = refused.err("E_POLICY_DENIED");
    assert_eq!(reason(&envelope), "signing_required", "{refused}");
    assert_eq!(envelope["details"]["ref"], "release/1");
    assert_eq!(envelope["details"]["op"], "op_undo");
    let hint = envelope["hint"].as_str().expect("a hint");
    assert!(hint.contains("ref set"), "{hint}");
    assert_eq!(s.store.journal_len(), journal, "no frame");
    assert_eq!(s.store.show("release/1")["id"], next.as_str());

    // 2. The creation of a ref no rule marks: undone, as without signing.
    s.run(&["op", "undo", &topic]).ok();
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// `op undo` moves a marked ref back to a head it held when the ref's rule has `intake` off: no
/// move of the ref is judged then, so the undo is not either. It runs no tool.
#[test]
fn op_undo_moves_a_marked_release_back_without_a_tool() {
    let s = Signed::new("lander");
    let base = s.main();
    let made = s.run(&["ref", "set", "release/1", &base, "--create"]).ok();
    let _ = made;
    let next = s.change("b.txt");
    s.run(&["ref", "set", "release/1", &next, "--expect", &base])
        .ok();
    let log = s.store.read(&["op", "log", "-n", "1"]).ok();
    let op = log["ops"][0]["id"].as_str().expect("an op id").to_owned();
    let text = format!(
        "version = 1\n\n[[signer]]\nwho = \"{}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
         [[target]]\nref = [\"release/*\"]\nland = \"lander\"\nintake = false\n",
        s.lander,
        public_key("lander")
    );
    s.write_file(&text);

    s.run(&["op", "undo", &op]).ok();
    let shown = s.store.show("release/1");
    assert_eq!(shown["id"], base.as_str());
    assert!(s.signer.calls().is_empty(), "no tool ran");
}

/// How many changeset objects the store at `path` holds: every object file read for its kind.
fn changeset_objects(path: &str) -> usize {
    let repo = LocalRepo::open(Utf8Path::new(path)).expect("open the store");
    let mut count = 0;
    for fanout in std::fs::read_dir(Path::new(path).join("objects")).expect("objects/") {
        let fanout = fanout.expect("an entry");
        let prefix = fanout.file_name().into_string().expect("a UTF-8 name");
        if prefix == "tmp" {
            continue;
        }
        for file in std::fs::read_dir(fanout.path()).expect("a fan-out dir") {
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

/// A land whose external id entry cannot be written after its frame warns and stays landed; the
/// next git export records the entry, so the commit maps to the signed changeset.
#[test]
fn the_entry_lost_after_the_frame_is_recorded_by_the_export() {
    use std::os::unix::fs::PermissionsExt;

    let s = Signed::new("lander");
    s.mark("lander", "\"main\"");
    let head = s.change("b.txt");

    // 1. The index's directory read-only while the land runs: its entry is lost.
    let index = Path::new(s.store.path()).join("meta/external_ids");
    std::fs::create_dir_all(&index).unwrap();
    let mode = |m| std::fs::set_permissions(&index, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    let landed = s.run(&["land", &head]);
    mode(0o755);
    let landed = landed.ok();
    let warnings = landed["warnings"].to_string();
    assert!(warnings.contains("external id entry"), "{landed}");
    let id = landed["landed"].as_str().unwrap();
    let oid = meta(&s.changeset(id), "git.oid").unwrap();
    let repo = LocalRepo::open(Utf8Path::new(s.store.path())).unwrap();
    let key = swarmops_git::GitOid::from_hex(oid.as_bytes()).unwrap();
    assert_eq!(
        repo.external_id("git", &key.0).unwrap(),
        None,
        "the entry was lost"
    );

    // 2. The export records it: the commit maps to the signed changeset.
    let git = swarmops_testkit::git::empty_repository();
    s.store
        .read(&["git", "export", git.dir.to_str().unwrap()])
        .ok();
    let entry = repo.external_id("git", &key.0).unwrap().expect("the entry");
    assert_eq!(entry.changeset, changeset_id(id));
}

/// A land signed with OpenPGP: the same land as above, with a stand-in for `gpg` (testkit's
/// `FakeGpg`) in place of the one for `ssh-keygen`.
mod openpgp {
    use std::path::Path;
    use std::process::Command;
    use std::thread;

    use camino::Utf8Path;
    use swarmops_core::Changeset;
    use swarmops_repo::LocalRepo;
    use swarmops_testkit::gpg::{BEGIN, FakeGpg, fingerprint};
    use swarmops_testkit::signer::public_key;

    use super::{Answer, changeset_id, changeset_objects, meta, reason, runs_reach, signature};
    use crate::support::{Store, agent};

    /// The variable that names the `gpg` the binary runs.
    const GPG_ENV: &str = "SWARMOPS_GPG";

    /// The variables the binary's `gpg` keeps, which the tests set so that they can be seen.
    const KEPT: [(&str, &str); 2] = [
        ("GNUPGHOME", "/nonexistent/gnupg"),
        ("HOME", "/nonexistent"),
    ];

    /// A store, a stand-in for `gpg` and the lander's key, every command run with the stand-in.
    struct Pgp {
        /// The store.
        store: Store,
        /// The stand-in.
        gpg: FakeGpg,
        /// Who lands.
        lander: String,
        /// The lander's key: its fingerprint.
        fpr: String,
    }

    impl Pgp {
        /// A fresh store whose commands run with the stand-in, `main` at one changeset; no
        /// signing file yet.
        fn new() -> Pgp {
            Pgp::with_tool(None)
        }

        /// The same, with `tool` as the program the binary is told to run, if given.
        fn with_tool(tool: Option<&str>) -> Pgp {
            let gpg = FakeGpg::new();
            let fpr = gpg.key("lander");
            let path = gpg.path();
            let tool = tool.unwrap_or_else(|| path.to_str().expect("a UTF-8 path"));
            let env = [(GPG_ENV, tool), KEPT[0], KEPT[1]];
            let store = Store::init().with_env(&env);
            let lander = agent(1);
            let base = store.commit(&lander, "a.txt", "a\n", None);
            store
                .run_as(&lander, &["ref", "set", "main", &base, "--create"], &[])
                .ok();
            Pgp {
                store,
                gpg,
                lander,
                fpr,
            }
        }

        /// Writes `signing.toml`: the lander's OpenPGP key `fpr`, and a target table for `main`.
        fn mark(&self, fpr: &str) {
            self.write_file(&self.signers(&[("openpgp", fpr)]));
        }

        /// A signing file whose `[[signer]]` tables are the lander's `keys` (format, key), in
        /// order, and whose target is `main`.
        fn signers(&self, keys: &[(&str, &str)]) -> String {
            let who = &self.lander;
            let tables: String = (keys.iter())
                .map(|(format, key)| {
                    format!(
                        "[[signer]]\nwho = \"{who}\"\nformat = \"{format}\"\nkey = \"{key}\"\n\n"
                    )
                })
                .collect::<Vec<String>>()
                .concat();
            format!("version = 1\n\n{tables}[[target]]\nref = [\"main\"]\nland = \"lander\"\n")
        }

        /// Writes `text` as `signing.toml`.
        fn write_file(&self, text: &str) {
            std::fs::write(Path::new(self.store.path()).join("signing.toml"), text)
                .expect("write signing.toml");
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

        /// Runs `args` as the lander.
        fn run(&self, args: &[&str]) -> crate::support::Run {
            self.store.run_as(&self.lander, args, &[])
        }

        /// The stored changeset `id`.
        fn changeset(&self, id: &str) -> Changeset {
            let repo = LocalRepo::open(Utf8Path::new(self.store.path())).expect("open the store");
            let stored = repo.changeset(changeset_id(id)).unwrap();
            stored.expect("the changeset").changeset
        }
    }

    /// A land onto a marked target with an OpenPGP lander runs `gpg` twice: it signs, and then
    /// checks what it gave, over the same bytes. The changeset carries the armor, the commit it
    /// exports to is the payload with the header, and `gpg` ran with the kept variables only.
    #[test]
    fn a_land_signed_with_gpg_is_checked_after_signing() {
        let p = Pgp::new();
        p.mark(&p.fpr);
        let head = p.change("b.txt");

        // 1. The land, signed and checked.
        let landed = p.run(&["land", &head]).ok();
        let id = landed["landed"].as_str().expect("the landed changeset");
        assert_eq!(p.main(), id);
        let calls = p.gpg.calls();
        assert_eq!(calls.len(), 2, "a sign, and a check of what it gave");
        let sign = ["--batch", "--no-tty", "-bsau", p.fpr.as_str()];
        assert_eq!(calls[0].args, sign);
        let check = [
            "--batch",
            "--no-tty",
            "--no-auto-key-locate",
            "--no-auto-key-retrieve",
            "--status-fd=1",
            "--verify",
        ];
        assert_eq!(calls[1].args[..6], check);
        assert_eq!(calls[1].args[7], "-");
        assert_eq!(calls[1].stdin, calls[0].stdin, "the bytes that were signed");
        for call in &calls {
            let mut names = call.env.clone();
            names.retain(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&name.as_str()));
            names.sort();
            assert_eq!(names, ["GNUPGHOME", "HOME"], "only the kept variables");
        }

        // 2. The changeset carries the armor the tool printed for those bytes.
        let cs = p.changeset(id);
        let armor = signature(&cs);
        assert!(armor.starts_with(BEGIN.as_bytes()), "{armor:?}");
        assert_eq!(armor, p.gpg.sign(&p.fpr, &calls[0].stdin));
        assert_eq!(meta(&cs, "lander").as_deref(), Some(p.lander.as_str()));
        let oid = meta(&cs, "git.oid").expect("git.oid");

        // 3. Exported, the commit is the payload with the header after the committer.
        let git = swarmops_testkit::git::empty_repository();
        let repo = git.dir.to_str().expect("a UTF-8 path");
        p.store.read(&["git", "export", repo]).ok();
        let shown = Command::new("git")
            .args(["-C", repo, "cat-file", "commit", &oid])
            .output()
            .expect("run git");
        assert!(shown.status.success(), "{shown:?}");
        let payload = String::from_utf8(calls[0].stdin.clone()).expect("a UTF-8 payload");
        let (head_lines, message) = payload.split_once("\n\n").expect("a commit's headers");
        let header: String = String::from_utf8(armor)
            .expect("a UTF-8 armor")
            .trim_end_matches('\n')
            .lines()
            .enumerate()
            .map(|(n, line)| match n {
                0 => format!("gpgsig {line}\n"),
                _ => format!(" {line}\n"),
            })
            .collect();
        let expected = format!("{head_lines}\n{header}\n{message}");
        assert_eq!(String::from_utf8(shown.stdout).unwrap(), expected);
    }

    /// A signature by a subkey of the listed primary key is the lander's: the check names the
    /// primary key last in its `VALIDSIG`.
    #[test]
    fn a_subkey_s_signature_is_the_listed_primary_key_s() {
        let p = Pgp::new();
        let primary = p.gpg.subkey("with-subkey");
        p.mark(&primary);
        let head = p.change("b.txt");
        let landed = p.run(&["land", &head]).ok();
        assert_eq!(p.main(), landed["landed"].as_str().unwrap());
        assert_eq!(p.gpg.calls()[0].args[3], primary);
    }

    /// A `gpg` that fails, prints no signature, prints one of another key or over other bytes, or
    /// whose check does not give `good` for the listed key (an expired key, a revoked one, one
    /// out of the keyring), moves nothing: `signing_failed`, the journal as it was, `main` where
    /// it was.
    #[test]
    fn a_gpg_that_fails_moves_nothing() {
        let p = Pgp::new();
        p.mark(&p.fpr);
        let head = p.change("b.txt");
        let main = p.main();
        let other = p.gpg.sign(&p.gpg.key("other"), b"payload");
        let wrong_bytes = p.gpg.sign(&p.fpr, b"not the payload");
        let nothing = b"-----BEGIN PGP SIGNATURE-----\n\nAAAA\n-----END PGP SIGNATURE-----\n";
        let answers: [Answer<'_>; 6] = [
            ("exit 1", &|f| {
                f.fail(1);
            }),
            ("no output", &|f| {
                f.print(b"");
            }),
            ("no armor", &|f| {
                f.print(b"not a signature\n");
            }),
            ("another key", &|f| {
                f.print(&other);
            }),
            ("other bytes", &|f| {
                f.print(&wrong_bytes);
            }),
            ("an armor that holds none", &|f| {
                f.print(nothing);
            }),
        ];
        for (what, queue) in answers {
            queue(&p.gpg);
            let journal = p.store.journal_len();
            let changesets = changeset_objects(p.store.path());
            let refused = p.run(&["land", &head]);
            let envelope = refused.err("E_POLICY_DENIED");
            assert_eq!(reason(&envelope), "signing_failed", "{what}: {refused}");
            assert_eq!(envelope["details"]["tool"], "gpg", "{what}");
            assert_eq!(
                changeset_objects(p.store.path()),
                changesets,
                "{what}: no L object"
            );
            assert_eq!(p.store.journal_len(), journal, "{what}: no frame");
            assert_eq!(p.main(), main, "{what}");
        }

        // The key in other states: the check does not say `good`.
        p.gpg.expire(&p.fpr);
        let expired = p.run(&["land", &head]);
        assert_eq!(reason(&expired.err("E_POLICY_DENIED")), "signing_failed");
        p.gpg.revoke(&p.fpr);
        let revoked = p.run(&["land", &head]);
        assert_eq!(reason(&revoked.err("E_POLICY_DENIED")), "signing_failed");
        p.gpg.forget(&p.fpr);
        let forgotten = p.run(&["land", &head]);
        assert_eq!(reason(&forgotten.err("E_POLICY_DENIED")), "signing_failed");
        assert_eq!(p.main(), main);
        p.store.assert_clean("after the refused lands");
    }

    /// A `gpg` that is not there is `signer_tool_missing`, naming it, before anything is written.
    #[test]
    fn a_missing_gpg_is_signer_tool_missing() {
        let p = Pgp::with_tool(Some("/nonexistent/bin/gpg"));
        p.mark(&p.fpr);
        let head = p.change("b.txt");
        let journal = p.store.journal_len();
        let refused = p.run(&["land", &head]);
        let envelope = refused.err("E_INVALID_ARG");
        assert_eq!(reason(&envelope), "signer_tool_missing", "{refused}");
        assert_eq!(envelope["details"]["tool"], "gpg");
        assert_eq!(p.store.journal_len(), journal);
    }

    /// The tool is the one of the lander's first listed key, in file order: an OpenPGP key first
    /// runs `gpg`; an ssh key first runs the ssh path, which here has no key configured, so no
    /// `gpg` runs.
    #[test]
    fn the_first_listed_key_chooses_the_tool() {
        let p = Pgp::new();
        let ssh = public_key("lander");

        // 1. OpenPGP first.
        p.write_file(&p.signers(&[("openpgp", p.fpr.as_str()), ("ssh", ssh.as_str())]));
        let head = p.change("b.txt");
        p.run(&["land", &head]).ok();
        assert_eq!(p.gpg.calls().len(), 2);

        // 2. ssh first: no key file is configured for it, and no `gpg` runs.
        p.write_file(&p.signers(&[("ssh", ssh.as_str()), ("openpgp", p.fpr.as_str())]));
        let next = p.change("c.txt");
        let refused = p.run(&["land", &next]);
        let envelope = refused.err("E_POLICY_DENIED");
        assert_eq!(reason(&envelope), "signing_key_unset", "{refused}");
        assert_eq!(p.gpg.calls().len(), 2, "no further run of gpg");
    }

    /// `gpg` is told the fingerprint the file lists, and no other: a keyring that holds more keys
    /// does not choose the signer.
    #[test]
    fn a_listed_key_is_the_one_gpg_is_told() {
        let p = Pgp::new();
        let listed = fingerprint("listed");
        p.gpg.key("listed");
        p.mark(&listed);
        let head = p.change("b.txt");
        p.run(&["land", &head]).ok();
        assert_eq!(p.gpg.calls()[0].args[3], listed);
        assert_ne!(listed, p.fpr);
    }

    /// The tool runs outside the writer lock: while a land's `gpg` is held, another process
    /// commits and moves a ref, and the land then lands on what it merged.
    #[test]
    fn the_gpg_runs_outside_the_writer_lock() {
        let p = Pgp::new();
        p.mark(&p.fpr);
        let head = p.change("b.txt");
        p.gpg.hold();
        let landed = thread::scope(|scope| {
            let land = scope.spawn(|| p.run(&["land", &head]));
            runs_reach(&p.gpg, 1);
            let other = p.store.commit(&p.lander, "c.txt", "c\n", None);
            let made = ["ref", "set", "work/x", &other, "--create"];
            p.run(&made).ok();
            p.gpg.release();
            land.join().unwrap()
        });
        let landed = landed.ok();
        assert_eq!(landed["attempts"], 1, "{landed}");
        assert_eq!(p.main(), landed["landed"].as_str().unwrap());
    }
}

#[cfg(feature = "test-hooks")]
mod recovery {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitStatus};
    use std::time::{Duration, Instant};

    use swarmops_testkit::child::{self, Child, SIGABRT, SIGKILL};

    use super::{SIGNING_KEY_ENV, SSH_KEYGEN_ENV, Signed};
    use crate::support::swarmops;

    /// Exercise interruption before and during startup, including the case where the land wins.
    #[test]
    fn signed_kill_replay() {
        retry([0, 2, 10], SIGKILL, |command, cut| {
            let mut child = Child::spawn(command);
            child
                .finish(Instant::now() + Duration::from_millis(cut))
                .0
                .status
        });
    }

    /// The first filesystem calls include cuts before the signing tool can run.
    #[test]
    fn signed_crash_replay() {
        retry([1, 3, 7], SIGABRT, |command, cut| {
            command.env("SWARMOPS_TEST_CRASH_AT", cut.to_string());
            child::run(command).status
        });
    }

    /// After each cut the same key must give one signed change, even on a second retry.
    fn retry(cuts: [u64; 3], signal: i32, interrupt: impl Fn(&mut Command, u64) -> ExitStatus) {
        let mut interrupted = false;
        for cut in cuts {
            let s = Signed::new("lander");
            s.mark("lander", "\"main\"");
            let head = s.change("b.txt");
            let args = ["land", &head, "--key", "m42-signed-recovery"];
            let tool = s.signer.path();
            let key = s.signer.key("lander");
            let env = [
                (SSH_KEYGEN_ENV, tool.to_str().unwrap()),
                (SIGNING_KEY_ENV, key.to_str().unwrap()),
            ];
            let mut command = swarmops(&s.store.args(&s.lander, &args), &env);
            let exit = interrupt(&mut command, cut);
            assert!(
                exit.success() || exit.signal() == Some(signal),
                "cut {cut}: {exit}"
            );
            interrupted |= exit.signal() == Some(signal);
            let first = s.run(&args).ok();
            let again = s.run(&args).ok();
            assert_eq!(again["status"], "replayed");
            assert_eq!(again["landed"], first["landed"]);
            assert_eq!(s.main(), first["landed"].as_str().unwrap());
            let log = s.store.read(&["log"]).ok();
            assert_eq!(log["entries"].as_array().unwrap().len(), 2);
            let shown = s.store.read(&["show", "main", "--signed"]).ok();
            assert_eq!(shown["signed"]["status"], "good");
            s.store.assert_clean("after signed replay");
        }
        assert!(interrupted, "no interruption observed");
    }
}
