//! What this workspace relies on of the `tar` crate, held of the crate itself: the file is the
//! one the Rattle build runs over its `tar` shim (`rattle/shims/tar`). Both have to pass it;
//! `shim_tar.rs` compares the two directly.

#[path = "../../../rattle/shims/tar/tests/behaviour.rs"]
mod behaviour;
