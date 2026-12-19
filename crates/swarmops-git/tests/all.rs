//! The git crate's integration tests, in one test binary (one link): each file of `tests/` is a
//! module here, and its tests are named after it (`convert::<test>`, `import::<test>`,
//! `raw::<test>`, `source::<test>`, `sweeps::<test>`); `support` holds what they share.
//! `sweeps.rs` drives the store's test hooks, so it is here only with the `test-hooks` feature,
//! which the workspace's gates turn on (`--all-features`). Cargo builds no other test target from
//! `tests/` (`autotests = false` in `Cargo.toml`): a new test file is a `mod` line here.

mod convert;
mod export;
mod export_oid;
mod git_dir;
mod host_repos;
mod import;
mod limits;
mod mirror;
// The crate's own reader and writer held to gix. Only Cargo's build has that crate, so the
// Rattle build, where a panic aborts, leaves this module out.
#[cfg(panic = "unwind")]
mod ondisk;
mod raw;
mod round_trip;
mod serve_land_key;
mod serve_pkt;
mod serve_refmap;
mod serve_repo;
mod sign;
mod sink;
mod source;
mod support;
#[cfg(feature = "test-hooks")]
mod sweeps;
mod sync;
mod tags;
mod transport;

/// Every test file is a module here: with `autotests = false` Cargo builds no target from a file
/// of `tests/` that no `mod` line names, and its tests would never run (jj's
/// `no_forgotten_test_files`). Directories (`support/`, `snapshots/`, …) are passed over.
#[test]
fn every_test_file_is_a_module_of_all_rs() {
    // `all.rs` itself.
    let own_targets = ["all"];
    let declared: Vec<&str> = include_str!("all.rs")
        .lines()
        .filter_map(|line| line.strip_prefix("mod ")?.strip_suffix(';'))
        .collect();
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for entry in std::fs::read_dir(tests).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let Some(module) = name.strip_suffix(".rs") else {
            continue;
        };
        assert!(
            own_targets.contains(&module) || declared.contains(&module),
            "no `mod` line of tests/all.rs names tests/{name}, so Cargo never builds it"
        );
    }
}
