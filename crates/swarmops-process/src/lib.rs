//! Child processes, under one name for both builds of SwarmOps.
//!
//! Rattle's standard library cannot start a process, so no crate of the workspace names
//! `std::process::Command` and its kin: it names them here. Under Cargo this crate is the
//! standard library's own types and nothing else. Under Rattle its name is given to a shim
//! (`rattle/shims/process`) that has the same types and starts a child through the C library.
//! `rattle/shims/process/tests/behaviour.rs` holds what SwarmOps relies on of them, and runs
//! against both.
//!
//! `std::process::exit`, `id` and `ExitCode` are in Rattle's library too, and keep their own
//! paths. [`abort`] is here because Rattle's ends the process by an illegal instruction
//! (`SIGILL`), where the standard library's raises `SIGABRT`, which is what a process that
//! SwarmOps aborts is documented and tested to end by: the shim calls the C library's `abort`.

#[cfg(unix)]
pub use std::os::unix::process::{CommandExt, ExitStatusExt};
pub use std::process::{
    Child, ChildStderr, ChildStdin, ChildStdout, Command, CommandArgs, CommandEnvs, ExitStatus,
    Output, Stdio, abort,
};
