//! What a child inherits of this process's signals, for the Rattle build alone: Rattle's
//! `std::signal` blocks the signals a program subscribes to, which the standard library Cargo
//! builds with has no way to do, so `behaviour.rs` cannot hold it. A child blocks none of them.

use std::signal::{Signal, Signals};

use swarmops_process::{Command, ExitStatusExt};

#[test]
fn a_child_blocks_no_signal_this_process_blocks() {
    let subscribed = Signals::new(&[Signal::Terminate]);
    assert!(subscribed.is_ok(), "the subscription failed");
    // With `SIGTERM` blocked, as it is here, the shell would go on and exit with 3.
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg("kill -TERM $$; exit 3")
        .status()
        .unwrap();
    assert_eq!((status.signal(), status.code()), (Some(15), None));
}
