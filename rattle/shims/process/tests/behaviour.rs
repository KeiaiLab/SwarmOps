//! What SwarmOps relies on of a child process, seen from outside: exit codes and signals, the
//! three standard streams, the environment, the directory and the search for a program. The
//! file names `swarmops_process` alone, so it is a test crate of the Rattle build, where that
//! name is the shim (`rattle/shims/process`), and of Cargo, where it is the standard library's
//! own types: both have to pass it. It starts only programs every Unix has.
#![cfg(unix)]

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use swarmops_process::{
    Child, ChildStdout, Command, CommandExt, ExitStatus, ExitStatusExt, Output, Stdio,
};

/// More bytes than a pipe holds, so that a child blocks unless its pipe is read.
const LARGE: usize = 300_000;

/// A directory of one test's own, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    /// A new, empty directory for the test `name`.
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("process-behaviour-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        // A temporary directory may be reached through a link, which a child never reports.
        Self(dir.canonicalize().unwrap())
    }

    /// The path of `name` in the directory.
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The shell, running `script`.
fn sh(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(script);
    command
}

/// The text a child wrote.
fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// The environment a child of `command` sees, a variable a line, as `env` prints it.
fn seen_environment(command: &mut Command) -> Vec<String> {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    text(&output.stdout).lines().map(str::to_owned).collect()
}

/// Ends `child` and takes it from the process table.
fn reap(child: &mut Child) -> ExitStatus {
    child.kill().unwrap();
    child.wait().unwrap()
}

#[test]
fn an_exit_code_is_the_childs() {
    let status = sh("exit 7").status().unwrap();
    assert_eq!(status.code(), Some(7));
    assert!(!status.success());
    assert_eq!(status.signal(), None);
    assert!(!status.core_dumped());

    let status = Command::new("/usr/bin/true").status().unwrap();
    assert!(status.success());
    assert_eq!(status.code(), Some(0));
    assert_eq!(status, ExitStatus::from_raw(0));
    assert_eq!(status, ExitStatus::default());

    let status = Command::new("/usr/bin/false").status().unwrap();
    assert_eq!(status.code(), Some(1));
    assert_eq!(status.into_raw(), 1 << 8);
}

#[test]
fn a_signal_that_ends_the_child_is_reported() {
    for (name, number) in [("TERM", 15), ("KILL", 9), ("HUP", 1)] {
        let status = sh(&format!("kill -{name} $$")).status().unwrap();
        assert_eq!(status.signal(), Some(number), "{name}");
        assert_eq!(status.code(), None, "{name}");
        assert!(!status.success(), "{name}");
        assert_eq!(status.stopped_signal(), None, "{name}");
        assert!(!status.continued(), "{name}");
    }
}

#[test]
fn a_status_reads_a_raw_wait_status() {
    let exited = ExitStatus::from_raw(3 << 8);
    assert_eq!((exited.code(), exited.signal()), (Some(3), None));
    assert_eq!(exited.to_string(), "exit status: 3");
    assert_eq!(format!("{exited:?}"), "ExitStatus(unix_wait_status(768))");

    let killed = ExitStatus::from_raw(9);
    assert_eq!((killed.code(), killed.signal()), (None, Some(9)));
    assert!(!killed.core_dumped());
    assert_eq!(killed.to_string(), "signal: 9 (SIGKILL)");

    let dumped = ExitStatus::from_raw(6 | 0x80);
    assert_eq!(dumped.signal(), Some(6));
    assert!(dumped.core_dumped());
    assert_eq!(dumped.to_string(), "signal: 6 (SIGABRT) (core dumped)");

    let stopped = ExitStatus::from_raw((5 << 8) | 0x7f);
    assert_eq!((stopped.code(), stopped.signal()), (None, None));
    assert_eq!(stopped.stopped_signal(), Some(5));

    let copy = exited;
    assert_eq!(copy, exited);
    assert_ne!(exited, killed);
}

