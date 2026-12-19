//! A signed land against the host's real tools (M42-3): a key made by the host's `ssh-keygen` in
//! the test's directory, a land signed with it, the export, and git's own `verify-commit`
//! accepting the commit; and the same with a key the host's `gpg` made in a keyring of the test's
//! own. `just check` needs `ssh-keygen`, as it needs git: without it the ssh test fails, naming
//! the program.
//!
//! The `gpg` test runs only with `SWARMOPS_HOST_GPG=1` (the repository rules: a test that needs a
//! tool the check image may lack runs only then); without it the test says so and passes. With it,
//! a host with no `gpg` on `PATH` fails the test, naming the program. It needs GnuPG 2.2 or later
//! (`--quick-generate-key`, `--pinentry-mode loopback`); it makes its keyring in a temporary
//! directory and stops the agent it started. Run it with
//! `SWARMOPS_HOST_GPG=1 cargo nextest run -p swarmops-cli signed_interop`. No network.

use std::fs;
use std::path::{Path, PathBuf};

use swarmops_process::Command;

use crate::support::{Store, agent};

/// The first `ssh-keygen` on `PATH`; the test fails, naming it, when there is none.
fn ssh_keygen() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("ssh-keygen"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("ssh-keygen is not on PATH: this test needs OpenSSH's client"))
}

/// Set to `1`, the `gpg` test runs against the host's `gpg`.
const GPG_ENABLE_ENV: &str = "SWARMOPS_HOST_GPG";

/// The first `gpg` on `PATH`; the test fails, naming it, when there is none.
fn gpg() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("gpg"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("gpg is not on PATH: this test needs GnuPG"))
}

/// A keyring of the test's own, which stops the agent `gpg` started for it when it is dropped.
struct Keyring {
    /// The directory, short and private: the agent's socket lives in it.
    dir: tempfile::TempDir,
    /// The program.
    gpg: PathBuf,
}

impl Keyring {
    /// An empty keyring.
    fn new() -> Keyring {
        let dir = tempfile::Builder::new()
            .prefix("so-gpg")
            .tempdir()
            .expect("a directory for a keyring");
        Keyring { dir, gpg: gpg() }
    }

    /// The directory's path.
    fn home(&self) -> &str {
        self.dir.path().to_str().expect("a UTF-8 path")
    }

    /// Runs `gpg` on this keyring with `args`, which must succeed; its stdout.
    fn run(&self, args: &[&str]) -> String {
        let mut all = vec!["--homedir", self.home(), "--batch"];
        all.extend_from_slice(args);
        ran(&self.gpg, &all)
    }
}

impl Drop for Keyring {
    fn drop(&mut self) {
        // The agent of this keyring goes with it, if `gpgconf` is beside `gpg`.
        let conf = self.gpg.with_file_name("gpgconf");
        if conf.is_file() {
            let _ = Command::new(conf)
                .args(["--homedir", self.home(), "--kill", "gpg-agent"])
                .output();
        }
    }
}

/// Runs `program` with `args`, which must succeed; its stdout.
fn ran(program: &Path, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .output()
        .expect("run a tool");
    assert!(
        output.status.success(),
        "{} {args:?}: {output:?}",
        program.display()
    );
    String::from_utf8(output.stdout).expect("UTF-8 output")
}

/// A land signed with a key the host's `ssh-keygen` made exports to a commit that git verifies
/// with an allowed-signers file naming that key.
#[test]
fn a_land_signed_by_the_host_s_ssh_keygen_verifies_with_git() {
    // 1. The key, made in the test's directory, with no passphrase.
    let keygen = ssh_keygen();
    let store = Store::init();
    let key = store.tmp().join("id_ed25519");
    let key_text = key.to_str().unwrap();
    ran(
        &keygen,
        &[
            "-q", "-t", "ed25519", "-N", "", "-C", "interop", "-f", key_text,
        ],
    );
    let public = fs::read_to_string(key.with_extension("pub")).expect("the public half");
    let mut parts = public.split_whitespace();
    let public = format!("{} {}", parts.next().unwrap(), parts.next().unwrap());

    // 2. The land, signed through the host's tool.
    let lander = agent(1);
    let base = store.commit(&lander, "a.txt", "a\n", None);
    store
        .run_as(&lander, &["ref", "set", "main", &base, "--create"], &[])
        .ok();
    let head = store.commit(&lander, "b.txt", "b\n", Some(&base));
    let signing = format!(
        "version = 1\n\n[[signer]]\nwho = \"{lander}\"\nformat = \"ssh\"\nkey = \"{public}\"\n\n\
         [[target]]\nref = [\"main\"]\nland = \"lander\"\n"
    );
    fs::write(Path::new(store.path()).join("signing.toml"), signing).unwrap();
    let env = [
        ("SWARMOPS_SSH_KEYGEN", keygen.to_str().unwrap()),
        ("SWARMOPS_SIGNING_KEY", key_text),
    ];
    store.run_as(&lander, &["land", &head], &env).ok();

    // 3. Exported, and verified by git.
    let git = swarmops_testkit::git::empty_repository();
    let repo = git.dir.to_str().unwrap();
    store.read(&["git", "export", repo]).ok();
    let allowed = store.tmp().join("allowed_signers");
    fs::write(&allowed, format!("interop namespaces=\"git\" {public}\n")).unwrap();
    let config = format!("gpg.ssh.allowedSignersFile={}", allowed.display());
    let program = format!("gpg.ssh.program={}", keygen.display());
    let verify = Command::new("git")
        .args([
            "-C",
            repo,
            "-c",
            "gpg.format=ssh",
            "-c",
            &config,
            "-c",
            &program,
        ])
        .args(["verify-commit", "refs/heads/main"])
        .output()
        .expect("run git");
    assert!(verify.status.success(), "git verify-commit: {verify:?}");
}

