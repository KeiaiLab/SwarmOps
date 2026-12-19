//! What SwarmOps' tests rely on of `assert_cmd`'s command, seen from outside it: the child's
//! arguments and environment, the bytes it is given to read, all it writes, how it ends, and the
//! deadline that kills it. The file names `assert_cmd` alone (and `swarmops_process` for the
//! signal of a status), so it is a test crate of the Rattle build, where that name is the shim
//! (`rattle/shims/assert_cmd`), and of Cargo, where it is the crate itself: both have to pass
//! it. It starts only programs every Unix has.
#![cfg(unix)]

use std::ffi::OsString;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

use assert_cmd::Command;
use swarmops_process::ExitStatusExt;

/// More bytes than a pipe holds, so that a child blocks unless its pipes are read while it is
/// written to.
const LARGE: usize = 300_000;

/// A deadline no test here reaches.
const LONG: Duration = Duration::from_secs(120);

/// The shell, running `script`.
fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

/// `LARGE` bytes that are not all the same.
fn large() -> Vec<u8> {
    (0..LARGE)
        .map(|at| b"0123456789abcdef\n"[at % 17])
        .collect()
}

#[test]
fn a_command_gives_its_arguments_in_order() {
    let mut command = shell("printf '%s|' \"$@\"");
    command
        .args(["name", "one"])
        .args(vec![String::from("two words"), String::new()]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "one|two words||");
    assert_eq!(output.stderr, b"");
}

#[test]
fn the_exit_code_is_the_childs() {
    for code in [0, 1, 2, 6, 255] {
        let output = shell(&format!("exit {code}")).output().unwrap();
        assert_eq!(output.status.code(), Some(code));
        assert_eq!(output.status.success(), code == 0);
        assert_eq!(output.status.signal(), None);
    }
}

#[test]
fn the_two_streams_are_kept_apart_and_whole() {
    let output = shell("echo out; echo err >&2; echo more; echo again >&2")
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"out\nmore\n");
    assert_eq!(output.stderr, b"err\nagain\n");
}

#[test]
fn the_environment_is_this_process_with_the_commands_changes() {
    let mut command = shell(
        "printf '%s,%s,%s,%s,%s' \"${A-unset}\" \"${B-unset}\" \"${C-unset}\" \
         \"${D-unset}\" \"${PATH:+path}\"",
    );
    command
        .env("A", "1")
        .env("D", "dropped")
        .envs([("B", "2"), ("C", "3")])
        .env_remove("D")
        .envs(vec![(String::from("C"), String::from("three"))]);
    let output = command.output().unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "1,2,three,unset,path"
    );

    // A shell gives itself a `PATH` if it has none, so `env` is asked.
    let listed =
        |command: &mut Command| String::from_utf8(command.output().unwrap().stdout).unwrap();
    let mut with = Command::new("/usr/bin/env");
    assert!(
        listed(&mut with)
            .lines()
            .any(|line| line.starts_with("PATH="))
    );
    with.env_remove("PATH");
    assert!(
        !listed(&mut with)
            .lines()
            .any(|line| line.starts_with("PATH="))
    );
}

#[test]
fn the_child_reads_what_it_was_given_and_then_the_end() {
    let mut command = Command::new("cat");
    command.write_stdin("a line\nand half");
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"a line\nand half");

    // Bytes, a string or a vector: the last one given is what the child reads.
    command.write_stdin(vec![0, 159, 255]);
    assert_eq!(command.output().unwrap().stdout, [0, 159, 255]);
    command.write_stdin(String::from("text")).timeout(LONG);
    assert_eq!(command.output().unwrap().stdout, b"text");
}

#[test]
fn a_child_given_nothing_reads_the_end_at_once() {
    let output = Command::new("cat").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"");

    // With a deadline too, whether it was given no bytes or nothing.
    let started = Instant::now();
    let mut empty = Command::new("cat");
    empty.write_stdin("").timeout(LONG);
    assert_eq!(empty.output().unwrap().status.code(), Some(0));
    let mut nothing = Command::new("cat");
    nothing.timeout(LONG);
    assert_eq!(nothing.output().unwrap().status.code(), Some(0));
    assert!(started.elapsed() < LONG / 2);
}