#[test]
fn what_is_written_to_stdin_comes_back_from_cat() {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(child.stderr.is_none());
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"one\ntwo\n").unwrap();
    stdin.flush().unwrap();
    drop(stdin);
    let mut back = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut back)
        .unwrap();
    assert_eq!(back, "one\ntwo\n");
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_large_stream_passes_through_a_child_while_it_is_read() {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let sent: Vec<u8> = (0..LARGE * 3)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    let copy = sent.clone();
    let writer = std::thread::spawn(move || stdin.write_all(&copy));
    let output = child.wait_with_output().unwrap();
    assert!(writer.join().is_ok_and(|wrote| wrote.is_ok()));
    assert!(output.status.success());
    assert!(output.stdout == sent);
    assert_eq!(output.stderr, b"");
}

#[test]
fn output_reads_both_pipes_at_once() {
    for script in [
        "head -c 300000 /dev/zero; head -c 300000 /dev/zero >&2",
        "head -c 300000 /dev/zero >&2; head -c 300000 /dev/zero",
    ] {
        let output = sh(script).output().unwrap();
        assert!(output.status.success(), "{script}");
        assert_eq!(output.stdout.len(), LARGE, "{script}");
        assert_eq!(output.stderr.len(), LARGE, "{script}");
    }
    let output = sh("echo out; echo err >&2; exit 3").output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(text(&output.stdout), "out\n");
    assert_eq!(text(&output.stderr), "err\n");
}

#[test]
fn output_gives_the_child_no_input_unless_told() {
    // `cat` would wait for this process's own input if it had it.
    let output = Command::new("/bin/cat").output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");

    let input = Scratch::new("input");
    fs::write(input.path("in"), "from a file").unwrap();
    let output = Command::new("/bin/cat")
        .stdin(File::open(input.path("in")).unwrap())
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "from a file");
}

#[test]
fn an_output_is_a_plain_record() {
    let output = Output {
        status: ExitStatus::from_raw(2 << 8),
        stdout: b"out".to_vec(),
        stderr: vec![0xff],
    };
    let copy = output.clone();
    assert_eq!(copy, output);
    assert_eq!(copy.status.code(), Some(2));
    let shown = format!("{output:?}");
    assert!(shown.contains("stdout: \"out\""), "{shown}");
    assert!(shown.contains("stderr: [255]"), "{shown}");
}

#[test]
fn the_child_gets_this_environment_and_the_commands_changes() {
    let env = || Command::new("/usr/bin/env");
    let inherited = seen_environment(&mut env());
    let path = std::env::var("PATH").unwrap();
    assert!(inherited.contains(&format!("PATH={path}")), "{inherited:?}");

    let added = seen_environment(env().env("PROCESS_BEHAVIOUR", "a b").env("OTHER", ""));
    assert!(added.contains(&"PROCESS_BEHAVIOUR=a b".to_owned()));
    assert!(added.contains(&"OTHER=".to_owned()));
    assert!(added.contains(&format!("PATH={path}")));
    assert_eq!(added.len(), inherited.len() + 2);

    let replaced = seen_environment(env().env("PATH", "/replaced"));
    assert!(replaced.contains(&"PATH=/replaced".to_owned()));
    assert_eq!(replaced.len(), inherited.len());

    let removed = seen_environment(env().env_remove("PATH"));
    assert!(!removed.iter().any(|line| line.starts_with("PATH=")));
    assert_eq!(removed.len(), inherited.len() - 1);

    // The last word on a variable holds.
    let back = seen_environment(env().env_remove("PATH").env("PATH", "/back"));
    assert!(back.contains(&"PATH=/back".to_owned()));
    let gone = seen_environment(env().env("GONE", "1").env_remove("GONE"));
    assert!(!gone.iter().any(|line| line.starts_with("GONE=")));

    let many = seen_environment(env().envs([("A_ONE", "1"), ("A_TWO", "2")]));
    assert!(many.contains(&"A_ONE=1".to_owned()) && many.contains(&"A_TWO=2".to_owned()));
}

#[test]
fn a_cleared_environment_holds_what_is_set_after() {
    let env = || Command::new("/usr/bin/env");
    assert_eq!(seen_environment(env().env_clear()), Vec::<String>::new());
    assert_eq!(
        seen_environment(env().env("BEFORE", "1").env_clear().env("ONLY", "1")),
        ["ONLY=1"]
    );
    assert_eq!(
        seen_environment(
            env()
                .env_clear()
                .env("B", "2")
                .env("A", "1")
                .env_remove("B")
        ),
        ["A=1"]
    );
}

