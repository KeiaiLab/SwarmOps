set shell := ["bash", "-euo", "pipefail", "-c"]

# The ignored switches that rewrite or rebuild fixtures on purpose: every suite leaves them out.
fixture_switches := 'not test(regenerate_golden) and not test(regenerate_git_fixtures) ' + \
    'and not test(check_git_fixtures)'

# The measurement cases on 12,000 or 13,000 commits or 12,000 changesets: `remote_perf`'s six,
# `serve_perf`'s six, `intake_perf`'s three (`commits_beside_an_import`, its control lane
# `committers_alone` and `import_memory`), `serve_load`'s two and the workspace's checked land;
# and G4's landing lanes (`landing::perf::landing_under_load`, four lanes of 2 minutes, about 9 to
# 11 minutes in all), and the continuous-sync lane (`sync_load::sync_keeps_pace_with_landing`, 50
# agents for 10 minutes beside a syncer), past half the ci-slow kill; and the M19 design §8.4's
# four large workspace cases (the sparse workspace of a 1,000,000-file tree, the status of 500,000
# files, 50 creates at once, the update across 1,000 lands), each sized under half the ci-perf kill;
# and A22's landing queue (`queue_perf::perf::fifty_entries_with_thirty_second_checks`, 50
# processes each enqueuing and waiting, a check of 30 s, about 2 minutes); and three that judge a
# time and so need the optimized build their bounds are set for: the 200,000-commit reads
# (`history::reads_at_200k_meet_the_targets`, unoptimized its 100-step walk takes about 40 ms
# against a 10 ms bound, on every commit), the lookups on a wide history
# (`index::index_on_wide_history_is_fast`) and the upgrade of a large journal
# (`upgrade::the_upgrade_of_a_large_journal_is_measured`).
# `check-ci-slow` leaves them out, `check-ci-perf` runs them, `check-slow` runs them optimized.
# swarmops-core's `supply_chain` tests fail a case `check-ci-slow` leaves out that no scheduled
# job runs optimized and one at a time.
ci_perf_cases := \
    'test(=remote_perf::clone_cost_on_12000_commits) | ' + \
    'test(=remote_perf::fetch_and_push_scale_with_history) | ' + \
    'test(=remote_perf::fetch_phases_scale_with_history) | ' + \
    'test(=remote_perf::sync_of_one_land_on_12000_commits) | ' + \
    'test(=remote_perf::sync_phases_scale_with_history) | ' + \
    'test(=remote_perf::first_sync_phases) | ' + \
    'test(/^serve_perf::/) | ' + \
    'test(/^intake_perf::/) | ' + \
    'test(/^serve_load::/) | ' + \
    'test(=landing::perf::landing_under_load) | ' + \
    'test(=sync_load::sync_keeps_pace_with_landing) | ' + \
    'test(=ws_processes::perf::perf_checked_land_overhead_on_12000_changesets) | ' + \
    'test(=ws_processes::perf::perf_sparse_workspace_of_1000000_files) | ' + \
    'test(=ws_processes::perf::perf_status_of_500000_files) | ' + \
    'test(=ws_processes::perf::perf_fifty_creates_at_once) | ' + \
    'test(=ws_processes::perf::perf_update_across_1000_lands) | ' + \
    'test(=queue_perf::perf::fifty_entries_with_thirty_second_checks) | ' + \
    'test(=format3_perf::commits_1m_next_decile) | ' + \
    'test(=scale_perf::fixture_next_part) | ' + \
    'test(=history::reads_at_200k_meet_the_targets) | ' + \
    'test(=index::index_on_wide_history_is_fast) | ' + \
    'test(=upgrade::the_upgrade_of_a_large_journal_is_measured)'

# The cases only `perf` runs, excluded from `check-slow` and `check-ci-slow` (and not in
# `ci_perf_cases`): `format3_perf::a5_verdict` reads the ten deciles of
# `commits_1m_next_decile`, which `perf` calls ten times in a row and the weekly run once, so
# that anywhere else it fails on fewer than ten lines (the M20 plan, A7).
# `commits_1m_next_decile` itself asserts only what it ran and stays runnable everywhere.
perf_recipe_only := 'test(=format3_perf::a5_verdict)'

# The two 32-process contention measurements (`thirty_two_processes_*`), which `just perf` runs,
# store and CLI each in a step of its own: each takes minutes of fsync'd work on this host, and
# their assertions (no `Busy`) assume a disk at most about a third slower than its own. Not in
# `perf_recipe_only`: `perf` runs that filter in swarmops-cli alone.
perf_contention := 'test(thirty_two_processes)'

# What `check-slow` and `check-ci-slow` leave out of their unoptimized run.
perf_skips := '(' + ci_perf_cases + ') | ' + perf_recipe_only + ' | ' + perf_contention

# A bare `just` runs `check`, the definition of done.
default: check

