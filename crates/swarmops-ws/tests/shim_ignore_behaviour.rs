//! What this workspace relies on of the `ignore` crate's walk and patterns, held of the crate
//! itself: the file is the one the Rattle build runs over its `ignore` shim
//! (`rattle/shims/ignore`). Both have to pass it. The comparison of the two on random lines and
//! trees is `shim_ignore.rs`.

#[path = "../../../rattle/shims/ignore/tests/behaviour.rs"]
mod behaviour;
