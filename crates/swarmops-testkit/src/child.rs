//! Running this test binary again as a child process, to crash it at a chosen filesystem call
//! or to race it against others: every child has a deadline, [`CHILD_TIMEOUT`] after it was
//! spawned (or let go) unless a test says otherwise, and one still running then is killed,
//! reaped, and fails the test with what it printed. A child is reaped however the test ends:
//! its handle kills and waits for it when it is dropped, a panic's unwinding included.
//!
//! [`Child`] is the testkit's one runner of children: the runs of the binary ([`crate::cli`])
//! wait for theirs through it too. The contention tests and the MCP tests' server spawn their
//! children themselves, each with a deadline and a kill and reap on drop of its own.
//!
//! [`Panics`] runs a test's calls that may panic each in a child of its own, so that a test
//! judges a panic and goes on after it in both builds, where a panic unwinds (Cargo's) and where
//! it ends the process (Rattle's).

use std::cell::RefCell;
use std::io::Read;
use std::process;
use std::sync::Once;
use std::sync::OnceLock;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use swarmops_process::{Command, Output, Stdio};

/// How long a child may run.
pub const CHILD_TIMEOUT: Duration = Duration::from_secs(120);

/// What stretches every deadline a child is given: `SWARMOPS_TEST_TIME_SCALE`, a whole number
/// from 1, or 1 unset. A machine whose disk syncs slowly, or a build whose code runs slower, sets
/// it, so that a child still working is not taken for a hung one; the deadlines stay what they
/// are for, a bound on a child that hangs.
pub fn time_scale() -> u32 {
    static SCALE: OnceLock<u32> = OnceLock::new();
    *SCALE.get_or_init(|| {
        let Ok(value) = std::env::var("SWARMOPS_TEST_TIME_SCALE") else {
            return 1;
        };
        match value.parse::<u32>() {
            Ok(scale) if scale >= 1 => scale,
            _ => panic!("SWARMOPS_TEST_TIME_SCALE is a whole number from 1, not {value:?}"),
        }
    })
}

/// `deadline`, as far from now again as [`time_scale`] says.
fn stretched(deadline: Instant) -> Instant {
    stretched_by(deadline, Instant::now(), time_scale())
}

/// `deadline`, seen from `now`, `scale` times as far.
fn stretched_by(deadline: Instant, now: Instant, scale: u32) -> Instant {
    if scale == 1 {
        return deadline;
    }
    now + deadline.saturating_duration_since(now) * scale
}

/// The signal `swarmops_process::abort` raises: how a `SWARMOPS_TEST_CRASH_AT` crash ends.
pub const SIGABRT: i32 = 6;

/// The signal a kill sends: how a child that [`Child::finish`] killed at its deadline ends, and
/// one that `kill -KILL` hit.
pub const SIGKILL: i32 = 9;

/// How often a wait looks whether a child has ended.
const POLL: Duration = Duration::from_millis(1);

/// The core limit [`no_core_dumps`] asks `prlimit` for: a soft limit of 1 byte, the hard limit
/// as it is.
const CORE_LIMIT: &str = "--core=1:";

/// The name the test harness knows a test of the module this expands in by, given the test's
/// own: the module's path past the test binary's crate name, then the test's name
/// (`journal::a_test` for `a_test` in the `journal` module of a `tests/all.rs`, `a_test` at a
/// test binary's root). [`this_test`] and [`test_args`] take it, to run that test again.
#[macro_export]
macro_rules! test_name {
    ($test:expr) => {
        $crate::child::test_path(module_path!(), $test)
    };
}

/// The name the test harness knows test `test` of module `module` by, `module` being its path
/// as `module_path!` gives it: `module` past its first segment (the test binary's crate name),
/// then `test`. [`test_name!`](crate::test_name!) passes it the module it expands in.
pub fn test_path(module: &str, test: &str) -> String {
    match module.split_once("::") {
        Some((_crate, path)) => format!("{path}::{test}"),
        None => test.to_owned(),
    }
}

/// The test harness's arguments that run the test it knows as `test` ([`test_name!`]) alone,
/// ignored or not (it may be one only the slow suite runs), with its output shown.
pub fn test_args(test: &str) -> [&str; 4] {
    ["--exact", test, "--include-ignored", "--nocapture"]
}

/// This test binary, set to run the test it knows as `test` ([`test_name!`]) alone
/// ([`test_args`]).
pub fn this_test(test: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("the test binary"));
    command.args(test_args(test));
    command
}

