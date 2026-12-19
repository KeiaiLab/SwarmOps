//! This crate's integration tests, in one test binary: the standard library's process types
//! held to what SwarmOps relies on of them. The file of tests is the one the Rattle build runs
//! over its shim of this crate (`rattle/shims/process`), which calls the C library and so is
//! not built here. Both have to pass it.

#[path = "../../../rattle/shims/process/tests/behaviour.rs"]
mod behaviour;