#[test]
fn more_than_a_pipe_holds_goes_in_and_comes_out() {
    let input = large();
    let mut both = shell("tee /dev/stderr");
    both.write_stdin(input.clone()).timeout(LONG);
    let output = both.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, input);
    assert_eq!(output.stderr, input);
}

#[test]
fn a_child_that_does_not_read_its_input_still_ends() {
    let mut command = shell("echo done; exit 3");
    command.write_stdin(large()).timeout(LONG);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"done\n");
}

#[test]
fn a_child_past_its_deadline_is_killed_and_reaped() {
    let mut command = shell("echo started; exec sleep 100");
    command.timeout(Duration::from_millis(300));
    let started = Instant::now();
    let output = command.output().unwrap();
    let took = started.elapsed();
    assert_eq!(output.status.code(), None);
    assert_eq!(output.status.signal(), Some(9));
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"started\n");
    // The crate's own clock may end the wait a moment before 300 ms by this one's count
    // (299.5 ms was seen), so the lower bound only says the child was not killed at once.
    assert!(
        Duration::from_millis(250) <= took && took < Duration::from_secs(60),
        "{took:?}"
    );
}

#[test]
fn a_child_within_its_deadline_ends_as_it_would() {
    let mut command = shell("echo quick; exit 4");
    command.timeout(LONG);
    let started = Instant::now();
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(output.stdout, b"quick\n");
    assert!(started.elapsed() < LONG / 2);
}

#[test]
fn a_command_runs_again_with_the_same_settings() {
    let mut command = shell("cat; printf '%s' \"$WORD\"");
    command.env("WORD", "!").write_stdin("again").timeout(LONG);
    for _ in 0..3 {
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(output.stdout, b"again!");
    }
}

/// A command built as `crates/swarmops-cli/tests/cli.rs` builds the one it runs the binary
/// with: variables of this process removed by their names, an array of variables set, one
/// more, and a deadline.
fn isolated(program: &str) -> Command {
    let removed = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| name.to_string_lossy().starts_with("PATH"));
    let isolation: [(&'static str, OsString); 2] = [
        (
            "ISOLATED_FILE",
            std::env::temp_dir().join("nowhere").into_os_string(),
        ),
        ("ISOLATED_OFF", OsString::from("0")),
    ];
    let mut command = Command::new(program);
    for var in removed {
        command.env_remove(var);
    }
    command.envs(isolation);
    command.env("ISOLATED_CHECK", "1");
    command.timeout(LONG);
    command
}

/// Runs the command as that file's `run_raw` does, with the same kinds of arguments.
fn run_raw(env: &[(&str, &str)], args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    let mut command = isolated("/bin/sh");
    command.args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    if let Some(stdin) = stdin {
        command.write_stdin(stdin);
    }
    let output = command.output().expect("run the shell");
    let exit = output.status.code().unwrap_or_else(|| {
        panic!(
            "ended {} (past its {LONG:?} deadline, so killed, or by a signal)",
            output.status
        )
    });
    (
        exit,
        String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    )
}

#[test]
fn the_calls_of_the_clis_tests_run_a_command() {
    let script = "cat; echo \"$ISOLATED_OFF$ISOLATED_CHECK$MORE\" >&2; exit \"$1\"";
    let ran = run_raw(&[("MORE", "+")], &["-c", script, "sh", "6"], Some("typed"));
    assert_eq!(ran, (6, String::from("typed"), String::from("01+\n")));
    let ran = run_raw(&[], &["-c", "echo \"${ISOLATED_FILE##*/}\""], None);
    assert_eq!(ran, (0, String::from("nowhere\n"), String::new()));

    // The chain that runs it at once, over an array and over a slice.
    let flag = "-c";
    let output = isolated("/bin/sh").args([flag, "exit 2"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let line: &[&str] = &["-c", "echo line"];
    let output = isolated("/bin/sh").args(line).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{line:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "line\n");
}

#[test]
fn a_program_that_is_not_there_is_an_error() {
    let error = Command::new("/no/such/program-of-assert-cmd")
        .output()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn a_status_shows_how_the_child_ended() {
    let exited = shell("exit 6").output().unwrap().status;
    assert_eq!(exited.to_string(), "exit status: 6");
    let mut killed = shell("exec sleep 100");
    killed.timeout(Duration::from_millis(50));
    assert_eq!(
        killed.output().unwrap().status.to_string(),
        "signal: 9 (SIGKILL)"
    );
}