# The fuzz crate is a workspace of its own, built with nightly by `just fuzz`; stable formats
# and lints it here. Its clippy step runs libfuzzer-sys's build script, which compiles
# libFuzzer's C++ sources: on a cold cache it needs a C++ compiler (`c++`). `--all-features`
# turns on `test-hooks`, the five `SWARMOPS_TEST_*` hooks (`CRASH_AT`, `FS_CALLS`, `FAIL_AT`,
# `ORDER_CHECK`, `NOW`); the release run of `test_hooks` after it is built without the feature,
# as `cargo build --release` is, and checks that it ignores them.
# That test exists only without the feature, so `--no-tests=fail` fails a build that turns it
# on all the same. The all-features clippy run compiles that test to nothing, so the clippy
# step after it lints it, and the library crates it builds, without the feature. The check after
# that builds every target without the feature, as `just perf` and the benches do, so that a test
# that needs the hooks and is not gated on them fails here, not in the perf run. The docs run
# twice: as `cargo doc` builds by default, and with `--all-features`, which renders and
# link-checks the code behind `test-hooks` (the order checker and the fault doubles) that the
# first run leaves out. A doc of the default build cannot link to that code, or the first run
# fails. Both write to a fresh directory below the target directory, removed on exit, and build
# in the shared one: rustdoc keeps stale entries in the search index it merges into, which on
# CI's kept target directories reached 192 MB, 6 to 8 minutes a doc run, and a removal of a shared
# doc directory, outside cargo's build lock, would race another gate on the same target. The
# step refuses a target directory that is empty, not absolute or the root however written, such
# as `//` (scripts/test-doc-clean.py).
# Every step that resolves dependencies runs `--locked`: a Cargo.lock (either
# workspace's) that the manifests no longer match fails the gate instead of being rewritten.
# bench/compare's lockfile, which the recipe does not build, is resolved `--locked` too
# (`cargo metadata`, no build), so a dependency change that leaves it stale fails every push,
# not the weekly run; so is rattle/expand/diff's, the comparison `just rattle-expand-check` runs.
# `cargo deny` checks both lockfiles the recipe builds, with deny.toml: the fuzz crate's too,
# whose build scripts the fuzz clippy step runs (its one license exception is in
# fuzz/deny.exceptions.toml). swarmops-core's `supply_chain` tests fail a recipe, script or
# workflow job that builds a workspace no `cargo deny` checks.
# The last step fails when THIRD-PARTY-LICENSES, the notices of the third-party crates that the
# release archives carry, no longer matches Cargo.lock, the licenses deny.toml allows and the
# crates' packages: `python3 -I scripts/third-party-licenses.py` writes it again.
# CI (.github/workflows/ci.yml) runs this recipe with `NEXTEST_PROFILE=ci`; the release run
# keeps the default profile, so that its one-test report does not replace the JUnit report of
# the workspace run in target/nextest/ci/.
# .swarmops/checks.toml declares the report target/nextest/ci/junit.xml, below the tree, which
# `check run` reads into findings only if this run wrote it, so that a report a failed build left
# from before reads as stale. nextest 0.9.151 writes it there whatever `CARGO_TARGET_DIR` says;
# for a nextest that writes it below a `CARGO_TARGET_DIR` elsewhere instead (ci.yml's "Collect
# the JUnit report" step copies it from there), the workspace run, pass or fail, copies its
# profile's report from there into the tree when it is newer than the tree's, its times kept
# (`cp -p`), and then exits with nextest's status. A target directory set in cargo's own
# configuration is not looked in, and the default profile writes no report.
# scripts/check-stamped.py builds swarmops-cli with `SWARMOPS_BUILD_COMMIT` set, and again with
# `SWARMOPS_BUILD_CHANNEL=release`, which no other step does: the `version` tests and each
# `--version` pin with a fixed commit and as a release's build, every filter required to match a
# test, then a malformed commit, a channel that is none and the two together, whose builds must
# fail; last it links target/debug's `swarmops` and `so` again without either. Each value
# rebuilds that crate alone, incrementally.
# That build, the build under test, then lists this repository's checks in the directory form
# (`check list --dir .`, M30): a .swarmops/checks.toml that does not parse fails the gate here,
# its E_CHECK_FILE line in the log. It then lints them (`check lint --dir .`, M30-16): a need
# that names no check, an input pattern that matches no path or a directory the tree lacks fails
# the gate the same way, each fault named in the message. The nextest step runs the same lint
# (`check::this_repository_s_check_file_lints_clean`), so a fault shows in the test run too. That the file is there and names the six checks is the
# nextest step's to fail: `check::this_repository_s_checks_are_its_recipes` lists it in the same
# form and pins the names, so a file deleted or moved back to workspaces.json fails that test.
# Then scripts/test-install.py runs the one-line installer against a fake release on 127.0.0.1,
# offline, and checks that web/public/install.sh is the same file; scripts/test-packages.py packs
# fake release archives with scripts/packages.py and reads the .deb and .rpm back, offline;
# scripts/test-rattle-dist.py packs fake programs as `rattle-dist` does and reads the archive back.
# Then scripts/bench-gate.py's selftest shows that the benchmark gate still finds what it is for,
# scripts/repo-settings.py's that each rule over .github/repo-settings.json does, offline, and
# scripts/golden-frozen.py's that the release cut's golden check (`golden-frozen`) still does.
# Then scripts/release-marks.py's shows that `release-marks` still gives each release the marks
# its rules say, and runs gh as it should, against a stand-in for gh and offline.
# Last, scripts/rattle-guard.py holds the tree to what the Rattle build (rattle/) takes, with no
# Rattle at hand: a form Rattle refuses, past the uses rattle/guard-allowed.txt lists, fails here.
# The Rattle build itself is `just rattle`, a check of its own.
# `so check run --dir . --stage before-land` (M31) runs this recipe and `check-compare`, the two
# before-land checks of .swarmops/checks.toml, one after the other, each with a log of its own.
# The definition of done: fmt, clippy, tests, hook proof, docs, deny, notices, script checks.
check:
    cargo fmt --all --check
    cargo fmt --manifest-path fuzz/Cargo.toml --check
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
    cargo clippy --locked --workspace --lib --bins --all-features -- -D warnings \
        -D clippy::unwrap_used -D clippy::missing_assert_message -D clippy::mod_module_files \
        -D clippy::rc_buffer
    cargo clippy --locked -p swarmops-cli --test test_hooks -- -D warnings
    cargo check --locked --workspace --all-targets
    cargo clippy --locked --manifest-path fuzz/Cargo.toml --all-targets -- -D warnings
    cargo metadata --locked --format-version 1 --manifest-path bench/compare/Cargo.toml >/dev/null
    cargo metadata --locked --format-version 1 --manifest-path rattle/expand/diff/Cargo.toml >/dev/null
    status=0; cargo nextest run --locked --workspace --all-features --no-tests=warn || status=$?; \
        profile="${NEXTEST_PROFILE:-default}"; \
        made="${CARGO_TARGET_DIR:-target}/nextest/$profile/junit.xml"; \
        kept="target/nextest/$profile/junit.xml"; \
        if [ -f "$made" ] && ! [ "$made" -ef "$kept" ] && [ "$made" -nt "$kept" ]; then \
            mkdir -p "${kept%/*}" && cp -p "$made" "$kept" \
            || echo "check: the JUnit report could not be copied to $kept" >&2; fi; \
        exit "$status"
    cargo nextest run --locked --profile default --release -p swarmops-cli --test test_hooks \
        --no-tests=fail
    python3 -I scripts/check-stamped.py
    cargo run --locked --quiet -p swarmops-cli --bin swarmops --all-features -- --human check list --dir .
    cargo run --locked --quiet -p swarmops-cli --bin swarmops --all-features -- --human check lint --dir .
    python3 -I scripts/test-doc-clean.py
    (target="$(cargo metadata --locked --format-version 1 --no-deps | python3 -I -c 'import json, os, sys; t = json.load(sys.stdin)["target_directory"]; n = os.path.normpath(t); print(n if os.path.isabs(t) and n.strip("/") else "")')"; case "$target" in /?*) ;; *) echo "check: cargo metadata gave no absolute target directory below /; no doc run" >&2; exit 1 ;; esac; \
        doc="$(mktemp -d "$target/doc-run.XXXXXX")" || exit 1; trap 'rm -rf "$doc"' EXIT; \
        export CARGO_TARGET_DIR="$doc" CARGO_BUILD_BUILD_DIR="$target"; \
        RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --document-private-items && \
        RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --document-private-items \
        --all-features)
    cargo deny --locked check
    cargo deny --locked --manifest-path fuzz/Cargo.toml --config deny.toml check
    python3 -I scripts/third-party-licenses.py --check
    python3 -I scripts/test-install.py
    python3 -I scripts/test-packages.py
    python3 -I scripts/test-rattle-dist.py
    python3 -I scripts/check-docs.py selftest
    python3 -I scripts/check-docs.py
    python3 -I scripts/bench-gate.py selftest
    python3 -I scripts/repo-settings.py selftest
    python3 -I scripts/golden-frozen.py selftest
    python3 -I scripts/release-marks.py selftest
    python3 -I scripts/rattle-guard.py selftest
    python3 -I scripts/rattle-guard.py
    sh scripts/gates/devspace_surface.sh devspace.yaml packaging/helm/swarmops-dev/values-dev.yaml

