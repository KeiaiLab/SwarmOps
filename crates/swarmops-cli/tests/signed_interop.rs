//! A signed land against the host's real tools (M42-3): a key made by the host's `ssh-keygen` in
//! the test's directory, a land signed with it, the export, and git's own `verify-commit`
//! accepting the commit. `just check` needs `ssh-keygen`, as it needs git: without it the test
//! fails, naming the program.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::support::{Store, agent};

/// The first `ssh-keygen` on `PATH`; the test fails, naming it, when there is none.
fn ssh_keygen() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("ssh-keygen"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("ssh-keygen is not on PATH: this test needs OpenSSH's client"))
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
