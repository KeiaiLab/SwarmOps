//! Child processes: the part of `std::process` and of `std::os::unix::process` that SwarmOps
//! calls, under the names of the `swarmops-process` crate, which gives Cargo's build the
//! standard library's own. Rattle's library cannot start a process, so this starts one through
//! the C library's `posix_spawnp`: a program that holds this crate is linked with an image.
//!
//! It is written for x86-64 Linux and glibc 2.29 or later, the first with
//! `posix_spawn_file_actions_addchdir_np`.
//!
//! What differs from the standard library:
//!
//! - A program named without a slash is looked for by the C library, in this process's `PATH`,
//!   unless the command changes the child's `PATH`; then it is looked for here, in the child's.
//!   A file that Linux will not run as it is (`ENOEXEC`) is never handed to a shell.
//! - `CommandExt` has `process_group` alone: no `pre_exec`, `exec`, `arg0`, `uid`, `gid` or
//!   `groups`, which nothing here calls.
//! - A command's `{:#?}` is its `{:?}`.
//! - `abort` is the C library's, which closes no stream of the standard library's either.
//! - A child's descriptors are numbers above 2 in this process while it starts, so starting one
//!   may open up to three descriptors more than the standard library would.

mod child;
mod command;
mod status;
mod stdio;
mod sys;

pub use child::{Child, ChildStderr, ChildStdin, ChildStdout, Output};
pub use command::{Command, CommandArgs, CommandEnvs, CommandExt};
pub use status::{ExitStatus, ExitStatusExt};
pub use stdio::Stdio;

/// Ends the process at once and abnormally, by `SIGABRT`, as the standard library's `abort`
/// does: no destructor runs and nothing buffered is written. Rattle's own `abort` ends the
/// process by an illegal instruction, which a parent sees as `SIGILL`.
pub fn abort() -> ! {
    sys::give_up()
}