# The release cut (.github/workflows/release.yml) runs this: every golden file of the previous
# release tag (the hash contract's, FORMAT 3's confirmed ones; not `golden3/provisional/`) is
# still present and byte-identical, so a released byte layout never changes in place (the FORMAT 3
# design, amendment G8). An unresolvable tag fails; a tag without the paths passes. Without an
# argument the previous release is the newest `v*` tag merged into HEAD that is not HEAD's own.
# The released golden files are unchanged since the previous release tag (or `tag`).
golden-frozen tag="":
    python3 -I scripts/golden-frozen.py check {{ tag }}

# RELEASE.md's step 9 runs this once the release is checked. A build that updates itself installs
# the latest release only when the release holds the file `auto-update-from-<major>.<minor>` of
# the build's minor line; the script works out from CHANGELOG.md's headings which lines release
# `version` (X.Y.Z, no `v`) gets that file for, and prints each line with the reason, marked or
# withheld. Without an argument more it runs no gh and writes nothing. `--upload` puts the files
# on the release vX.Y.Z with gh and checks that the release then holds exactly those;
# `--withdraw` removes every such file from it, which stops the release from being installed
# automatically.
# Says which builds may install release `version` automatically; `--upload` uploads its marks.
release-marks version *args:
    python3 -I scripts/release-marks.py marks {{ version }} {{ args }}

# The test hooks are on (`--all-features`), as in `just check`. The ignored switches that rewrite
# or rebuild fixtures on purpose (`regenerate_golden`, `regenerate_git_fixtures`,
# `check_git_fixtures`) are left out.
# The measurement cases (`ci_perf_cases`) run in a second, optimized run: they are sized for
# optimized builds, and unoptimized on 2026-11-08 `serve_load::served_traffic_under_load` ran past
# 13,300 s and `landing::perf::landing_under_load` failed its 30 s land bound. Both runs go; either
# failing fails the recipe.
# Slow suite: more proptest cases plus the ignored tests (multi-process, crash, perf-ratio).
check-slow:
    #!/usr/bin/env bash
    set -uo pipefail
    status=0
    PROPTEST_CASES=2000 cargo nextest run --locked --workspace --all-features --run-ignored all \
        -E '{{ fixture_switches }} and not ({{ perf_skips }})' || status=1
    PROPTEST_CASES=2000 cargo nextest run --locked --release --workspace --all-features \
        --run-ignored all --no-tests=fail -E '({{ ci_perf_cases }}) and {{ fixture_switches }}' \
        || status=1
    exit "$status"

