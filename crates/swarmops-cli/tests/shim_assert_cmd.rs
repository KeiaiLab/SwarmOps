//! The assert_cmd shim of the Rattle build (`rattle/shims/assert_cmd`) against the `assert_cmd`
//! crate it stands in for there: the same status, output and error output for every command
//! tried, with input and without, within a deadline and past it. The shim's own tests
//! (`rattle/shims/assert_cmd/tests`) run here over the crate, as the Rattle build runs them over
//! the shim.
#![cfg(unix)]

#[path = "../../../rattle/shims/assert_cmd/src/lib.rs"]
mod mine;

#[path = "../../../rattle/shims/assert_cmd/tests/behaviour.rs"]
mod behaviour;

use std::io;
use std::time::{Duration, Instant};

use swarmops_process::{ExitStatusExt, Output};

/// A deadline no command here reaches unless it is meant to.
const LONG: Duration = Duration::from_secs(120);

/// One command to run through both.
#[derive(Clone, Default)]
struct Case {
    /// The program.
    program: &'static str,
    /// Its arguments.
    args: Vec<&'static str>,
    /// Variables to set one at a time.
    env: Vec<(&'static str, &'static str)>,
    /// Variables to set together.
    envs: Vec<(&'static str, &'static str)>,
    /// Variables to remove.
    env_remove: Vec<&'static str>,
    /// What the child reads, if anything is given.
    stdin: Option<Vec<u8>>,
    /// The deadline, if it has one.
    timeout: Option<Duration>,
}

/// The shell running `script`.
fn shell(script: &'static str) -> Case {
    Case {
        program: "/bin/sh",
        args: vec!["-c", script],
        ..Case::default()
    }
}

/// Applies a case to a command of either kind, which have the same calls and no trait for them.
macro_rules! built {
    ($command:path, $case:expr) => {{
        let case: &Case = $case;
        let mut command = <$command>::new(case.program);
        command.args(&case.args);
        for (key, value) in &case.env {
            command.env(key, value);
        }
        command.envs(case.envs.iter().copied());
        for key in &case.env_remove {
            command.env_remove(key);
        }
        if let Some(stdin) = &case.stdin {
            command.write_stdin(stdin.clone());
        }
        if let Some(timeout) = case.timeout {
            command.timeout(timeout);
        }
        command
    }};
}

/// What matters of a run: the exit code, the signal, and the two outputs.
type Seen = (Option<i32>, Option<i32>, Vec<u8>, Vec<u8>);

/// What a run gave, or the kind of its error.
fn seen(output: io::Result<Output>) -> Result<Seen, io::ErrorKind> {
    output
        .map(|output| {
            (
                output.status.code(),
                output.status.signal(),
                output.stdout,
                output.stderr,
            )
        })
        .map_err(|error| error.kind())
}

/// Runs `case` through the crate and through the shim, holds one to the other, and gives what
/// both saw.
fn both(case: &Case) -> Result<Seen, io::ErrorKind> {
    let theirs = seen(built!(assert_cmd::Command, case).output());
    let ours = seen(built!(mine::Command, case).output());
    assert_eq!(ours, theirs, "{} {:?}", case.program, case.args);
    ours
}

/// More bytes than a pipe holds.
fn large() -> Vec<u8> {
    (0..300_000_usize)
        .map(|at| b"0123456789abcdef\n"[at % 17])
        .collect()
}

#[test]
fn the_shim_runs_a_command_as_the_crate_does() {
    let with_input = |script, stdin: &[u8]| Case {
        stdin: Some(stdin.to_vec()),
        ..shell(script)
    };
    let cases = [
        shell("exit 0"),
        shell("exit 3"),
        shell("echo out; echo err >&2; exit 1"),
        shell("kill -TERM $$"),
        shell("kill -KILL $$"),
        Case {
            args: vec![
                "-c",
                "printf '%s|' \"$0\" \"$@\"",
                "zero",
                "one",
                "",
                "two words",
            ],
            ..shell("")
        },
        Case {
            env: vec![("A", "1"), ("B", "set and removed"), ("A", "again")],
            envs: vec![("C", "3"), ("D", "4")],
            env_remove: vec!["B", "D", "HOME"],
            ..shell("echo \"${A-no}${B-no}${C-no}${D-no}${HOME-no}\"")
        },
        Case {
            program: "cat",
            ..Case::default()
        },
        with_input("cat", b"some input\nwithout an end"),
        with_input("cat", &[0, 255, 10, 13]),
        with_input("cat", b""),
        with_input("tee /dev/stderr", &large()),
        with_input("exit 5", &large()),
        with_input("head -c 10; exit 2", &large()),
        with_input("cat >/dev/null; head -c 200000 /dev/zero", b"in"),
        Case {
            program: "/no/such/program-of-assert-cmd",
            ..Case::default()
        },
        Case {
            program: "no-such-program-of-assert-cmd",
            ..Case::default()
        },
    ];
    for case in &cases {
        both(case).ok();
        let with_deadline = Case {
            timeout: Some(LONG),
            ..case.clone()
        };
        both(&with_deadline).ok();
    }
}

#[test]
fn the_shim_kills_at_the_deadline_as_the_crate_does() {
    // 1. A child that outlives its deadline is killed, with what it wrote kept.
    let slow = Case {
        timeout: Some(Duration::from_millis(250)),
        ..shell("echo started; echo too >&2; exec sleep 100")
    };
    let killed = (None, Some(9), b"started\n".to_vec(), b"too\n".to_vec());
    assert_eq!(both(&slow), Ok(killed));

    // 2. A child that is given nothing reads the end of its input at once, deadline or not.
    let reader = Case {
        program: "cat",
        timeout: Some(LONG),
        ..Case::default()
    };
    let started = Instant::now();
    assert_eq!(both(&reader), Ok((Some(0), None, Vec::new(), Vec::new())));
    assert!(started.elapsed() < LONG / 2);

    // 3. The deadline counts from the end of the writing, and a child that ends before it is
    //    not killed.
    let quick = Case {
        timeout: Some(LONG),
        stdin: Some(large()),
        ..shell("cat >/dev/null; sleep 0.3; echo done")
    };
    assert_eq!(
        both(&quick),
        Ok((Some(0), None, b"done\n".to_vec(), Vec::new()))
    );
}
