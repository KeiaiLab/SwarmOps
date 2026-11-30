//! Running a command (operations spec §1): its request built from the command line, the
//! operation called through `dyn StoreOps` (spec §7), or, for `git import` and `git export`, a
//! client-side operation that no `StoreOps` has, on the store's `LocalOps` ([`Ctx::on_local`]),
//! and its envelope rendered. The git remotes' commands (M13) are client-side operations too:
//! `remote`, `fetch`, `push` and `sync` run on the store's `LocalOps` as `git import` does, and
//! `clone`, which has no store to open yet, runs as `init` does.
//!
//! A command first checks what it can without the store: the store the user named (only
//! whether the variable is readable), a mutation's identity, its own arguments and a commit's
//! change list. Then it opens the store and runs the operation. So a malformed invocation
//! fails the same way whatever the store holds, and costs no store access.
//!
//! The envelope's `meta`: `repo` is the store as the user named it (for `init`, its
//! directory), omitted when the command uses no store (`whoami`, `schema`) or none was named;
//! `elapsed_ms` spans the whole command but its printing: reading the command line, opening
//! the store and the operation; `resolved` is every revision the operation resolved, as the
//! command's own `Resolved` records them (`LocalOps::recording`), also when it failed; `auth` is
//! the store's authentication mode, `trust` in M1; `recovered`, only when there is something to
//! say, is what the operation's write repaired before its own work, as the same record has it
//! (on success and on `E_CAS_MISMATCH`).
//!
//! A panic's envelope has the same `repo`, `resolved` and `recovered` (see [`Used`]), or none of
//! them when it came before a store was named.
//!
//! `serve` (M14) prints no envelope on stdout, which carries git's protocol: a refusal before git
//! starts is one `ERR` pkt-line there, and its envelope goes to stderr (the `serve` module).
//!
//! `whoami` prints `IdentityInfo` as the API writes it: for a caller without an identity,
//! `{"auth":"anonymous"}`, with `agent` omitted rather than null.
//!
//! `auth login`, `auth status` and `auth logout` use no store either: they read and write the
//! user's login file (the `auth` module), and their envelopes have no `meta.repo`. A login
//! without `--with-token` gets its token by GitHub's device flow (the `device_flow` module),
//! which writes the code to enter and its page to stderr before the envelope.
//! `auth git-credential` reads that file for git, and prints no envelope on stdout, which
//! carries git's credential protocol: its envelope, when it fails, goes to stderr.
//!
//! `queue` (M22) runs on the store's root as the workspace commands do: an enqueue is refused
//! by the workspace layer when the target names no check, and every queue command that finds
//! work and no runner starts `queue run`, detached (the `queue` module).
//!
//! `check list` (M30) reads a tree's checks from the store at a changeset; with `--dir` it reads
//! the files below a directory of the caller's host instead, opens no store, and its envelope
//! has no `meta.repo` (the `check` module).
//!
//! `update` uses no store either: it reads and writes what is beside the binaries, in the
//! directory the running program is installed in (the `update` module), and its envelope has no
//! `meta.repo`. It runs the host's curl for the latest release, and the installer built into the
//! program to download, check and unpack one.

mod auth;
pub(crate) mod check;
mod device_flow;
mod forge;
pub(crate) mod prepare;
pub(crate) mod queue;
mod run;
mod serve;
pub(crate) mod update;
pub(crate) mod ws;

pub use self::run::{Ctx, Used, failed, failed_after, failed_envelope, panicked, run, usage};
pub(crate) use self::run::{Depth, clean, is_own_stdio};