# `check-slow`'s unoptimized run alone: without the two 32-process contention measurements
# (`perf_contention`), far too heavy a load for a 2-vCPU hosted runner, and without the
# measurement cases (`ci_perf_cases`), most of which need a longer kill than the `ci-slow`
# profile's 20 minutes: in the Scheduled run of 2026-10-28 on `c7baf861` four ran into it and the
# other five took 775 to 912 s, and three take over 20 minutes even optimized; `check-ci-perf`
# runs them under a profile of their own. The crash sweeps and the other ignored tests stay. CI
# runs it with `NEXTEST_PROFILE=ci-slow` (.config/nextest.toml).
# The weekly CI slow suite (scheduled.yml): check-slow's unoptimized run.
check-ci-slow:
    PROPTEST_CASES=2000 cargo nextest run --locked --workspace --all-features --run-ignored all \
        -E '{{ fixture_switches }} and not ({{ perf_skips }})'

# `ci_perf_cases` optimized and one at a time (`--no-capture`), as `perf` runs them, printing their
# `remote-perf: `, `serve-perf: `, `intake-perf: `, `serve-load: `, `landing-perf: `, `sync-load: `
# `ws-perf: ` and `queue-perf: ` lines. They assert what they ran, never its time, but for the
# queue's bound on a hold of `meta/lock` (1 s: a hold that long would span a check).
# Measured optimized on this host: the clone cost 850.5 s and `serve_perf`'s three 1,599.3 to
# 1,650.0 s (docs/perf.md, "v0.7.0"), the other four `remote_perf` cases 346.0 to 389.5 s in the
# same window, the checked land 313.5 s in v0.5.0's; 7,541.4 s in all before the M17 cases, whose
# measured times docs/perf.md "M17 baselines" and "M17-8b" record. No match fails.
# scheduled.yml runs it weekly under the heavy lock, with `NEXTEST_PROFILE=ci-perf`.
# The weekly CI measurement cases (scheduled.yml): what check-ci-slow leaves out, optimized.
check-ci-perf:
    SWARMOPS_SCALE=1 cargo nextest run --locked --release --workspace --all-features \
        --run-ignored all --no-tests=fail -E '{{ ci_perf_cases }}' --no-capture

# The git fixtures (crates/swarmops-testkit/git-fixtures/): every script run again by the git
# that git-fixtures/GIT_VERSION declares (`SWARMOPS_GIT` names the binary; any other version is
# refused unless `SWARMOPS_GIT_FIXTURES_ANY_GIT=1`), and its archive and manifest rewritten,
# byte for byte the same when nothing changed. Review the diff, and commit it with the scripts.
# Rebuilds the git fixtures' archives from their scripts, with the declared git.
git-fixtures:
    SWARMOPS_REGEN_GIT_FIXTURES=1 cargo nextest run --locked -p swarmops-testkit \
        --run-ignored ignored-only -E 'test(regenerate_git_fixtures)' --no-capture

# The criterion benches, with cargo's full output (`perf` prints only their summary lines).
bench-run:
    cargo bench --locked --workspace

# scripts/bench-gate.py fails on a median over 20 % above its baseline, a listed bench without an
# estimate, an estimate neither listed nor skipped for a reason, or no estimate at all. Criterion
# writes under CARGO_TARGET_DIR, where the CI runners build; the old results go first, so that the
# gate never reads a bench this run did not measure. Run it in a quiet window, under the heavy lock.
# The benchmark gate: a fresh `bench-run`, its medians against bench/thresholds.toml.
bench: _bench-fresh bench-run
    python3 -I scripts/bench-gate.py check "${CARGO_TARGET_DIR:-target}/criterion" \
        bench/thresholds.toml

# Removes the criterion results of earlier runs (`bench`'s first step).
_bench-fresh:
    rm -rf -- "${CARGO_TARGET_DIR:-target}/criterion"

# The window rule a measurement waits for, so that each gated run applies the same one: the
# 1-minute load average under `load1` and the 5-minute under `load5`, both held for `hold`
# seconds, and no CI job on the host (no `Runner.Worker` process), read from /proc every 10 s for
# at most `wait` seconds. The defaults are the gate docs/perf.md's "M19 baselines" waited for
# (the M19 design §2: under 6 held a minute, 30 minutes at most); "D2 baseline"'s is
# `just quiet-window 2 6 300`. It prints each reading, then the end load; it exits 1 when the
# window never came, so that in `just quiet-window && just perf` the measurement is skipped with
# its load printed.
# Waits for a quiet host (load and CI jobs) before a measurement; exits 1 if none came.
quiet-window load1="6" load5="inf" hold="60" wait="1800":
    #!/usr/bin/env -S python3 -I
    import os
    import sys
    import time

    LOAD1, LOAD5 = float("{{ load1 }}"), float("{{ load5 }}")
    HOLD, WAIT = float("{{ hold }}"), float("{{ wait }}")
    PERIOD = 10
    RUNNER = "Runner.Worker"

    def comm(pid):
        """The process's name; "" once it has gone."""
        try:
            with open(f"/proc/{pid}/comm") as f:
                return f.read().strip()
        except OSError:
            return ""

    def reading():
        """The 1-, 5- and 15-minute load averages and whether a CI job runs."""
        with open("/proc/loadavg") as f:
            loads = [float(x) for x in f.read().split()[:3]]
        ci = any(comm(p) == RUNNER for p in os.listdir("/proc") if p.isdigit())
        return loads, ci

    # 1. Read until the rule has held for `hold` seconds, or `wait` has run out.
    start = time.monotonic()
    quiet_since = None
    while True:
        (one, five, fifteen), ci = reading()
        now = time.monotonic()
        quiet = one < LOAD1 and five < LOAD5 and not ci
        quiet_since = (quiet_since if quiet_since is not None else now) if quiet else None
        print(f"quiet-window: {now - start:.0f} s: load {one} {five} {fifteen}, CI job: "
              f"{'yes' if ci else 'no'}", flush=True)
        if quiet and now - quiet_since >= HOLD:
            break
        if now - start >= WAIT:
            print(f"quiet-window: no window in {WAIT:.0f} s; measure nothing", file=sys.stderr)
            sys.exit(1)
        time.sleep(min(PERIOD, max(0.0, start + WAIT - now)))

    # 2. The window came: the load the measurement starts at.
    print(f"quiet-window: held {now - quiet_since:.0f} s; end load {one} {five} {fifteen}")

