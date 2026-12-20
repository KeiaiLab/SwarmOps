//! The store's integration tests, in one test binary (one link): each file of `tests/` is a
//! module here, and its tests are named after it (`journal::<test>`). Cargo builds no other test
//! target from `tests/` (`autotests = false` in `Cargo.toml`) but `lock_threads.rs`, which counts
//! its process's threads and so is a binary of its own: a new test file is a `mod` line here.

mod batch;
mod check;
mod contention;
mod counters;
mod derived;
mod external_ids;
// Every test of it enables its fact kinds with the hooks' `supported_for_tests`.
#[cfg(feature = "test-hooks")]
mod facts;
mod features;
mod fs_kind;
mod fsck;
mod fsync_percentiles;
mod gc;
mod golden3;
mod index;
mod journal;
mod journal2;
mod journal3;
mod lanes;
mod layout;
mod lock;
mod meta;
mod objects;
mod queue;
// It watches `RealFs`'s syncs with the hooks' `watch_syncs`.
#[cfg(feature = "test-hooks")]
mod realfs_syncs;
mod refs2;
mod runs;
// A shim of `rattle/shims` against the crate it stands in for. Only Cargo's build has that
// crate, so the Rattle build, where a panic aborts, leaves these modules out.
#[cfg(panic = "unwind")]
mod shim_crc32fast;
#[cfg(panic = "unwind")]
mod shim_criterion;
#[cfg(panic = "unwind")]
mod shim_getrandom;
#[cfg(panic = "unwind")]
mod shim_libc;
#[cfg(panic = "unwind")]
mod shim_rayon;
#[cfg(panic = "unwind")]
mod shim_rustix;
#[cfg(panic = "unwind")]
mod shim_tempfile;
#[cfg(panic = "unwind")]
mod shim_zstd;
mod sources;
// Every test of it builds its store with the sweeps' harness, which needs the hooks.
#[cfg(feature = "test-hooks")]
mod upgrade;
// Its sweeps fail calls and check the order of the rest, which needs the hooks.
#[cfg(feature = "test-hooks")]
mod views_sweep;

/// Every test file is a module here: with `autotests = false` Cargo builds no target from a file
/// of `tests/` that no `mod` line names, and its tests would never run (jj's
/// `no_forgotten_test_files`). Directories (`support/`, `snapshots/`, …) are passed over, and so
/// are the targets of their own that `Cargo.toml`'s `[[test]]` entries name, `all.rs` itself
/// among them.
#[test]
fn every_test_file_is_a_module_of_all_rs() {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let names: Vec<String> = std::fs::read_dir(tests)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let files: Vec<&str> = names.iter().map(String::as_str).collect();
    // Read as the test runs: the manifest is outside `tests/`, where the Rattle build lets no
    // `include_str!` reach.
    let manifest = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
    )
    .unwrap();
    let forgotten = undeclared(&files, include_str!("all.rs"), &manifest);
    assert!(
        forgotten.is_empty(),
        "no `mod` line of tests/all.rs names {forgotten:?} in tests/, so Cargo never builds them"
    );
}

/// The files of `files`, the names in `tests/`, that Cargo builds no test from: those ending in
/// `.rs` that no `mod` line of `all_rs` names and no `[[test]]` entry of `manifest` builds on
/// its own (an entry without a `path` builds `tests/<name>.rs`).
fn undeclared<'a>(files: &[&'a str], all_rs: &str, manifest: &str) -> Vec<&'a str> {
    let declared: Vec<&str> = all_rs
        .lines()
        .filter_map(|line| line.strip_prefix("mod ")?.strip_suffix(';'))
        .collect();
    let mut own = Vec::new();
    let mut in_test = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_test = line == "[[test]]";
        } else if in_test
            && let Some(name) = line
                .strip_prefix("name = \"")
                .and_then(|n| n.strip_suffix('"'))
        {
            own.push(name);
        }
    }
    let forgotten = |module: &str| !declared.contains(&module) && !own.contains(&module);
    (files.iter().copied())
        .filter(|file| file.strip_suffix(".rs").is_some_and(forgotten))
        .collect()
}

/// The check itself: it finds a file that no `mod` line names, however nearly one does (in a
/// comment) and whatever else builds from the name (a bench, the package), and passes over a
/// module, one under a `cfg`, a target of its own and a directory.
#[test]
fn the_test_file_check_finds_a_forgotten_file() {
    let all_rs = "mod a;\n#[cfg(feature = \"x\")]\nmod b;\n// mod c;\n";
    let manifest = "[package]\nname = \"pkg\"\n\n[[test]]\nname = \"all\"\n\n[[test]]\n\
                    name = \"proof\"\n\n[[bench]]\nname = \"d\"\n";
    let files = [
        "all.rs",
        "a.rs",
        "b.rs",
        "c.rs",
        "d.rs",
        "pkg.rs",
        "proof.rs",
        "support",
        "snapshots",
    ];
    assert_eq!(
        undeclared(&files, all_rs, manifest),
        ["c.rs", "d.rs", "pkg.rs"]
    );
}
