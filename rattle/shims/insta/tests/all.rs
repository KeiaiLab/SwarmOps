//! The root of the insta shim's own tests under Rattle. It is laid out as the test crate that
//! runs them under Cargo is (`crates/swarmops-cli/tests/all.rs`, its module `shim_insta`, that
//! one's module `behaviour`), so that the tests' module has the same path in both builds: a
//! snapshot's file is named after that path, and both builds read the same files.

mod shim_insta;