# Optimized, for a quiet window: the 32-process store-level contention test, the 32-process
# CLI contention test at the spec's 32 x 1,000 commits (SWARMOPS_TEST_CLI_CONTENTION_COMMITS
# sets another count), the git remotes' cases (`remote_perf`, against a loopback remote), then
# every store bench. Prints only their summary lines (the
# store-level test's by their shape, without its per-child JSON lines) and the load average
# between them; target/perf/ keeps the full output. docs/perf.md records what they print.
# The M5 workspace cases (ws_processes::perf::*: the 50,000-file tree's status, edits, commits
# and update, the 10,000-file create, the checked land on 12,000 changesets; M19's sparse
# workspace of a 1,000,000-file tree, status of 500,000 files, 50 creates at once and update
# across 1,000 lands, their stores under the bench directory) print `ws-perf: ` lines. The
# served-load cases (`serve_load::*`: 50 git clients through `serve` beside 50 landing agents
# and against git's own server, 10 minutes each) print `serve-load: ` lines.
# The intake cases (`intake_perf::*`: the import beside 8 committers, the committers alone,
# the import's memory alone) print `intake-perf: ` lines.
# The landing queue's case (`queue_perf::perf::fifty_entries_with_thirty_second_checks`: 50
# processes each enqueue and wait, the check 30 s) prints `queue-perf: ` lines.
# The continuous-sync lane (`sync_load::sync_keeps_pace_with_landing`: 50 agents at 20 lands/s
# for 10 minutes beside one syncer, the remote's lag read every second) prints `sync-load: `
# lines.
# The CLI contention test and G4's landing measurement (`landing::perf::landing_under_load`,
# open loop: one land per agent every 2 s for 120 s) run at 32 and at 50 processes
# (`SWARMOPS_PERF_PROCESSES` lists others; the landing store under the bench directory), and
# G2's commit bench (`swarmops-repo`'s
# `commit_latency`: with and without syncs) runs, then G9's (`swarmops-ws`'s `ws_commit`: the
# workspace's files unsynced, the hashing apart) last.
# The M1, M13 and M5 measurements in one go: both 32-process contention tests, the remote
# cases, the workspace cases, then the store benches.
perf:
    #!/usr/bin/env bash
    set -uo pipefail
    mkdir -p target/perf
    status=0
    export SWARMOPS_TEST_CLI_CONTENTION_COMMITS="${SWARMOPS_TEST_CLI_CONTENTION_COMMITS:-1000}"
    load() { echo "perf: load average $1: $(cut -d' ' -f1-3 /proc/loadavg)"; }
    load before
    cargo nextest run --locked --release -p swarmops-store --run-ignored ignored-only --test all \
        -E 'test(/^contention::/)' --no-capture 2>&1 | tee target/perf/store-contention.log \
        | grep --line-buffered -E -e '^[0-9]+ processes x ' \
        -e '^  (wall |transaction:|lock wait |child total time:|journal:|uncontended )'
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    for n in ${SWARMOPS_PERF_PROCESSES:-32 50}; do
        SWARMOPS_TEST_CLI_CONTENTION_CHILDREN="$n" cargo nextest run --locked --release \
            -p swarmops-cli --run-ignored ignored-only --test all -E 'test(/^contention::/)' \
            --no-capture 2>&1 | tee "target/perf/contention-$n.log" \
            | grep --line-buffered '^contention: '
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
        load between
    done
    bench_dir="${SWARMOPS_BENCH_DIR:-$HOME/.local/state/swarmops-bench}"
    mkdir -p "$bench_dir"
    for n in ${SWARMOPS_PERF_PROCESSES:-32 50}; do
        TMPDIR="$bench_dir" SWARMOPS_TEST_CLI_LANDING_LANDERS="$n" cargo nextest run --locked \
            --release -p swarmops-cli --run-ignored ignored-only --test all \
            -E 'test(=landing::perf::landing_under_load)' --no-capture 2>&1 \
            | tee "target/perf/landing-$n.log" | grep --line-buffered '^landing-perf: '
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
        load between
    done
    cargo nextest run --locked --release -p swarmops-cli --all-features --run-ignored ignored-only \
        -E 'test(/^remote_perf::/)' --no-capture 2>&1 | tee target/perf/remote.log \
        | grep --line-buffered '^remote-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo nextest run --locked --release -p swarmops-cli --all-features --run-ignored ignored-only \
        -E 'test(/^serve_perf::/)' --no-capture 2>&1 | tee target/perf/serve.log \
        | grep --line-buffered '^serve-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo nextest run --locked --release -p swarmops-cli --all-features --run-ignored ignored-only \
        -E 'test(/^intake_perf::/)' --no-capture 2>&1 | tee target/perf/intake.log \
        | grep --line-buffered '^intake-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo nextest run --locked --release -p swarmops-cli --all-features --run-ignored ignored-only \
        -E 'test(/^serve_load::/)' --no-capture 2>&1 | tee target/perf/serve-load.log \
        | grep --line-buffered '^serve-load: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo nextest run --locked --release -p swarmops-cli --all-features --run-ignored ignored-only \
        -E 'test(=sync_load::sync_keeps_pace_with_landing)' --no-capture 2>&1 \
        | tee target/perf/sync-load.log | grep --line-buffered '^sync-load: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo nextest run --locked --release -p swarmops-cli --all-features --run-ignored ignored-only \
        -E 'test(/^ws_processes::perf::/)' --no-capture 2>&1 | tee target/perf/ws.log \
        | grep --line-buffered '^ws-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    # A22's landing queue: 50 processes, a check of 30 s, the store under the bench directory.
    TMPDIR="$bench_dir" cargo nextest run --locked --release -p swarmops-cli --all-features \
        --run-ignored ignored-only \
        -E 'test(=queue_perf::perf::fifty_entries_with_thirty_second_checks)' --no-capture 2>&1 \
        | tee target/perf/queue.log | grep --line-buffered '^queue-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    # M20's FORMAT 3 cases (`format3_perf::*`): the scale fixture's parts until its line says
    # whole (at most n calls, n from the first line), G18's lock hold on 1,000,000 records, A1's
    # commit cost, the 200,000-changeset upgrade, then A7's ten deciles and A5's verdict. A line
    # `... not run` is a failure: a case that did not run is no measurement.
    fixture_call() {
        SWARMOPS_SCALE=1 cargo nextest run --locked --release -p swarmops-cli --all-features \
            --run-ignored ignored-only -E 'test(=scale_perf::fixture_next_part)' --no-capture 2>&1
    }
    calls=0
    : > target/perf/fixture.log
    while :; do
        fixture_call > target/perf/fixture-call.log || status=1
        cat target/perf/fixture-call.log >> target/perf/fixture.log
        line="$(grep '^scale-perf: fixture part' target/perf/fixture-call.log | tail -1)"
        echo "$line"
        case "$line" in
            *', whole') break ;;
            '') status=1; break ;;
        esac
        parts="${line##* of }"
        calls=$((calls + 1))
        [ "$calls" -lt "${parts%%,*}" ] || {
            echo "perf: the fixture is not whole after $calls calls" >&2
            status=1
            break
        }
    done
    load between
    format3_cases='test(=format3_perf::lock_hold_at_1m_records_stays_under_100ms)'
    format3_cases+=' | test(=format3_perf::commit_cost_on_1m_against_1k)'
    format3_cases+=' | test(=format3_perf::upgrade_200k_measured)'
    SWARMOPS_SCALE=1 cargo nextest run --locked --release -j 1 -p swarmops-cli --all-features \
        --run-ignored ignored-only -E "$format3_cases" --no-capture 2>&1 \
        | tee target/perf/format3.log | grep --line-buffered '^format3-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    ! grep -q 'not run' target/perf/format3.log || {
        echo "perf: a format3 case did not run" >&2
        status=1
    }
    load between
    : > target/perf/format3-deciles.log
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        cargo nextest run --locked --release -p swarmops-cli --all-features \
            --run-ignored ignored-only -E 'test(=format3_perf::commits_1m_next_decile)' \
            --no-capture 2>&1 \
            | tee -a target/perf/format3-deciles.log | grep --line-buffered '^format3-perf: '
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    done
    load between
    cargo nextest run --locked --release -p swarmops-cli --all-features \
        --run-ignored ignored-only -E '{{ perf_recipe_only }}' --no-capture 2>&1 \
        | tee target/perf/format3-a5.log | grep --line-buffered '^format3-perf: '
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo bench --locked -p swarmops-store --bench '*' -- --output-format bencher 2>&1 \
        | tee target/perf/benches.log | grep --line-buffered -E '^(test |percentiles )'
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo bench --locked -p swarmops-repo --bench commit_latency -- --output-format bencher 2>&1 \
        | tee target/perf/commit-latency.log | grep --line-buffered -E '^(test |percentiles )'
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load between
    cargo bench --locked -p swarmops-ws --bench ws_commit -- --output-format bencher 2>&1 \
        | tee target/perf/ws-commit.log | grep --line-buffered -E '^(test |percentiles )'
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    load after
    [ "$status" -eq 0 ] || echo "perf: a step failed; target/perf/ has the full output" >&2
    exit "$status"

