//! What this workspace relies on of each `zstd` call it makes, held of the crate itself: the
//! file is the one the Rattle build runs over its `zstd` shim (`rattle/shims/zstd`), which
//! calls the system's `libzstd` and so cannot be built here, where no code is unsafe. Both
//! have to pass it.

#[path = "../../../rattle/shims/zstd/tests/behaviour.rs"]
mod behaviour;
