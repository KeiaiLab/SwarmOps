# The Rattle build

SwarmOps is moving from Rust to [Rattle](https://github.com/anthropics/rattle), a dialect of Rust
whose compiler proves a program memory-safe, and proves the contracts written on it. This
directory holds what that build needs beside the crates' own sources. Nothing here is part of a
release yet: the Cargo workspace still builds what ships.

Rattle reads a `.rs` file as it is, so a crate's sources are the same in both builds. What it
does not have is a package manager or procedural macros. So the Rattle build takes a crate of
crates.io in one of two ways, and never as Cargo built it:

- **`shims/<name>/`** is the part of the crate `<name>` that SwarmOps calls, written here in
  plain safe Rust with no dependency. The Rattle build gives it to a crate under the name
  `<name>`, where Cargo gives the crate itself. A shim is not a Cargo package (but
  `proptest`, whose macros name their own crate and so need one). A test of the
  crate that first needs it reads it with `#[path]` and compares it with the real crate
  (`crates/swarmops-core/tests/shim_blake3.rs`, for one), so `just check` holds the two
  together for as long as both builds exist. A comparison too long for `just check` is an
  ignored test, which the slow suite runs.
- **`patches/<name>-<version>.diff`** is what a crate's own sources need to compile with Rattle,
  for the crates that are too large to write again and close enough to what Rattle takes: serde
  and serde_json, postcard, toml and what they stand on. `build.sh` copies the sources from
  the folder `CRATES` names, at the versions of `Cargo.lock`, and applies the patch to the
  copy; a patch that no longer applies stops the build, so a new version shows at once. The
  patched sources do not all compile with rustc, and Cargo never sees them. Each patch says
  where it changes what the crate does (a few impls over `str` and slices that Rattle cannot
  state are gone or moved to the reference). The crates keep their own licences: MIT OR
  Apache-2.0, and MIT for zmij and winnow.
- **Four shims call foreign code**: `rustix` reaches Linux through Rattle's own library and
  libc, `zstd` calls the system's `libzstd`, `process` starts a child through libc's
  `posix_spawnp`, and `signal-hook` calls libc's `pthread_sigmask` and `raise`. With the two
  casts in the patch of schemars, they are the only `unsafe` code written for this build (the patched crates keep a few
  blocks of their own), and Cargo, where no code of the workspace may be,
  cannot build them. Their tests name the crate alone, so the same file runs over the shim
  under Rattle and over the real crate under Cargo (`crates/swarmops-store/tests/shim_rustix.rs`).
  A program that holds `zstd` needs `libzstd.so.1` to run. No proof covers what they call.
- **A derive from a procedural macro is written out** in the crate itself, as every error
  type's is: an `impl Display` and an `impl Error` where `thiserror` derived them. No crate of
  the workspace depends on `thiserror` any more.

## Derives

Rattle has no procedural macros, and 381 items of the workspace derive serde's traits, 298
schemars' `JsonSchema` and 35 clap's. `rattle/expand` (`swarmops-expand`, std alone) writes
those derives out as the impls they stand for, in a copy of the sources: `build.sh` builds it
with Rattle and runs it over `crates/` before it compiles a crate that derives. Cargo's build
keeps the derives. It refuses, with the file and line, a form it does not know.

Built by Rattle and by Cargo, it writes the same bytes for every file of `crates/`, `bench/`
and `fuzz/`. The copy it writes builds under Cargo with the three derive features off.

`rattle/expand/diff` compares what it writes with the derives themselves: a Cargo workspace of
its own (Cargo alone builds it, with the real derives), like `bench/compare`, with its own
lockfile and its own `deny.toml`. The package `serde` holds definitions in every serde and
schemars form the workspace uses, and tuple and newtype structs besides, twice: `src/real*.rs`
with the derives, `src/mine*.rs` as `swarmops-expand` writes them. Its tests write every value
with JSON, postcard and TOML, read each type from inputs made from what the derive wrote (with
one thing wrong at a time), and compare every schema under every setting. The package `clap`
reads `crates/swarmops-cli/src/cli.rs` in place beside its expansion (`src/mine.rs`) and
compares every command, help screen and version, and what thousands of command lines parse to.
No `mine` file is edited by hand: `just rattle-expand-check` writes each one again with
`swarmops-expand` into a temporary directory and requires the same bytes, then runs the
format, lints and tests of both (the tests expand each file once more). A change of the
expander or of `cli.rs` turns it red until `just rattle-expand-write` writes the files again.
`just check` builds none of it, but resolves its lockfile `--locked`.

`rattle/expand/NOTICE.md` names the sources of serde, schemars, clap_derive and heck that the
written-out code follows, and their licences.


## The reference build

This build is the reference build of the repository; Cargo's makes the release binaries (how
fast each runs: below). Two checks hold the tree to it:

- `just check` runs `scripts/rattle-guard.py`, which needs no Rattle: it fails when a Rust file
  of `crates/` or `rattle/` holds a form this build refuses past what
  `rattle/guard-allowed.txt` lets it, such as `std::process::Command` outside
  `swarmops-process`, `catch_unwind`, `Box::leak` or an `include_str!` of a file outside its
  crate. Each use listed there is kept for Cargo's build alone (`#[cfg(panic = "unwind")]`) or is
  the facade that stands in for the form. `--write` rewrites the list from the tree.
- `just rattle`, the `manual` check `rattle`, runs this script: every crate, every test.

`just rattle-dist OUT DIST` packs the programs of a build that ended, `OUT/programs`, as a
release archive in `DIST`: the name, the files and the layout of the release workflow's x86-64
Linux archive, with its `.sha256`. It needs `RATTLE` again, for Rattle's `LICENSE` and `NOTICE`,
which the archive carries. The programs need `libzstd.so.1` and `libc.so.6` (glibc 2.34 or
newer, as measured on a Debian 13 host) from the system to run, where Cargo's hold zstd
themselves; the archive's `THIRD-PARTY-LICENSES` says so, and what the programs hold, before
the committed file. No release uses it yet:
[RELEASE.md](../RELEASE.md#releasing-the-rattle-build) says what choosing it would change.

## Where it stands

`rattle/build.sh` builds every crate of the workspace, with no proofs (`rattle build --unproved`:
Rattle makes no guarantee for such a build), links the two programs, `swarmops` and `so`,
runs the tests, and links the benches and runs each once:

```sh
RATTLE=<a bootstrapped checkout>/rattle rattle/build.sh
```

`CODEGEN` chooses how the crates' code is made, as Rattle's own bootstrap makes it:

- `o3`, the default: each crate's bodies (`rattle bodies`), then its object with every pass
  (`rattle object -O3`), given the bodies of the library and of every crate below it, so that
  it may inline their functions;
- `dev`: the same without `-O3`, Rattle's dev build, which compiles faster;
- `baseline`: the baseline generator alone (`rattle object --baseline`), the fastest to
  compile and the slowest to run, which was all this build used before.

The test harness (`rattle/harness.rs`) of each set of tests is compiled as `CODEGEN` says too,
as the tests' own code and every crate below them are.

| Crate | Compiles with Rattle | Its tests under Rattle |
|---|---|---|
| `swarmops-expand` | yes | its 56 unit tests pass |
| serde_core, serde, serde_json, itoa, zmij, cobs, postcard, toml, toml_parser, toml_writer, toml_datetime, serde_spanned, winnow | yes, patched | not run here |
| schemars, clap, clap_builder, clap_lex, anstream, anstyle, anstyle-parse, anstyle-query, colorchoice, is_terminal_polyfill, utf8parse, strsim | yes, five of them patched | not run here |
| the shims below | yes | `proptest`'s own 74, `rustix`'s 24, `zstd`'s 16, `process`' 34, `ignore`'s 11, `tar`'s 6, `signal-hook`'s 6, `assert_cmd`'s 14 and `insta`'s 9 pass; Cargo's tests compare the others with the crates |
| `swarmops-core` | yes | its unit test and the 63 of `tests/` pass |
| `swarmops-merge` | yes | its 3 unit tests and the 48 of `tests/` pass |
| `swarmops-store` | yes | 137 unit tests and 452 of `tests/` pass, the test hooks on |
| `swarmops-api` | yes | its 5 unit tests and the 91 of `tests/` pass |
| `swarmops-repo` | yes | its 25 unit tests and 443 of `tests/` pass, the test hooks on |
| `swarmops-testkit` | yes, with its default features | it has none of its own under Rattle |
| `swarmops-ws` | yes | its 43 unit tests pass, and the 277 of `tests/`, the test hooks on |
| `swarmops-git` | yes | its 152 unit tests pass, those of `src/ondisk` among them, and `tests/` runs, the test hooks on: 348 tests, without the modules that hold the code to gix (`ondisk`, and the oracles of `support`) |
| `swarmops-ops` | yes | its 635 unit tests and the 139 of `tests/` run, the test hooks on |
| the benches of `swarmops-store`, `swarmops-repo` and `swarmops-ws` (`benches/`, 11 programs) | yes, over the `criterion` shim and the build as it ships | each runs once with `--test`, as `cargo test --benches` runs it: every benchmark's routine once (below) |
| `swarmops-cli` | yes: the library, and the programs `swarmops` and `so` | its 198 unit tests pass, and `tests/`, the test hooks on, over the programs the build links: of 997 tests, 882 run (115 are slow ones kept out, `#[ignore]`) and pass |

The tests run over a second build of the crates, the one with the `test-hooks` feature (`hooks` in
`build.sh`), as they do under `cargo test --all-features`: the build as it ships is compiled and
not tested apart. The programs are linked twice likewise, as `OUT/programs/NAME` and, with the
test hooks, as `OUT/hooks/programs/NAME`, which is what the tests of `swarmops-cli` run
(`CARGO_BIN_EXE_NAME`).

A test that fails under Cargo fails here too, and stops `build.sh` at its set. Many tests of
the store sync every file they write, and a test has `TEST_SECONDS` to end: on a slow disk the
sweeps that kill or fail a command at each of its calls need more than the 60 seconds a test
has unless told otherwise.

How fast the code runs depends on `CODEGEN`. On tests that the CPU bounds, the 64 of
`swarmops-core` took 1,294 ms with the baseline generator and 238 ms at `-O3`, and the 48 of
`swarmops-merge`'s `tests/` 2,799 ms and 560 ms; under Cargo, a release build runs the 130
tests of the two crates' `tests/all` in 0.22 seconds, in parallel under nextest (where the
Rattle harness runs each test in a process of its own). Tests that sync what they write are
bound by the disk more than by the code, and their times compare neither generators nor
compilers: with the baseline generator, `counted_work::a_one_file_commit_counts_the_same` took
119 seconds here and 2.7 under Cargo. On that disk, whose `fsync` is slow, seven tests of `swarmops-cli` needed more than 300
seconds with the baseline generator; on a disk that syncs quickly, at `-O3`, the 882 ran in
205 seconds, in eight processes at a time, and the whole of `build.sh`, every crate, test and
bench (4,219 tests), in 727 seconds on 32 cores with `TEST_JOBS=16`. `PROGRAMS_ONLY=1` stops once the programs are
linked, with no build with the test hooks, no tests and no benches: 85 seconds there. `TEST_JOBS` (1 unless set) runs a set's tests so,
each process over every `TEST_JOBS`-th test of the list. Put `TMPDIR` and
`SWARMOPS_BENCH_DIR` (`~/.local/state/swarmops-bench` unless set), where some tests build their
stores once, on a fast disk, and give `TEST_SECONDS` accordingly. A test that runs children gives each a deadline, two minutes for most: on such a
disk, set `SWARMOPS_TEST_TIME_SCALE` (a whole number, 1 unless set) to stretch them all, as a
child of a crash sweep there once waited more than two minutes on the journal's commits.