# The native metadata store against SQLite, redb, fjall and sled on SwarmOps' own workloads:
# bench/compare, a cargo workspace of its own that `just check` neither builds nor lints
# (SwarmOps depends on none of these databases). `--quick` is a smoke run at small sizes, under
# 2 minutes once built. The full run (the plan's sizes) waits on the disk: 3 h 18 min measured
# (2026-10-17), with W2 at about 7 ms per fdatasync, so give it a quiet host;
# `--w1-txns N --w2-txns N` scale it down. The report goes to stdout, every raw value to
# bench/compare/target/results/; docs/perf.md records it. Before it builds anything, the recipe
# checks the harness's lockfile with `cargo deny` and the harness's own policy
# (bench/compare/deny.toml), which fetches the advisory database; the run itself needs no
# network.
# The native metadata store against SQLite, redb, fjall and sled; `--quick` is a smoke run.
bench-compare *args:
    cargo deny --locked --manifest-path bench/compare/Cargo.toml --config bench/compare/deny.toml \
        check
    cargo run --release --locked --manifest-path bench/compare/Cargo.toml -- {{args}}

# bench/compare against the store's current API: `just check` resolves its lockfile but builds
# nothing of it, so an API change it no longer compiles against (a `non_exhaustive` type, say)
# would wait for the weekly run. Its lockfile under its own policy first (bans, licenses and
# sources: an advisory for a crate only bench/compare uses turns the weekly run and
# `bench-compare` red, as CONTRIBUTING.md says, not every push), then every target compiled, run
# nothing; CI runs it after `just check`. The first build is about 100 crates, SQLite's C
# sources included; later ones are incremental.
# Checks that bench/compare still compiles, its lockfile under its own cargo-deny policy.
check-compare:
    cargo deny --locked --manifest-path bench/compare/Cargo.toml --config bench/compare/deny.toml \
        check bans licenses sources
    cargo check --locked --manifest-path bench/compare/Cargo.toml --all-targets

