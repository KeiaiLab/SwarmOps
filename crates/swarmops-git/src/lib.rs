//! SwarmOps' git side: the repositories `git import` takes history from and `git export` writes
//! it to, the exact bytes of git's commits and trees, the import that brings that history into a
//! store, and the export that writes a store's history back.
//!
//! - [`oid`]: git's object ids ([`GitOid`]), its object kinds ([`RawKind`]) and formats
//!   ([`ObjectFormat`]), and [`git_hash`], the id git gives an object's bytes.
//! - [`raw`]: git's commit and tree bytes parsed into their fields ([`RawCommit`], [`RawIdent`],
//!   [`RawTree`]) and rendered back: a commit git wrote renders to its own bytes, and one written
//!   another way to other bytes; a tag's head parsed ([`RawTag`], [`SignatureKind`]).
//! - [`source`]: [`GitSource`], what the import reads from a repository: refs resolved to
//!   commits, and objects' raw bytes, each checked against its id.
//! - [`gix_source`]: [`GixSource`], the [`GitSource`] of a repository on disk.
//! - [`CatFileSource`]: the [`GitSource`] of a bare repository whose objects one
//!   `git cat-file` child reads, its pack maps bounded ([`CAT_FILE_MAPPED`]).
//! - [`lossy`]: the classes of git content a changeset cannot hold as git has it ([`LossyClass`]),
//!   and sets of them ([`LossySet`]).
//! - [`render`]: the git objects a changeset renders to, [`tree_bytes`] and [`commit_bytes`].
//! - [`native`]: the commit a native changeset exports to: its own signatures, and its message
//!   followed by SwarmOps' trailers ([`TRAILERS`], [`export_message`], [`render_commit`]), the
//!   message a signed land's commit is signed with ([`sealed_message`]), and the bytes of a tag
//!   SwarmOps makes ([`render_tag`]).
//! - [`export_oid`]: [`ExportOid`], the derivation of the git commit each changeset exports to
//!   ([`ExportedOid`]), and the git oids of its trees and blobs, memoized per object
//!   ([`tree_oid`], [`blob_oid`]).
//! - [`memo_key`]: [`MemoKey`], the key, kept outside the store, that authenticates the export
//!   oid memos the export and the import trust.
//! - [`sign`]: the signed changeset (M42): [`sign::Sealer`], which gives the bytes a land's
//!   commit is signed as and seals the land's changeset with the signature, so that the
//!   changeset exports to the commit that was signed, and which gives a stored changeset's
//!   signed bytes and signature back for a check ([`sign::SignedCommit`]).
//! - [`convert`]: [`Converter`], which converts git's commits, trees and blobs into a changeset's
//!   fields ([`Converted`]), trees and blobs, refusing what the classes it allows do not cover
//!   ([`ConvertError`]); a commit is converted without loss only if it renders back to its own
//!   id.
//! - [`import`](mod@import): [`import()`], which brings every commit a git ref reaches that the
//!   store does not hold into a store, parents first and many to a journal frame, then moves a
//!   target ref to the tip's changeset ([`ImportRequest`], [`ImportReport`]); run again, it takes
//!   only what is new, and it refuses a target that diverged ([`ImportError`]).
//! - [`sink`]: [`GitSink`], what the export writes to a repository: objects, made durable before a
//!   branch moves, and the branch, moved by compare-and-swap.
//! - [`gix_sink`]: [`GixSink`], the [`GitSink`] of a repository on disk.
//! - [`export`](mod@export): [`export()`], which writes the history behind a store ref into a
//!   branch of a git repository, every commit the branch's last export does not reach, parents
//!   first, makes it durable and records its commits' oids (the native ones, and a signed
//!   land's where the index lacks it), then moves the branch by
//!   compare-and-swap ([`ExportRequest`], [`ExportReport`]); run again, it writes only what is
//!   new, and it refuses a branch that diverged ([`ExportError`], [`DivergedReason`]).
//! - [`tags`](mod@tags): the tag intake, [`take_tag`] and [`take_tags`], which takes git tags into
//!   store tags, an annotated one with its object, or refuses each alone ([`TagRefusal`]).
//! - [`transport`]: the git remotes' transport (M13), the user's git spawned against a store's
//!   mirror ([`transport::Transport`], [`transport::GitCli`]).
//! - [`mirror`]: a store's git mirror and its lock ([`mirror::Mirror`], [`mirror::MirrorLock`]).
//! - [`limits`]: GitHub's documented limits, checked before a push sends anything.
//! - [`sync`](mod@sync): the sync engine: the unpublished changes, those a remote holds already,
//!   and the rest landed onto the remote's head.
//! - [`serve`]: the git side of `swarmops serve` (M14): the serving repository, the ref map, the
//!   pkt-line and `proc-receive` codecs, and the land key of a push that lands.
//!
//! Umbrella decision 3, as it stands now: no git library is linked. [`gix_source`] and
//! [`gix_sink`] read and write a repository's files with this crate's own code (the private
//! `ondisk` modules: SHA-1 with git's collision detection, which is also the hash behind
//! [`git_hash`], zlib, loose objects, packs, refs and git's configuration), written in safe Rust
//! over the standard library so that the Rattle build compiles it too. gix (`=0.90.0`, its `sha1`
//! feature alone) is a development dependency: the tests hold the crate's reader and writer to
//! its answers. Everything above [`GitSource`] and [`GitSink`] reads and writes raw bytes, parsed
//! and rendered with this crate's own code, so another git library would still be a second
//! [`GitSource`] and [`GitSink`], and nothing else would change.

