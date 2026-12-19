//! This crate's integration tests, in one test binary: the `tar` crate, which writes and reads the
//! git fixtures, against the shim the Rattle build gives its name to (`rattle/shims/tar`).

// The shim against the crate it stands in for. Only Cargo's build has that crate, so the Rattle
// build, where a panic aborts, leaves this module out.
#[cfg(panic = "unwind")]
mod shim_tar;
mod shim_tar_behaviour;