# The Rattle build (rattle/README.md), the reference build of this repository: every crate compiled
# with Rattle, with no proofs, the programs linked and every test run over them. It needs
# x86-64 Linux, RATTLE (a bootstrapped checkout's rattle folder) and CRATES (the outside crates'
# sources), and takes more than an hour: a check of its own, not of `check`, which
# scripts/rattle-guard.py keeps from drifting from it meanwhile.
# Builds every crate with Rattle and runs every test over it (rattle/build.sh).
rattle out="":
    bash rattle/build.sh {{out}}

# RELEASE.md, "Releasing the Rattle build": `build` is the OUT of a `rattle/build.sh OUT` that
# ended, built with `SWARMOPS_BUILD_CHANNEL=release` for a release's programs. The archive has
# the name and the layout of the release workflow's x86-64 Linux archive, with its `.sha256`
# beside it, and its THIRD-PARTY-LICENSES says first what this build needs to run (zstd's
# library and the C library, the system's) and holds (Rattle's library and its notices, the
# stand-ins), before the committed file. It reads RATTLE, as the build does, for Rattle's LICENSE
# and NOTICE; the entries are dated at the checkout's commit, or at SOURCE_DATE_EPOCH. On x86-64
# Linux it runs each packed program's `--version`. It publishes nothing.
# Packs the programs of the Rattle build in `build` as a release archive into `dist`.
rattle-dist build dist:
    python3 -I scripts/rattle-dist.py {{ quote(build / "programs") }} {{ quote(dist) }} \
        --rattle "${RATTLE:?set RATTLE to the rattle folder the build used}"

# The files the comparison of rattle/expand with the derives holds (rattle/README.md, "Derives"):
# each definition file with the real derives, and beside it the file swarmops-expand writes for
# it. The command line is crates/swarmops-cli/src/cli.rs itself, read in place.
expand_pairs := "rattle/expand/diff/serde/src/real.rs=rattle/expand/diff/serde/src/mine.rs rattle/expand/diff/serde/src/real_schema.rs=rattle/expand/diff/serde/src/mine_schema.rs crates/swarmops-cli/src/cli.rs=rattle/expand/diff/clap/src/mine.rs"

# swarmops-expand against the derives it writes out: rattle/expand/diff, a cargo workspace of its
# own that `just check` neither builds nor lints (it resolves its lockfile `--locked`). Its
# lockfile under its own policy first (rattle/expand/diff/deny.toml, every line of deny.toml),
# which fetches the advisory database. Then swarmops-expand, built by the root workspace as the
# Rattle build runs it over crates/, writes each definition file out again into a temporary
# directory, and the file beside it must be that byte for byte: none is edited by hand, and a
# change of cli.rs or of the expander shows here (`just rattle-expand-write` writes them again).
# Last the two packages' format, lints and tests, which compare what the real derives and the
# written-out impls do: serde's (every format, every input made from what the derive wrote),
# schemars' (every schema, under every setting) and clap's (every command, help screen and
# thousands of parsed lines); the tests expand each file once more themselves.
# Checks swarmops-expand against serde's, schemars' and clap's own derives (rattle/expand/diff).
rattle-expand-check:
    cargo deny --locked --manifest-path rattle/expand/diff/Cargo.toml \
        --config rattle/expand/diff/deny.toml check
    cargo build --locked --quiet -p swarmops-expand
    tmp="$(mktemp -d)" && trap 'rm -rf "$tmp"' EXIT && \
        for pair in {{expand_pairs}}; do \
            cargo run --locked --quiet -p swarmops-expand -- "${pair%%=*}" "$tmp/expanded.rs" && \
            cmp -s "$tmp/expanded.rs" "${pair#*=}" || { \
                echo "rattle-expand-check: ${pair#*=} is not what swarmops-expand writes for ${pair%%=*}; \
        just rattle-expand-write writes it again" >&2; exit 1; }; \
        done
    cargo fmt --manifest-path rattle/expand/diff/Cargo.toml --check
    cargo clippy --locked --manifest-path rattle/expand/diff/Cargo.toml --workspace --all-targets \
        --all-features -- -D warnings
    cargo test --locked --manifest-path rattle/expand/diff/Cargo.toml --workspace

# Writes each file of the comparison that swarmops-expand writes again, from the definitions
# beside it (`expand_pairs`): after a change of the expander or of cli.rs, whose comparison
# `just rattle-expand-check` then runs over what was written.
# Writes rattle/expand/diff's expanded files again with swarmops-expand.
rattle-expand-write:
    for pair in {{expand_pairs}}; do \
        cargo run --locked --quiet -p swarmops-expand -- "${pair%%=*}" "${pair#*=}" || exit 1; \
    done

# cargo-fuzz takes no `--locked`; `just check` lints the fuzz workspace with it, so a
# fuzz/Cargo.lock that has gone stale fails the gate before a fuzz build could rewrite it.
# Two corpus directories: libFuzzer writes the new inputs it finds into the first one it is
# given only, fuzz/corpus-new/<target>/ (git-ignored, kept from one run to the next, and it
# must exist), and reads the tracked fuzz/corpus/<target>/ after it as a seed that it never
# writes to, so a run leaves the tree clean. New inputs join the tracked corpus minimised by
# `cargo fuzz cmin`, as CONTRIBUTING.md says.
# `-timeout=30`: an input that runs for more than 30 s fails the run, and libFuzzer saves it
# under fuzz/artifacts/<target>/ (by default it would run for 20 minutes first).
# Needs a nightly toolchain: `rustup toolchain install nightly`. The targets are the files of
# fuzz/fuzz_targets/, which `cargo +nightly fuzz list` (from fuzz/) names.
fuzz target="codec_roundtrip":
    mkdir -p fuzz/corpus-new/{{target}}
    cd fuzz && cargo +nightly fuzz run {{target}} corpus-new/{{target}} corpus/{{target}} -- \
        -max_total_time=60 -timeout=30