The benches (`crates/*/benches`) are linked as `OUT/benches/NAME` over the build as it ships,
with the `criterion` shim (`benches` in `build.sh`), and each runs once with `--test`, as
`cargo test --benches` runs it: every benchmark's routine once, between `Testing ID` and
`Success`. They build their stores first, as they do under Cargo, under `SWARMOPS_BENCH_DIR`
(`OUT/bench` unless set), and a bench has `BENCH_SECONDS` (10,800 unless set) to end. Built with
the shim, a bench program also measures (`--bench`), lists (`--list`) and filters as criterion's
does; what it prints for a measurement is its own (the shim's table, above). Where it was tried, on a
disk shared with other builds and slow to sync, the eleven ran 147 benchmarks and every one passed;
they took from seconds to an hour, and `ws_commit`, which first commits its 50,000 files with every sync
the product makes, nearly two hours, hence the default. On a disk that syncs quickly, built at `-O3`, each took less
than a minute. Measured (`--bench`) beside Cargo's release build on that host, the 108 benchmarks
of `ancestry`, `remerge`, `index_lookup`, `read_snapshot` and `history` took 0.95 times as long
as under Cargo, as a geometric mean, from 0.80 to 1.55 times. A bench run under Cargo's
`--test` prints the same lines (`fsync_latency` and `remerge` were compared), but for the notice
criterion gives when it finds no gnuplot.

`bench/compare`, which measures the native store against SQLite, redb, fjall and sled, is not
built: it links all four, and none compiles with Rattle. `rusqlite` needs SQLite's C sources
compiled by a build script, and it and `hashlink` and `smallvec` hold unions; fjall's
`lsm-tree` derives with a procedural macro (`enum_dispatch`) and `byteview` holds a union;
sled stands on `crossbeam-epoch` and `crossbeam-utils`, which holds a union too; redb uses
`#[target_feature]`, `core::arch`, and libc's `flock`, `fcntl`, `pread` and `pwrite`, and
stores `[u8]` and `str` as the unsized types of its tables' keys and values. Its sync tracer, which
Rattle's target (`x86_64`, Linux) keeps, calls `ptrace` through `nix`, which holds unions and
stands on the `libc` crate itself.

A test cannot catch a panic and go on under Rattle, where a panic ends the process. A test that
judges a panic and goes on makes each call that is to panic in a child process instead: its test
binary runs the same test again alone (`--exact NAME`), the child makes the calls before it as
the test did and then the one asked for, and the test reads how the child ended and what it wrote
on stderr (`swarmops_testkit::child::Panics`; the unit tests of the store's order checker, which
have no test kit, hold their own, `Breaks`). Such a test runs in both builds. A test of
unwinding itself, such as of what a guard does while a panic unwinds, is kept for Cargo's build
(`#[cfg(panic = "unwind")]`), and a `#[should_panic]` test beside a test of either kind says the
same of the first panic in both builds.

For the same reason a program built with Rattle answers no panic with an `E_INTERNAL` envelope:
`swarmops` and `swarmops mcp` catch a panic to do that (`catch_unwind`), and here the process has
ended before. The tests of that answer are Cargo's alone.

Nothing is proved yet, and no contract is written. The shims are known to behave as the crates
do under Cargo; under Rattle they compile, and a program that calls seven of them printed what
the crates give.

| Shim | Stands in for | Compared in | How it differs |
|---|---|---|---|
| `blake3` | blake3 1.8 | `swarmops-core` | no SIMD, no threads: slower |
| `hex` | hex 0.4 | `swarmops-core` | |
| `imara-diff` | imara-diff 0.2 | `swarmops-merge` | a port of the crate, under its licence (`shims/imara-diff/LICENSE`, Apache-2.0); no indent heuristic |
| `diffy` | diffy 0.5 | `swarmops-merge`, byte for byte on random triples of texts | the three-way merge of texts with the default settings alone, which is what the tests of `swarmops-merge` hold SwarmOps' own merge to; it keeps the crate's algorithms, under its licence (`shims/diffy/LICENSE-MIT`; MIT OR Apache-2.0) |
| `base64` | base64 0.22 | `swarmops-merge` | the standard engine alone; the error's variants have other names |
| `crc32fast` | crc32fast 1.5 | `swarmops-store` | a byte at a time: slower |
| `getrandom` | getrandom 0.4 | `swarmops-store` (no comparison possible) | reads `/dev/urandom`, where the crate calls `getrandom(2)` |
| `libc` | libc 0.2 | `swarmops-store` | six constants, for x86-64 Linux |
| `uuid` | uuid 1 | `swarmops-ws` | parsing, the hyphenated form and version 7 alone |
| `zstd` | zstd 0.14 | as `rustix`: `shims/zstd/tests` | Rattle only: it calls the system's `libzstd.so.1` (1.5.7 where it was tried, the crate's own version), and refuses the old frame formats itself |
| `tempfile` | tempfile 3 | `swarmops-store` | the calls SwarmOps makes; an unnamed file has a name for an instant and mode 0600, where the crate asks for `O_TMPFILE` and leaves the mode to the umask |
| `memchr` | memchr 2.8 | `swarmops-merge` | the three searches `serde_json` calls and their iterators, a byte at a time |
| `proptest` | proptest 1.12 | its own package's tests (`shims/proptest/tests`) | draws values and does not shrink a failure; its own distributions and seeds; the forms SwarmOps' tests use |
| `rustix` | rustix 1 | `swarmops-store` runs the shim's own tests (`shims/rustix/tests`) over the crate; the Rattle build runs them over the shim | Rattle only: it calls Linux through Rattle's library, and libc's `kill` and `waitid`; `Pid::from_child` takes the `process` shim's child |
| `rayon` | rayon 1.12 | `swarmops-store` | no standing workers: a call starts its threads, and a call made inside one runs in line; a reference to a borrowed slice is a parallel iterator too, which `par_iter` on a `&[T]` needs under Rattle |
| `process` | `swarmops-process`, which under Cargo is `std::process` itself | its own tests (`shims/process/tests`), which `swarmops-process` runs over the standard library and the Rattle build over the shim | Rattle only: it starts a child through libc's `posix_spawnp`, and is `unsafe` code as `rustix` and `zstd` are; of `CommandExt`, `process_group` alone; a name is looked for in the child's `PATH` only when the command changes it; `abort` is the C library's |
| `ignore` | ignore 0.4 | `swarmops-ws`, on random lines and trees, and the shim's own tests (`shims/ignore/tests`) over both | walks with the settings SwarmOps uses and refuses the others; its own matcher in place of a regular expression; a bad line of an ignore file below the root is passed over in silence |
| `tar` | tar 0.4 | `swarmops-testkit`, byte for byte, and the shim's own tests (`shims/tar/tests`) over both | writes GNU headers; lists links and does not unpack them; refuses sparse members |
| `quick-xml` | quick-xml 0.42 | `swarmops-ops`, event by event and position by position | the reader over a string alone, with the events the JUnit reader matches; no writer |
| `assert_cmd` | assert_cmd 2.2 | `swarmops-cli`, command by command, and the shim's own tests (`shims/assert_cmd/tests`) over both | the command the CLI's tests build and its `output`, over `swarmops-process`; no assertions; with a deadline it looks every few milliseconds whether the child has ended, where the crate waits for `SIGCHLD` |
| `insta` | insta 1.49 | `swarmops-cli`: the JSON of a value, the value a file holds and whether a value matches it, on random values and on every snapshot of the CLI's tests; and the shim's own tests (`shims/insta/tests`) over both, against snapshots the crate wrote | `assert_snapshot!` and `assert_json_snapshot!` alone; it reads a snapshot and never writes one, so a difference or a missing file fails the test and is settled under Cargo; it skips a file's header without reading it; no settings, no inline snapshots |
| `criterion` | criterion 0.8 | `swarmops-store`: the same benchmarks run under both in child processes of the test binary, with the arguments Cargo's harness takes, and print the same ids and run the same routines once each; how the shim measures, lists and filters is checked on the shim alone | a filter is plain text with `^` and `$` at its ends, where the crate reads a regular expression (the shim refuses one); it measures without statistics: the samples criterion would take, then the lowest, median and highest time per iteration, where the crate prints a confidence interval; no baselines, plots or reports on disk; the options it has no use for are accepted and change nothing; `Criterion` and `Bencher` take no measurement parameter |
| `signal-hook` | signal-hook 0.4 | `swarmops-cli` runs the shim's own tests (`shims/signal-hook/tests`) over the crate; the Rattle build runs them over the shim | Rattle only: no handler runs; a thread reads `SIGHUP`, `SIGINT` and `SIGTERM` from a `signalfd` and acts a moment after one comes; the first registration has to come before the program starts a thread, and is refused after; it calls libc's `pthread_sigmask` and `raise` |

