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
  `<name>`, where Cargo gives the crate itself. A shim is not a Cargo package. A test of the
  crate that first needs it reads it with `#[path]` and compares it with the real crate
  (`crates/swarmops-core/tests/shim_blake3.rs`, `shim_hex.rs`), so `just check` holds the two
  together for as long as both builds exist.
- **A derive from a procedural macro is written out** in the crate itself, as every error
  type's is: an `impl Display` and an `impl Error` where `thiserror` derived them. No crate of
  the workspace depends on `thiserror` any more.

## Where it stands

| Crate | Outside crates left | Builds with Rattle |
|---|---|---|
| `swarmops-core` | `blake3`, `hex` (both have shims) | not yet tried |
| `swarmops-merge` | `imara-diff` (has a shim) | not yet tried |
| the other eight | not started | no |

The imara-diff shim is a port of that crate's histogram diff, its Myers fallback and its
postprocessing, under the crate's licence (`shims/imara-diff/LICENSE`, Apache-2.0); the other
shims are written from the formats' specifications.

The BLAKE3 shim has no SIMD and no threads. On the same input it gives the same digest as the
`blake3` crate, and is slower.

Rattle builds for x86-64 Linux alone, and its standard library cannot start a process. What
SwarmOps does about `check run` and the `git` it calls is not decided here yet.
