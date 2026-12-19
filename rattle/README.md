# The Rattle build

SwarmOps is moving from Rust to [Rattle](https://github.com/anthropics/rattle), a dialect of Rust
whose compiler proves a program memory-safe, and proves the contracts written on it. This
directory holds what that build needs beside the crates' own sources. Nothing here is part of a
release yet: the Cargo workspace still builds what ships.

Rattle reads a `.rs` file as it is, so a crate's sources are the same in both builds. What it
does not have is a package manager or procedural macros. So the Rattle build takes no crate from
crates.io:

- **`shims/<name>/`** is the part of the crate `<name>` that SwarmOps calls, written here in
  plain safe Rust with no dependency. The Rattle build gives it to a crate under the name
  `<name>`, where Cargo gives the crate itself. A shim is not a Cargo package (but
  `proptest`, whose macros name their own crate and so need one). A test of the
  crate that first needs it reads it with `#[path]` and compares it with the real crate
  (`crates/swarmops-core/tests/shim_blake3.rs`, for one), so `just check` holds the two
  together for as long as both builds exist. A comparison too long for `just check` is an
  ignored test, which the slow suite runs.
- **A derive from a procedural macro is written out** in the crate itself, as every error
  type's is: an `impl Display` and an `impl Error` where `thiserror` derived them. No crate of
  the workspace depends on `thiserror` any more.

## Where it stands

`rattle/build.sh` builds what builds so far, with no proofs (`rattle build --unproved`: Rattle
makes no guarantee for such a build), and runs the unit tests it can:

```sh
RATTLE=<a bootstrapped checkout>/rattle rattle/build.sh
```

| Crate | Compiles with Rattle | Its tests under Rattle |
|---|---|---|
| the eleven shims below | yes | `proptest`'s own 32 pass; Cargo's tests compare the others with the crates |
| `swarmops-core` | yes | its unit test and the 63 of `tests/` pass |
| `swarmops-merge` | yes | its 3 unit tests pass; `tests/` needs `serde_json` and `diffy` |
| the other eight | not tried | |

Nothing is proved yet, and no contract is written. The shims are known to behave as the crates
do under Cargo; under Rattle they compile, and a program that calls seven of them printed what
the crates give.

| Shim | Stands in for | Compared in | How it differs |
|---|---|---|---|
| `blake3` | blake3 1.8 | `swarmops-core` | no SIMD, no threads: slower |
| `hex` | hex 0.4 | `swarmops-core` | |
| `imara-diff` | imara-diff 0.2 | `swarmops-merge` | a port of the crate, under its licence (`shims/imara-diff/LICENSE`, Apache-2.0); no indent heuristic |
| `base64` | base64 0.22 | `swarmops-merge` | the standard engine alone; the error's variants have other names |
| `crc32fast` | crc32fast 1.5 | `swarmops-store` | a byte at a time: slower |
| `getrandom` | getrandom 0.4 | `swarmops-store` (no comparison possible) | reads `/dev/urandom`, where the crate calls `getrandom(2)` |
| `libc` | libc 0.2 | `swarmops-store` | five constants, for x86-64 Linux |
| `uuid` | uuid 1 | `swarmops-ws` | parsing, the hyphenated form and version 7 alone |
| `tempfile` | tempfile 3 | `swarmops-store` | the calls SwarmOps makes; an unnamed file has a name for an instant and mode 0600, where the crate asks for `O_TMPFILE` and leaves the mode to the umask |
| `proptest` | proptest 1.12 | its own package's tests (`shims/proptest/tests`) | draws values and does not shrink a failure; its own distributions and seeds; the forms SwarmOps' tests use |
| `rayon` | rayon 1.12 | `swarmops-store` | no standing workers: a call starts its threads, and a call made inside one runs in line |

Still to come from outside: `camino`, `zstd`, `rustix`, `postcard`,
`serde` and `serde_json`, `ignore`, `gix`, `toml`, `quick-xml`, `schemars`, `clap` and
`signal-hook`, the derives of `serde`, `schemars` and `clap`, and for the tests `insta`,
`assert_cmd`, `diffy` and `criterion`.

The BLAKE3 shim has no SIMD and no threads. On the same input it gives the same digest as the
`blake3` crate, and is slower.

Rattle builds for x86-64 Linux alone, and its standard library cannot start a process. What
SwarmOps does about `check run` and the `git` it calls is not decided here yet.