mod ancestry;
mod cat_file_source;
pub mod convert;
pub mod export;
pub mod export_oid;
pub mod gix_sink;
pub mod gix_source;
pub mod import;
pub mod limits;
pub mod lossy;
pub mod memo_key;
pub mod mirror;
pub mod native;
pub mod oid;
mod ondisk;
mod phase;
pub mod raw;
pub mod render;
pub mod serve;
pub mod sign;
pub mod sink;
pub mod source;
pub mod sync;
pub mod tags;
pub mod transport;

pub use cat_file_source::{CAT_FILE_MAPPED, CAT_FILE_WINDOW, CatFileSource};
pub use convert::{ConvertError, Converted, Converter, GIT_LOSSY, GIT_OID};
pub use export::{DivergedReason, ExportError, ExportReport, ExportRequest, GitTarget, export};
pub use export_oid::{
    ExportObjects, ExportOid, ExportReader, ExportedOid, GitMemoMismatch, OidCache, blob_oid,
    real_blob_oid, real_tree_oid, register, tree_oid, verify_export_oids, verify_export_oids_with,
    verify_external_ids,
};
pub use gix_sink::GixSink;
pub use gix_source::GixSource;
pub use import::{
    ExternalIdMismatch, ImportError, ImportReport, ImportRequest, LossyCommit, import,
};
pub use lossy::{LossyClass, LossySet};
pub use memo_key::{MEMO_KEY_LEN, MemoKey};
pub use native::{TRAILERS, export_message, render_commit, render_tag, sealed_message};
pub use oid::{GitOid, ObjectFormat, ParseGitOidError, RawKind, git_hash};
/// The phase log's git totals written (the test hooks only, the M18 design §2.2).
#[cfg(feature = "test-hooks")]
pub use phase::write_phases;
pub use raw::{RawCommit, RawError, RawIdent, RawTag, RawTree, RawTreeEntry, SignatureKind};
pub use render::{commit_bytes, tree_bytes};
pub use sink::{BranchUpdate, GitSink, SinkError, Stored};
pub use source::{GitSource, SourceError, Unsupported};
pub use tags::{TagError, TagRefusal, TagTaken, take_tag, take_tags};

/// What the wildcard arm of a `match` on another crate's enum says: a variant newer than this
/// build, which it refuses rather than guesses at.
const UNKNOWN_VARIANT: &str = "a variant this build does not know";
