//! What this workspace relies on of each `rustix` call it makes, held of the crate itself: the
//! file is the one the Rattle build runs over its `rustix` shim (`rattle/shims/rustix`), which
//! calls Linux through Rattle's library and so cannot be built here. Both have to pass it.

#[path = "../../../rattle/shims/rustix/tests/behaviour.rs"]
mod behaviour;