Nothing stands in for `gix`: `swarmops-git` reads and writes a repository's files with its own
code (`src/ondisk`), and Cargo's tests hold that code to gix.

The BLAKE3 shim has no SIMD and no threads. On the same input it gives the same digest as the
`blake3` crate, and is slower.

A snapshot of `insta` is a file named after the test's module and function. The shim reads
the function's name from the name of a type declared at the assertion, which under Rattle as
under rustc holds the function's path. The module's path starts with the crate's name, which
for a crate of tests Cargo takes from its file (`all`) and the Rattle build from its own list,
so `build.sh` tells each crate of tests the name Cargo would give it (`CARGO_CRATE_NAME`), as
Cargo does, and the shim puts that name first.

The tests run under `rattle/harness.rs`, which takes what Rattle's own harness takes and also
the `--exact NAME` by which a test of SwarmOps runs its own test binary again in a child.
Where a panic ends the process no test can catch one: a test judges a panic in a child of its
own test binary instead (`Panics`), and the few that test unwinding itself are Cargo's alone
(`#[cfg(panic = "unwind")]`), beside a `#[should_panic]` test that holds the panic in both.

Rattle includes a file (`include_str!`) only from the folder of the crate's root file. The
installer that `swarmops update` runs is `scripts/install.sh`, outside `crates/swarmops-cli/src`:
Cargo's build includes it from there, and `build.sh` copies it beside the source that includes
it in the written-out tree. A test that held a file of the repository by `include_str!` or
`include_bytes!` reads it as it runs instead, in both builds.

`build.sh` tells each crate of the workspace what Cargo tells it and the sources read with
`env!`: its folder (`CARGO_MANIFEST_DIR`) and the workspace's version (`CARGO_PKG_VERSION`); the
command line's crate also the build's commit and channel when the environment sets them
(`SWARMOPS_BUILD_COMMIT`, `SWARMOPS_BUILD_CHANNEL`); and a crate of tests the programs
(`CARGO_BIN_EXE_swarmops`, `CARGO_BIN_EXE_so`) and a folder of its own for what it keeps
between tests (`CARGO_TARGET_TMPDIR`).

Rattle builds for x86-64 Linux alone, and its standard library cannot start a process. So no
crate of the workspace names `std::process::Command` or its kin: each names `swarmops-process`
(`crates/swarmops-process`), which under Cargo is the standard library's own types and under
Rattle the `process` shim, where a child starts through libc's `posix_spawnp`. It has `abort`
too: Rattle's own ends the process by an illegal instruction (`SIGILL`), and a process that
SwarmOps aborts ends by `SIGABRT` in both builds.
