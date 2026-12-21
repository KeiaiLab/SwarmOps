#!/usr/bin/env bash
# Same steps as `just check`, for machines without `just`; every step that resolves
# dependencies runs `--locked`, so a stale Cargo.lock fails here instead of being rewritten.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo fmt --manifest-path fuzz/Cargo.toml --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo clippy --locked --workspace --lib --bins --all-features -- -D warnings -D clippy::unwrap_used -D clippy::missing_assert_message -D clippy::mod_module_files -D clippy::rc_buffer
# `test_hooks` exists only without the feature, so the all-features run above compiles it to
# nothing: this step lints it, and the library crates it builds, without the feature.
cargo clippy --locked -p swarmops-cli --test test_hooks -- -D warnings
cargo clippy --locked --manifest-path fuzz/Cargo.toml --all-targets -- -D warnings
# bench/compare is not built here, but a stale lockfile of it fails here all the same.
cargo metadata --locked --format-version 1 --manifest-path bench/compare/Cargo.toml >/dev/null
# rattle/expand/diff, which `just rattle-expand-check` builds, the same.
cargo metadata --locked --format-version 1 --manifest-path rattle/expand/diff/Cargo.toml >/dev/null
# `--all-features` turns on the test hooks the crash tests drive; the release run of
# `test_hooks` is built without them, as `cargo build --release` is, and checks it ignores them.
# That test exists only without the feature, so it must run: a build that turns the feature on
# all the same fails here. Its nextest run keeps the default profile, so that under
# `NEXTEST_PROFILE=ci` its report does not replace the workspace run's JUnit report.
if cargo nextest --version >/dev/null 2>&1; then
  cargo nextest run --locked --workspace --all-features --no-tests=warn
  cargo nextest run --locked --profile default --release -p swarmops-cli --test test_hooks --no-tests=fail
else
  cargo test --locked --workspace --all-features
  hooks=$(cargo test --locked --release -p swarmops-cli --test test_hooks 2>&1) || { echo "$hooks"; exit 1; }
  echo "$hooks"
  grep -q "test result: ok. 1 passed" <<<"$hooks" || {
    echo "check: test_hooks ran no test: is the test-hooks feature on in a release build?" >&2
    exit 1
  }
fi
# `--version` in a build stamped with SWARMOPS_BUILD_COMMIT, each pin required to run, and a
# malformed one refused; target/debug's binaries are linked again unstamped after.
python3 -I scripts/check-stamped.py
# This repository's checks, listed by the build under test in the directory form: a
# .swarmops/checks.toml that does not parse fails here. Then linted by the same build: a need that
# names no check, an input pattern that matches no path or a directory the tree lacks fails too.
cargo run --locked --quiet -p swarmops-cli --bin swarmops --all-features -- --human check list --dir .
cargo run --locked --quiet -p swarmops-cli --bin swarmops --all-features -- --human check lint --dir .
# Both doc runs write to a fresh directory below the target directory, removed on exit, as in
# `just check`; the step refuses a target directory that is empty, not absolute or the root
# however written, such as `//`, which scripts/test-doc-clean.py shows. Twice: the second run,
# with every feature on, also renders and link-checks the test-hooks code.
python3 -I scripts/test-doc-clean.py
(target="$(cargo metadata --locked --format-version 1 --no-deps | python3 -I -c 'import json, os, sys; t = json.load(sys.stdin)["target_directory"]; n = os.path.normpath(t); print(n if os.path.isabs(t) and n.strip("/") else "")')"; case "$target" in /?*) ;; *) echo "check: cargo metadata gave no absolute target directory below /; no doc run" >&2; exit 1 ;; esac; \
  doc="$(mktemp -d "$target/doc-run.XXXXXX")" || exit 1; trap 'rm -rf "$doc"' EXIT; \
  export CARGO_TARGET_DIR="$doc" CARGO_BUILD_BUILD_DIR="$target"; \
  RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --document-private-items && \
  RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --document-private-items \
  --all-features)
cargo deny --locked check
# The fuzz crate's lockfile too, which the fuzz clippy step builds; its one license exception is
# in fuzz/deny.exceptions.toml.
cargo deny --locked --manifest-path fuzz/Cargo.toml --config deny.toml check
# THIRD-PARTY-LICENSES, the notices the release archives carry, still matches Cargo.lock.
python3 -I scripts/third-party-licenses.py --check
# The one-line installer against a fake release on 127.0.0.1, and the .deb and .rpm packer
# against fake release archives, both offline.
python3 -I scripts/test-install.py
python3 -I scripts/test-packages.py
# `just rattle-dist`'s packer against fake programs: the archive's layout, what its notices say
# the Rattle build needs and holds, and the .deb the packer above makes of it; offline.
python3 -I scripts/test-rattle-dist.py
# The public Markdown: its links and anchors resolve, and it carries no host path or tool
# attribution; the selftest first shows that each rule still finds what it is for.
python3 -I scripts/check-docs.py selftest
python3 -I scripts/check-docs.py
# The benchmark gate (`just bench`) still finds each kind of failure it is for.
python3 -I scripts/bench-gate.py selftest
# The release cut's golden check (`just golden-frozen`) still catches a changed, a deleted
# golden file and an unresolvable tag.
python3 -I scripts/golden-frozen.py selftest
# `just release-marks` still gives each release the marks its rules say, and runs gh as it
# should: against a stand-in for gh, with no network.
python3 -I scripts/release-marks.py selftest
# The tree takes no form the Rattle build (rattle/) refuses past rattle/guard-allowed.txt; the
# Rattle build itself is `just rattle`, a check of its own.
python3 -I scripts/rattle-guard.py selftest
python3 -I scripts/rattle-guard.py
# devspace.yaml stays inside swarmops-dev (the surface gate; the chart guard is `just dev-check`).
sh scripts/gates/devspace_surface.sh devspace.yaml packaging/helm/swarmops-dev/values-dev.yaml
