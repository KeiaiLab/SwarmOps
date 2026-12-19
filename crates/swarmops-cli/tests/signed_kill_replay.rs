//! Verify keyed signed land recovery through the real binary and a temporary signing tool.
use crate::support::{Store, agent, swarmops};
use swarmops_process::ExitStatusExt;
use swarmops_testkit::signer::{FakeSigner, public_key};

/// Apply one interruption to a child and collect its exit status.
fn interrupt(command: &mut swarmops_process::Command, cut: u64) -> swarmops_process::ExitStatus {
    let mut child = command.spawn().expect("failed to spawn command");
    std::thread::sleep(std::time::Duration::from_millis(cut));
    let _ = child.kill();
    child.wait().expect("failed to wait on child")
}

/// Retry the interrupted land twice and verify the store, signature and unique log entry.
#[test]
fn signed_land_survives_interruption() {
    let mut interrupted = false;
    for cut in [0, 2, 10] {
        let signer = FakeSigner::new();
        let key = signer.key("lander");
        let tool = signer.path();
        let env = [
            ("SWARMOPS_SSH_KEYGEN", tool.to_str().unwrap()),
            ("SWARMOPS_SIGNING_KEY", key.to_str().unwrap()),
        ];
        let store = Store::init().with_env(&env);
        let who = agent(1);
        let base = store.commit(&who, "a.txt", "base\n", None);
        store
            .run_as(&who, &["ref", "set", "main", &base, "--create"], &[])
            .ok();
        let text = format!(
            "version = 1\n[[signer]]\nwho = \"{who}\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
             [[target]]\nref = [\"main\"]\nland = \"lander\"\n",
            public_key("lander")
        );
        std::fs::write(
            std::path::Path::new(store.path()).join("signing.toml"),
            text,
        )
        .unwrap();
        let head = store.commit(&who, "b.txt", "change\n", Some(&base));
        let args = ["land", &head, "--key", "m42-signed-recovery"];
        let mut command = swarmops(&store.args(&who, &args), &env);
        let exit = interrupt(&mut command, cut);
        interrupted |= exit.signal() == Some(9);
        let first = store.run_as(&who, &args, &[]).ok();
        let again = store.run_as(&who, &args, &[]).ok();
        assert_eq!(again["status"], "replayed");
        assert_eq!(again["landed"], first["landed"]);
        let log = store.read(&["log"]).ok();
        assert_eq!(log["entries"].as_array().unwrap().len(), 2);
        let shown = store.read(&["show", "main", "--signed"]).ok();
        assert_eq!(shown["signed"]["status"], "good");
        store.assert_clean("after signed replay");
    }
    assert!(interrupted, "no interruption observed");
}
