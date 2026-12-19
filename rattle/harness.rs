//! The program that runs one test of a crate the Rattle build compiled with `--tests`.
//!
//! It takes what Rattle's own harness takes (`bazel/harness/plain.rt` in Rattle's repository),
//! and ends as that one does, so Rattle's `run_tests.sh` drives it: its argument is the test's
//! id in hexadecimal, and it exits with 50 after the test returns, with 51 after it returns an
//! error, and with 52 if it has no such test.
//!
//! It also takes the arguments of Cargo's harness that SwarmOps' tests give their own test
//! binary to run one of its tests again in a child process, `--exact NAME` and the flags after
//! it. Then it ends as Cargo's does when the test passes, with 0, so the parent finds the child
//! it expects. The test's id is looked up by its name in the list the build wrote, whose path
//! the build gives as `TEST_LIST`. A test that panics ends the process by a signal in both
//! forms, as every panic does under Rattle.

/// Calls a macro with each test of the crate, as `ID => PATH,`.
macro_rules! with_tests {
    ($callback:ident) => { builtin # with_tests };
}

/// The exit status after a test returns. It is not 0, so a test that exits early does not pass.
const PASSED: u8 = 50;
/// The exit status after a test returns an error.
const RETURNED_AN_ERROR: u8 = 51;
/// The exit status when no test has the id or the name.
const NO_SUCH_TEST: u8 = 52;

/// What a test returns, as an exit status.
trait Outcome {
    /// The exit status.
    fn status(self) -> u8;
}

impl Outcome for () {
    fn status(self) -> u8 {
        PASSED
    }
}

impl Outcome for u8 {
    fn status(self) -> u8 {
        if self == 0 { PASSED } else { RETURNED_AN_ERROR }
    }
}

/// Runs the test of id `wanted`, and gives the exit status.
macro_rules! run {
    ($($id:literal => $test:path,)*) => {
        fn run(wanted: u64) -> u8 {
            match wanted {
                $($id => Outcome::status($test()),)*
                _ => NO_SUCH_TEST,
            }
        }
    };
}

with_tests!(run);

/// The id of the test that Cargo's harness knows as `name`: the list's names have the crate's
/// name before it.
fn id_of(name: &str) -> Option<u64> {
    let list = std::fs::read_to_string(env!("TEST_LIST")).ok()?;
    for line in list.lines() {
        let mut fields = line.split(' ');
        let (Some(id), Some(listed)) = (fields.next(), fields.next()) else {
            continue;
        };
        if listed.split_once("::").is_some_and(|(_crate, rest)| rest == name) {
            return u64::from_str_radix(id, 16).ok();
        }
    }
    None
}

fn main() -> u8 {
    let arguments: Vec<String> = std::env::args().collect();
    match arguments.get(1).map(String::as_str) {
        Some("--exact") => {
            let Some(id) = arguments.get(2).and_then(|name| id_of(name)) else {
                return NO_SUCH_TEST;
            };
            match run(id) {
                PASSED => 0,
                other => other,
            }
        }
        Some(id) => u64::from_str_radix(id, 16).map_or(NO_SUCH_TEST, run),
        None => NO_SUCH_TEST,
    }
}
