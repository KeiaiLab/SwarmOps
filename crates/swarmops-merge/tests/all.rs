//! The merge algorithms' integration tests, in one test binary (one link): each file of `tests/`
//! is a module here, and its tests are named after it (`<file>::<test>`). Cargo builds no other
//! test target from `tests/` (`autotests = false` in `Cargo.toml`): a new test file is a `mod`
//! line here.

mod conflict;
mod diff3;
mod line_diff;
// A shim of `rattle/shims` against the crate it stands in for. Only Cargo's build has that
// crate, so the Rattle build, where a panic aborts, leaves these modules out.
#[cfg(panic = "unwind")]
mod shim_base64;
#[cfg(panic = "unwind")]
mod shim_diffy;
#[cfg(panic = "unwind")]
mod shim_imara_diff;
#[cfg(panic = "unwind")]
mod shim_memchr;
mod tree_diff;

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