#[test]
fn a_command_tells_what_it_was_given() {
    let mut command = Command::new("program");
    assert_eq!(command.get_program(), OsStr::new("program"));
    assert_eq!(command.get_args().count(), 0);
    assert_eq!(command.get_envs().count(), 0);
    assert_eq!(command.get_current_dir(), None);

    command
        .arg("one")
        .args(["two", "three"])
        .env("B", "2")
        .env("A", "1")
        .env_remove("C")
        .current_dir("/somewhere");
    let args: Vec<&OsStr> = command.get_args().collect();
    assert_eq!(args, ["one", "two", "three"]);
    assert_eq!(command.get_args().len(), 3);
    let envs: Vec<(&OsStr, Option<&OsStr>)> = command.get_envs().collect();
    assert_eq!(
        envs,
        [
            (OsStr::new("A"), Some(OsStr::new("1"))),
            (OsStr::new("B"), Some(OsStr::new("2"))),
            (OsStr::new("C"), None),
        ]
    );
    assert_eq!(command.get_current_dir(), Some(Path::new("/somewhere")));

    command.env_clear();
    assert_eq!(command.get_envs().count(), 0);
    command.env("D", "4").env_remove("E");
    let envs: Vec<(&OsStr, Option<&OsStr>)> = command.get_envs().collect();
    assert_eq!(envs, [(OsStr::new("D"), Some(OsStr::new("4")))]);

    // One command's arguments and variables can be given to another.
    let mut copy = Command::new(command.get_program());
    copy.args(command.get_args());
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => copy.env(name, value),
            None => copy.env_remove(name),
        };
    }
    assert_eq!(copy.get_args().count(), 3);
}

#[test]
fn a_command_shows_as_a_shell_line() {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg("echo \"hi\"");
    assert_eq!(format!("{command:?}"), r#""/bin/sh" "-c" "echo \"hi\"""#);
    command.env("A", "1").current_dir("/tmp");
    assert_eq!(
        format!("{command:?}"),
        r#"cd "/tmp" && A="1" "/bin/sh" "-c" "echo \"hi\"""#
    );
}

#[test]
fn arguments_reach_the_child_as_they_are() {
    let odd = [
        "a b",
        "",
        "ü*?",
        "'quoted'",
        "-x",
        "tab\there",
        "line\nbreak",
    ];
    let output = sh("for a in \"$@\"; do printf '%s|' \"$a\"; done")
        .arg("name")
        .args(odd)
        .arg(OsString::from("last"))
        .arg(Path::new("/a/path"))
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout),
        "a b||ü*?|'quoted'|-x|tab\there|line\nbreak|last|/a/path|"
    );
}