/// Runs `command` to its end, within [`CHILD_TIMEOUT`], and returns what it printed and how it
/// ended, as [`Command::output`] does.
pub fn run(command: &mut Command) -> Output {
    Child::spawn(command).wait(Instant::now() + CHILD_TIMEOUT)
}

/// Asks for no core dump of the children this process spawns from now on, once per process: a
/// soft core limit of 1 byte on this process, which its children inherit. A crash sweep ends
/// each child by `abort`, and a host whose `kernel.core_pattern` is a pipe hands every such core
/// to its handler under a limit of 0 too; only a limit of 1 stops it (`core(5)`). With hundreds
/// of aborts queued for one handler, a child's end took seconds instead of milliseconds. The
/// child still ends by SIGABRT. The hard limit stays, so the soft one can be raised again.
/// Linux only, and where there is no `prlimit` (util-linux) nothing changes.
pub(crate) fn no_core_dumps() {
    static ASKED: Once = Once::new();

    ASKED.call_once(|| {
        if !cfg!(target_os = "linux") {
            return;
        }

        // A failure leaves the limit as it was: the children are slower to end, no less right.
        let pid = process::id().to_string();
        let _ = Command::new("prlimit")
            .args(["--pid", &pid, CORE_LIMIT])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

/// The variable that tells a child of [`Panics`] which call of its test to run: the test's
/// name, then `=`, the call's number (from 1), `:` and how each call before it ended, a letter
/// a call, `r` for one that returned and `p` for one that panicked.
const PANICS_AT: &str = "SWARMOPS_TEST_PANICS_AT";

/// What a child of [`Panics`] writes on stderr right before the call it was asked for: what
/// follows it is that call's panic.
const PANICS_START: &str = "\n[swarmops-testkit] the call asked for starts\n";

/// What a child of [`Panics`] prints on stdout when the call it was asked for returned.
const PANICS_RETURNED: &str = "[swarmops-testkit] the call asked for returned";

/// The calls of a test that may panic, each judged by how it ended, in both builds: where a
/// panic unwinds (Cargo's) and where it ends the process (Rattle's). Each such call is run in a
/// child process, this test binary running the same test again ([`this_test`]): the child makes
/// the test's calls before it as the test did (it runs again those that returned, and skips those
/// that panicked, as the test itself does), runs the call asked for, and ends there. A call that
/// returned in the child is run again in the test, so what it does stays; one that panicked is
/// not run in the test at all. The test then judges the call's end.
///
/// What runs between the calls runs again in each child, so it must do the same each time, as a
/// test's setup does; and a call that panics must leave nothing that the test's later steps
/// need, since the test skips it.
pub struct Panics {
    /// The name the test harness knows the test by ([`test_name!`]).
    test: String,
    /// In a child: the call asked for, and how each before it ended (`true`: it returned).
    asked: Option<(usize, Vec<bool>)>,
    /// How each call so far ended (`true`: it returned).
    ends: RefCell<Vec<bool>>,
}

impl Panics {
    /// The calls that may panic of the test the harness knows as `test` ([`test_name!`]), in
    /// the process that runs it: the test itself, or one of the children [`Panics::judge`]
    /// spawns.
    pub fn new(test: &str) -> Panics {
        let asked = std::env::var(PANICS_AT).ok().and_then(|value| {
            let (name, call) = value.split_once('=')?;
            if name != test {
                return None;
            }
            let (at, ends) = call.split_once(':').expect("a call and the ends before it");
            let at = at.parse().expect("a call's number");
            Some((at, ends.chars().map(|end| end == 'r').collect()))
        });
        Panics {
            test: test.to_owned(),
            asked,
            ends: RefCell::new(Vec::new()),
        }
    }

    /// Makes `call`, the test's next call that may panic, and gives `judge` how it ended: what it
    /// returned, or the text of its panic (what the child wrote on stderr from the call's start
    /// to its end: the panic's message, and what the harness writes around it). In a child,
    /// `judge` is not called, and the child ends at the call it was asked for.
    pub fn judge<T>(&self, call: impl FnOnce() -> T, judge: impl FnOnce(Result<T, &str>)) {
        let n = self.ends.borrow().len() + 1;
        if let Some((at, ends)) = &self.asked {
            if n < *at {
                let returned = ends[n - 1];
                if returned {
                    drop(call());
                }
                self.ends.borrow_mut().push(returned);
                return;
            }
            assert_eq!(n, *at, "a child of {} went past its call", self.test);
            eprint!("{PANICS_START}");
            drop(call());
            println!("\n{PANICS_RETURNED}");
            process::exit(0);
        }

        let ends: String = (self.ends.borrow().iter())
            .map(|&returned| if returned { 'r' } else { 'p' })
            .collect();
        let output = run(this_test(&self.test).env(PANICS_AT, format!("{}={n}:{ends}", self.test)));
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let returned = output.status.success() && stdout.contains(PANICS_RETURNED);
        self.ends.borrow_mut().push(returned);
        if returned {
            judge(Ok(call()));
            return;
        }
        let panic = stderr
            .split_once(PANICS_START)
            .map(|(_, panic)| panic.trim());
        let panic = panic.unwrap_or_else(|| {
            panic!(
                "the child of {} for call {n} ended before it: {:?}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
                self.test, output.status
            )
        });
        assert!(
            !output.status.success(),
            "the child of {} for call {n} printed no return, yet succeeded: {stdout}",
            self.test
        );
        judge(Err(panic));
    }

    /// Makes `call` as [`Panics::judge`] does, and asserts that it panicked, with a message that
    /// holds `needle`.
    #[track_caller]
    pub fn fires<T>(&self, call: impl FnOnce() -> T, needle: &str) {
        self.judge(call, |ended| match ended {
            Ok(_) => panic!("{} passed what it is to refuse ({needle})", self.test),
            Err(panic) => assert!(panic.contains(needle), "failed otherwise: {panic}"),
        });
    }

    /// Makes `call` as [`Panics::judge`] does: the text of its panic, given to `judge`, or a
    /// failure of the test if it returned.
    #[track_caller]
    pub fn panic_of(&self, call: impl FnOnce(), judge: impl FnOnce(&str)) {
        self.judge(call, |ended| match ended {
            Ok(()) => panic!("a call of {} returned that is to panic", self.test),
            Err(panic) => judge(panic),
        });
    }
}

/// The threads that read a child's stdout and stderr to their ends.
type Readers = (JoinHandle<Vec<u8>>, JoinHandle<Vec<u8>>);

/// A child whose stdout and stderr threads of their own read. Dropped, it is killed if it still
/// runs, and reaped either way.
pub struct Child {
    /// The process.
    child: swarmops_process::Child,
    /// Its stdout's and stderr's readers, until it is waited for.
    output: Option<Readers>,
}

impl Child {
    /// Spawns `command`, reading nothing from stdin, its stdout and stderr piped.
    pub fn spawn(command: &mut Command) -> Child {
        no_core_dumps();

        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn a child");
        Child::adopt(child)
    }

    /// `child`, spawned with its stdout and stderr piped: from now on threads of their own read
    /// them, and it is killed and reaped when dropped.
    pub fn adopt(mut child: swarmops_process::Child) -> Child {
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        Child {
            child,
            output: Some((stdout, stderr)),
        }
    }

    /// The child's process id.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Waits for the child to end, until `deadline`: one still running then is killed and
    /// reaped. What it printed and how it ended, and whether it was killed. A child is waited
    /// for once.
    pub fn finish(&mut self, deadline: Instant) -> (Output, bool) {
        let deadline = stretched(deadline);
        let mut killed = false;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("look whether a child ended") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                killed = true;
                break self
                    .child
                    .wait()
                    .expect("reap a child killed at its deadline");
            }
            thread::sleep(POLL);
        };
        let (stdout, stderr) = self.output.take().expect("waited for once");
        let output = Output {
            status,
            stdout: stdout.join().expect("read a child's stdout"),
            stderr: stderr.join().expect("read a child's stderr"),
        };
        (output, killed)
    }

    /// Waits for the child to end, until `deadline`: one still running then is killed, reaped,
    /// and fails the test with what it printed.
    pub fn wait(mut self, deadline: Instant) -> Output {
        let (output, killed) = self.finish(deadline);
        assert!(
            !killed,
            "a child past its deadline, so killed: {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        output
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // An error is a child reaped already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A thread that reads `pipe` to its end.
fn drain(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    let mut pipe = pipe.expect("a piped output");
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

#[cfg(test)]
mod panics_tests {
    use std::cell::Cell;

    use super::*;

    /// Each call's end reaches the test, whichever way the build ends a panic: a return with
    /// what it returned, a panic with its message. Each child makes the calls before its own as
    /// they ended, so it sees what the ones that returned left, and none of what a panic left.
    #[test]
    fn each_call_is_judged_by_how_it_ended() {
        let panics = Panics::new(&crate::test_name!("each_call_is_judged_by_how_it_ended"));
        let made = Cell::new(0);
        panics.judge(
            || {
                made.set(made.get() + 1);
                made.get()
            },
            |ended| assert_eq!(ended, Ok(1)),
        );
        panics.panic_of(
            || {
                made.set(made.get() + 100);
                panic!("the second call, after {} made", made.get());
            },
            |panic| assert!(panic.contains("the second call, after 101 made"), "{panic}"),
        );
        panics.fires(
            || assert_eq!(made.get(), 2, "the third call"),
            "the third call",
        );
        panics.judge(|| made.get() * 10, |ended| assert_eq!(ended, Ok(10)));
        assert_eq!(made.get(), 1);
    }

    /// A call that is to panic and returns fails the test, with the call it was.
    #[test]
    #[should_panic(expected = "returned that is to panic")]
    fn a_call_that_returns_where_it_is_to_panic_fails() {
        let panics = Panics::new(&crate::test_name!(
            "a_call_that_returns_where_it_is_to_panic_fails"
        ));
        panics.panic_of(|| {}, |_| {});
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use swarmops_process::ExitStatusExt;

    use super::*;

    /// This process's soft and hard core limits, as `/proc/self/limits` words them.
    fn core_limits() -> (String, String) {
        let limits = std::fs::read_to_string("/proc/self/limits").unwrap();
        let line = limits
            .lines()
            .find_map(|line| line.strip_prefix("Max core file size"))
            .expect("a core limit line");
        let mut words = line.split_whitespace();
        let soft = words.next().unwrap().to_owned();
        let hard = words.next().unwrap().to_owned();
        (soft, hard)
    }

    /// Whether [`no_core_dumps`] can change the limit here: there is a `prlimit`, and the hard
    /// limit leaves room for a soft one of 1.
    fn can_limit() -> bool {
        let found = Command::new("prlimit")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success());
        let (_soft, hard) = core_limits();
        let can = found && hard != "0";
        if !can {
            eprintln!("skipped: no prlimit here, or a hard core limit of 0 ({hard})");
        }
        can
    }

    /// A child the kit runs dumps no core when it ends by SIGABRT, as a crash sweep's does. It
    /// tells a kit that asks for the limit from one that does not only on a host that hands
    /// cores to a pipe; where `kernel.core_pattern` names a file and the soft limit is 0, no
    /// core is dumped either way.
    #[test]
    fn an_aborted_child_dumps_no_core() {
        if !can_limit() {
            return;
        }

        let child = run(Command::new("/bin/sh").args(["-c", "kill -ABRT $$"]));

        assert_eq!(child.status.signal(), Some(SIGABRT), "{:?}", child.status);
        assert!(!child.status.core_dumped(), "{:?}", child.status);
    }

    /// A child still running at its deadline ends by SIGKILL, and is reported as killed.
    #[test]
    fn a_child_past_its_deadline_ends_by_sigkill() {
        let mut child = Child::spawn(Command::new("sleep").arg("60"));

        let (output, killed) = child.finish(Instant::now());

        assert!(killed, "{:?}", output.status);
        assert_eq!(output.status.signal(), Some(SIGKILL), "{:?}", output.status);
    }

    /// The limit asked for is the soft one, 1 byte; the hard limit is left as it was.
    #[test]
    fn the_core_limit_is_soft_and_1() {
        if !can_limit() {
            return;
        }
        let (_soft, hard_before) = core_limits();

        no_core_dumps();

        let (soft, hard) = core_limits();
        assert_eq!(soft, "1");
        assert_eq!(hard, hard_before);
    }
}

#[cfg(test)]
mod stretch_tests {
    use std::time::{Duration, Instant};

    use super::stretched_by;

    #[test]
    fn a_scale_stretches_what_is_left_of_a_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(120);
        assert_eq!(stretched_by(deadline, now, 1), deadline, "1 leaves it");
        assert_eq!(
            stretched_by(deadline, now, 3),
            now + Duration::from_secs(360),
            "3 makes it three times as far"
        );
        let past = now
            .checked_sub(Duration::from_secs(5))
            .expect("a past instant");
        assert_eq!(
            stretched_by(past, now, 3),
            now,
            "a deadline gone stays gone"
        );
    }
}
