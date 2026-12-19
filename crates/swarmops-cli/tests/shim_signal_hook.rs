//! What this workspace relies on of the `signal-hook` crate's flags, held of the crate itself:
//! the file is the one the Rattle build runs over its `signal-hook` shim
//! (`rattle/shims/signal-hook`), which reads signals through Rattle's library and so cannot be
//! built here. Both have to pass it.

#[path = "../../../rattle/shims/signal-hook/tests/behaviour.rs"]
mod behaviour;