#[test]
fn a_zero_byte_is_refused_before_anything_starts() {
    let refused = |command: &mut Command| command.spawn().unwrap_err().kind();
    assert_eq!(
        refused(sh("exit 0").arg("a\0b")),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        refused(&mut Command::new("/bin/\0sh")),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn the_child_starts_in_the_directory_named() {
    let scratch = Scratch::new("dir");
    let output = sh("pwd -P").current_dir(&scratch.0).output().unwrap();
    assert_eq!(Path::new(text(&output.stdout).trim_end()), scratch.0);

    // A relative name is found from there.
    fs::write(scratch.path("here"), "found").unwrap();
    let output = Command::new("/bin/cat")
        .arg("here")
        .current_dir(&scratch.0)
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "found");

    let missing = sh("exit 0")
        .current_dir(scratch.path("no-such-directory"))
        .spawn()
        .unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_name_is_looked_for_in_path() {
    assert!(Command::new("true").status().unwrap().success());
    let output = Command::new("sh")
        .args(["-c", "echo found"])
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "found\n");
}

#[test]
fn a_name_is_looked_for_in_the_childs_path() {
    let scratch = Scratch::new("path");
    fs::create_dir(scratch.path("bin")).unwrap();
    std::os::unix::fs::symlink("/bin/echo", scratch.path("bin/process-behaviour-echo")).unwrap();
    let mut path = OsString::from("/no-such-directory:");
    path.push(scratch.path("bin"));

    let output = Command::new("process-behaviour-echo")
        .arg("hello")
        .env("PATH", &path)
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "hello\n");

    // Not in this process's `PATH`, which the child's has replaced.
    let missing = Command::new("sh").env("PATH", &path).spawn().unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    let missing = Command::new("process-behaviour-echo").spawn().unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_program_that_is_not_there_is_not_found() {
    for program in [
        "/no-such-directory/program",
        "process-behaviour-no-such-program",
        "./process-behaviour-no-such-program",
    ] {
        let mut command = Command::new(program);
        assert_eq!(
            command.spawn().unwrap_err().kind(),
            io::ErrorKind::NotFound,
            "{program}"
        );
        assert_eq!(
            command.status().unwrap_err().kind(),
            io::ErrorKind::NotFound,
            "{program}"
        );
        assert_eq!(
            command.output().unwrap_err().kind(),
            io::ErrorKind::NotFound,
            "{program}"
        );
    }
}

#[test]
fn a_file_that_may_not_be_run_is_refused() {
    let scratch = Scratch::new("refused");
    fs::write(scratch.path("data"), "no program").unwrap();
    let refused = Command::new(scratch.path("data")).spawn().unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn a_running_child_can_be_asked_about_and_killed() {
    let mut child = Command::new("sleep").arg("60").spawn().unwrap();
    assert!(child.id() > 1);
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(9));
    assert_eq!(status.to_string(), "signal: 9 (SIGKILL)");
    // The status stays, and nothing more is sent to a process number that may be another's.
    assert_eq!(child.try_wait().unwrap(), Some(status));
    assert_eq!(child.wait().unwrap(), status);
    child.kill().unwrap();
}

#[test]
fn try_wait_sees_a_child_that_ended() {
    let mut child = sh("exit 4").spawn().unwrap();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(status.code(), Some(4));
    assert_eq!(child.wait().unwrap(), status);
}

#[test]
fn the_number_of_a_child_is_its_process() {
    let child = sh("echo $$").stdout(Stdio::piped()).spawn().unwrap();
    let id = child.id();
    let output = child.wait_with_output().unwrap();
    assert_eq!(text(&output.stdout).trim_end(), id.to_string());
}

#[test]
fn a_null_stream_reads_empty_and_drops_what_is_written() {
    let output = Command::new("/bin/cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");

    let output = sh("echo out; echo err >&2")
        .stdout(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"");
    assert_eq!(text(&output.stderr), "err\n");

    let output = sh("echo out; echo err >&2")
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "out\n");
    assert_eq!(output.stderr, b"");
}

#[test]
fn an_inherited_stream_is_this_processes() {
    // Nothing to read back: the child has to start and end with all three as they are.
    let status = sh("exit 0")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn streams_go_to_files_and_come_from_them() {
    let scratch = Scratch::new("files");
    fs::write(scratch.path("in"), "input\n").unwrap();
    let status = sh("cat; echo err >&2")
        .stdin(File::open(scratch.path("in")).unwrap())
        .stdout(File::create(scratch.path("out")).unwrap())
        .stderr(Stdio::from(File::create(scratch.path("err")).unwrap()))
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(scratch.path("out")).unwrap(), "input\n");
    assert_eq!(fs::read_to_string(scratch.path("err")).unwrap(), "err\n");

    // Two streams on one open file share its position.
    let both = File::create(scratch.path("both")).unwrap();
    let status = sh("echo one; echo two >&2; echo three")
        .stdout(both.try_clone().unwrap())
        .stderr(both)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        fs::read_to_string(scratch.path("both")).unwrap(),
        "one\ntwo\nthree\n"
    );

    let owned = OwnedFd::from(File::open(scratch.path("in")).unwrap());
    let output = Command::new("/bin/cat")
        .stdin(Stdio::from(owned))
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "input\n");
}