/// A land signed with a key the host's `gpg` made in a keyring of the test's own exports to a
/// commit that git verifies with that keyring, and `show --signed` reads `good` for it through
/// the same `gpg`; a keyring that does not hold the key reads `unknown_key`.
#[test]
fn a_land_signed_by_the_host_s_gpg_verifies_with_git() {
    if std::env::var_os(GPG_ENABLE_ENV).is_none_or(|value| value != "1") {
        eprintln!("skipped: {GPG_ENABLE_ENV}=1 runs the test against the host's gpg");
        return;
    }

    // 1. The key, made in a keyring of the test's own, with no passphrase.
    let keyring = Keyring::new();
    keyring.run(&[
        "--pinentry-mode",
        "loopback",
        "--passphrase",
        "",
        "--quick-generate-key",
        "interop <interop@example.test>",
        "ed25519",
        "sign",
        "never",
    ]);
    let listing = keyring.run(&["--with-colons", "--list-keys"]);
    let fingerprint = listing
        .lines()
        .find_map(|line| line.strip_prefix("fpr:::::::::"))
        .and_then(|rest| rest.split(':').next())
        .expect("the key's fingerprint")
        .to_ascii_lowercase();

    // 2. The land, signed through the host's tool and the test's keyring.
    let store = Store::init();
    let lander = agent(1);
    let base = store.commit(&lander, "a.txt", "a\n", None);
    store
        .run_as(&lander, &["ref", "set", "main", &base, "--create"], &[])
        .ok();
    let head = store.commit(&lander, "b.txt", "b\n", Some(&base));
    let signing = format!(
        "version = 1\n\n[[signer]]\nwho = \"{lander}\"\nformat = \"openpgp\"\nkey = \"{fingerprint}\"\n\n\
         [[target]]\nref = [\"main\"]\nland = \"lander\"\n"
    );
    fs::write(Path::new(store.path()).join("signing.toml"), signing).unwrap();
    let env = [
        ("SWARMOPS_GPG", keyring.gpg.to_str().unwrap()),
        ("GNUPGHOME", keyring.home()),
        ("HOME", keyring.home()),
    ];
    let result = store.run_as(&lander, &["land", &head], &env).ok();

    // 3. Exported, and verified by git with the same keyring.
    let git = swarmops_testkit::git::empty_repository();
    let repo = git.dir.to_str().unwrap();
    store.read(&["git", "export", repo]).ok();
    let program = format!("gpg.program={}", keyring.gpg.display());
    let verify = Command::new("git")
        .args(["-C", repo, "-c", &program])
        .args(["verify-commit", "refs/heads/main"])
        .env("GNUPGHOME", keyring.home())
        .output()
        .expect("run git");
    assert!(verify.status.success(), "git verify-commit: {verify:?}");

    // 4. Read back through the same tool: good for the listed key; with an empty keyring, the
    // key is not one the host knows.
    let id = result["landed"].as_str().expect("the land");
    let shown = store.run_as(&lander, &["show", id, "--signed"], &env).ok();
    let signed = &shown["signed"];
    assert_eq!(signed["status"], "good", "{shown}");
    assert_eq!(signed["format"], "openpgp");
    assert_eq!(signed["key"], fingerprint.as_str());
    let empty = Keyring::new();
    let env = [
        ("SWARMOPS_GPG", empty.gpg.to_str().unwrap()),
        ("GNUPGHOME", empty.home()),
        ("HOME", empty.home()),
    ];
    let shown = store.run_as(&lander, &["show", id, "--signed"], &env).ok();
    assert_eq!(shown["signed"]["status"], "unknown_key", "{shown}");
}
