# Notice

swarmops-git is licensed under the MIT licence. One of its files is a port of another project's
code:

| File | Ported from |
|---|---|
| `src/ondisk/sha1dc.rs` | [sha1dc](https://github.com/srijs/sha1dc) 0.1.5 (commit `426b4afded49bf0a40c787d2ea58108ba6153764`), licensed under MIT OR Apache-2.0 and used here under MIT: the scalar path of `src/lib.rs`, `src/block.rs`, `src/block/rounds.rs`, `src/block/backend/scalar.rs`, `src/ubc_check.rs` and `src/ubc_check/scalar.rs`, and for its tests the table of `src/ubc_check/upstream.rs` |

sha1dc itself follows [sha1collisiondetection](https://github.com/cr-marcstevens/sha1collisiondetection)
by Marc Stevens and Dan Shumow (`lib/sha1.c` and `lib/ubc_check.c`), licensed under MIT; the
tables of disturbance vectors and of unavoidable bit conditions are theirs.

    Copyright (c) 2017 Marc Stevens (Cryptology Group, Centrum Wiskunde & Informatica)
    Copyright (c) 2017 Dan Shumow (Microsoft Research)
    Copyright (c) 2026 Sam Reis

The licence text, with these copyright lines, is beside this file: `sha1dc-LICENSE-MIT`. The two
320-byte colliding prefixes in the file's tests are the published SHAttered ones
(<https://shattered.io>).

The other files of `src/ondisk/` (zlib, loose objects, packs, refs, git's configuration, finding
a repository) are written for this crate from the formats' descriptions (RFC 1950, RFC 1951 and
git's `Documentation/gitformat-*.txt`, `git-config` and `git-check-ref-format`), and are held to
the answers of [gix](https://github.com/GitoxideLabs/gitoxide) 0.90.0 by the crate's tests. No
code is copied from gix, zlib or git.