#[test]
fn a_command_starts_any_number_of_children() {
    let scratch = Scratch::new("again");
    let mut command = sh("echo again");
    command
        .stdout(Stdio::piped())
        .stderr(File::create(scratch.path("err")).unwrap());
    for _ in 0..3 {
        let output = command.spawn().unwrap().wait_with_output().unwrap();
        assert_eq!(text(&output.stdout), "again\n");
    }
    assert_eq!(text(&command.output().unwrap().stdout), "again\n");
    assert!(command.status().unwrap().success());
}

#[test]
fn one_childs_output_is_anothers_input() {
    let mut first = sh("echo through").stdout(Stdio::piped()).spawn().unwrap();
    let pipe: ChildStdout = first.stdout.take().unwrap();
    let second = Command::new("/bin/cat")
        .stdin(pipe)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = second.wait_with_output().unwrap();
    assert_eq!(text(&output.stdout), "through\n");
    assert!(first.wait().unwrap().success());

    // A pipe's end is a descriptor like any other.
    let mut third = sh("echo owned").stdout(Stdio::piped()).spawn().unwrap();
    let owned = OwnedFd::from(third.stdout.take().unwrap());
    let mut read = String::new();
    File::from(owned).read_to_string(&mut read).unwrap();
    assert_eq!(read, "owned\n");
    assert!(third.wait().unwrap().success());
}

#[test]
fn wait_closes_the_childs_input() {
    // `cat` ends only when its input does: the wait has to close the pipe it still holds.
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    assert!(child.stdin.is_some());
    assert!(child.wait().unwrap().success());
    assert!(child.stdin.is_none());
}

#[test]
fn a_write_to_a_child_that_is_gone_fails() {
    let mut child = sh("exit 0").stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    assert!(child.wait().unwrap().success());
    // No other process holds the reading end: not this one, and no other child of it.
    let failed = stdin.write_all(b"late").unwrap_err();
    assert_eq!(failed.kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn a_broken_pipe_ends_the_child_by_its_signal() {
    // This process ignores `SIGPIPE`; a child that inherited that would see a failed write
    // instead, and `yes` would exit with code 1.
    let mut child = Command::new("yes").stdout(Stdio::piped()).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut some = [0; 16];
    stdout.read_exact(&mut some).unwrap();
    drop(stdout);
    assert_eq!(child.wait().unwrap().signal(), Some(13));
}

#[test]
fn a_child_can_lead_a_process_group_of_its_own() {
    let group_of = |command: &mut Command| {
        let child = command.stdout(Stdio::piped()).spawn().unwrap();
        let id = child.id();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        (id, text(&output.stdout).trim().parse::<u32>().unwrap())
    };
    let script = "ps -o pgid= -p $$";
    let (id, group) = group_of(sh(script).process_group(0));
    assert_eq!(group, id);
    let (id, group) = group_of(&mut sh(script));
    assert_ne!(group, id);

    // A signal to the group reaches the child, and not this process.
    let status = sh("kill -TERM 0; sleep 60")
        .process_group(0)
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(15));
}

#[test]
fn a_dropped_child_runs_on() {
    let child = Command::new("sleep").arg("60").spawn().unwrap();
    let id = child.id();
    drop(child);
    assert!(sh(&format!("kill -0 {id}")).status().unwrap().success());
    assert!(sh(&format!("kill -KILL {id}")).status().unwrap().success());
}

#[test]
fn a_killed_child_is_reaped() {
    let mut child = sh("sleep 60").spawn().unwrap();
    assert_eq!(reap(&mut child).signal(), Some(9));
}

/// The name of the environment variable that tells this test binary's child to abort.
const ABORTS: &str = "SWARMOPS_PROCESS_TEST_ABORTS";

#[test]
fn abort_ends_the_process_by_sigabrt() {
    const NAME: &str = "abort_ends_the_process_by_sigabrt";
    if std::env::var_os(ABORTS).is_some() {
        swarmops_process::abort();
    }
    // The test harness knows this test by its module's path past the crate's name, then NAME.
    let name = match module_path!().split_once("::") {
        Some((_crate, module)) => format!("{module}::{NAME}"),
        None => NAME.to_owned(),
    };
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
        .env(ABORTS, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(6), "{status:?}");
}