# The dev pod's boundary, as ci.yml's `dev-check` job runs it: the chart guard of
# packaging/helm/swarmops-dev refuses values-dev.yaml outside swarmops-dev and production values in a
# -dev namespace, and the devspace.yaml surface gate refuses each broken copy. Needs helm.
# The dev chart's namespace guard and the devspace.yaml surface, offline.
dev-check:
    sh scripts/test-dev-chart.sh

# The website, web/: a Next.js static export (Fumadocs for /docs) that renders docs/**/*.md and
# CHANGELOG.md, written to web/out/. `npm ci` needs the npm registry, so these recipes stay out of
# `just check`; the build itself is offline once installed. .github/workflows/site.yml runs all
# three.
# Installs the website's dependencies, exactly as web/package-lock.json pins them.
web-install:
    cd web && npm ci --no-audit --no-fund

# Builds the website into web/out/: pages, search index, per-page CSP, the copied installer.
web-build:
    cd web && npm run build

# Checks web/out/: every docs page, internal links and anchors, no third-party origin, the CSP
# hashes, the first-load JS budget and the files served beside the pages.
web-check:
    cd web && npm run check

# The next four recipes are the gate's jobs that are more than one command, so that
# .swarmops/checks.toml names each by one argv. The workflows still run their own steps, the same
# commands: a change to one is made to the other in the same commit, or the test
# `check::the_check_recipes_run_their_jobs_steps` fails. It allows the differences named below
# alone: a temporary directory for RUNNER_TEMP, the actionlint pins as shell variables, and the
# site job's branch for the build and its stamp check.
# The lint of the workflow files, the steps of ci.yml's `zizmor` job after its zizmor audit (which
# stays an action there: a container action whose online audits use the job's token). actionlint
# checks what zizmor does not: each workflow's keys, expressions, types and `needs:`. Its release
# binary runs, checked against the SHA-256 the release lists; bump the version and the digest
# together in a `ci:` commit, to a release at least 7 days old. The runners' own labels are
# declared to it, `macos-local` being the release's macOS build's; its shellcheck and pyflakes
# passes are off, so that what a host has installed does not change the verdict. Then a job added
# to ci.yml must be one that `tests-pass` needs, or it would never block anything. Linux x86_64
# alone, as the job runs; it downloads actionlint from github.com and needs curl, sha256sum, tar
# and yq. .swarmops/checks.toml names it as the check `lint-workflows`.
# actionlint over every workflow, and tests-pass needing every other job of ci.yml.
lint-workflows:
    #!/usr/bin/env bash
    set -euo pipefail
    version=1.7.12
    sha256=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
    dir="$(mktemp -d)"
    trap 'rm -rf "$dir"' EXIT
    archive="$dir/actionlint.tar.gz"
    base="https://github.com/rhysd/actionlint/releases/download/v$version"
    curl -fsSL --proto '=https' --tlsv1.2 -o "$archive" \
        "$base/actionlint_${version}_linux_amd64.tar.gz"
    echo "$sha256  $archive" | sha256sum -c -
    tar -xzf "$archive" -C "$dir" actionlint
    printf 'self-hosted-runner:\n  labels: [swarmops-local, macos-local]\n' > "$dir/config.yaml"
    "$dir/actionlint" -config-file "$dir/config.yaml" -shellcheck= -pyflakes=
    diff -u \
        <(yq '.jobs | keys.[]' .github/workflows/ci.yml | sort) \
        <({ yq '.jobs.tests-pass.needs.[]' .github/workflows/ci.yml; echo tests-pass; } | sort)

# The site's build and checks, as site.yml's `site` job runs them, but the stamp check against the
# commit built, which needs the event's commit and stays in the job. `web-install` needs the npm
# registry. .swarmops/checks.toml names it as the check `site-check`.
# The website installed, built and checked, with the stamp checker's and the site's own tests.
site-check: web-install web-build web-check
    node web/scripts/check-stamp.mjs --selftest
    node --experimental-strip-types --test 'web/test/*.test.ts'

# server.yml's `entrances` job: swarmops and so built, the test image built unless it is local,
# then the tests through OpenSSH's sshd and nginx, offline. Needs docker on the host.
# .swarmops/checks.toml names it as the check `server-entrances`.
# Stock git and so through sshd and nginx in front of `swarmops serve`, in a container.
server-entrances:
    cargo build --locked -p swarmops-cli
    python3 -I scripts/server-entrance.py build
    python3 -I scripts/server-entrance.py run --bin-dir "${CARGO_TARGET_DIR:-target}/debug"

# server.yml's `acceptance` job: swarmops and so built, the harness's offline checks, the
# dependency packages and the previous release fetched unless cached, then the packages installed
# and accepted on Debian 12, AlmaLinux 9 and the image, offline. Needs docker with BuildKit and the
# containerd image store. .swarmops/checks.toml names it as the check `server-acceptance`.
# This build's packages installed and accepted on empty Debian 12 and AlmaLinux 9, and the image.
server-acceptance:
    cargo build --locked -p swarmops-cli
    python3 -I scripts/server-acceptance.py selftest
    python3 -I scripts/server-acceptance.py fetch
    python3 -I scripts/server-acceptance.py run --method deb --method rpm --method image \
        --bin-dir "${CARGO_TARGET_DIR:-target}/debug"
