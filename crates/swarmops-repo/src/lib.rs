//! SwarmOps repository engine, the "server" of the design (storage spec §4): a [`Repo`] turns a
//! change list into blobs, rebuilt trees and a changeset ([`Repo::commit`]), reads files and
//! directories at a changeset without a checkout ([`Repo::read_blob_at`], [`Repo::list_tree`]),
//! resolves revisions ([`Repo::resolve`]), walks first-parent history
//! ([`Repo::log_first_parent`]) and ancestry (the [`history`] module: [`RepoRead::ancestor`],
//! [`RepoRead::is_ancestor`], [`RepoRead::merge_base`]), moves refs by compare-and-swap
//! ([`Repo::cas_ref`]), and checks a whole store ([`Repo::verify`]). For the git import it records
//! changesets whose every field the caller gives, many in one journal frame
//! ([`Repo::commit_raw_batch`]). It reads the journal back as the store's operations
//! ([`Repo::op_log`]), and undoes an operation's ref moves by compare-and-swap ([`Repo::undo`]).
//! Maintenance removes leftovers ([`Repo::gc`]), mends what the journal can mend
//! ([`Repo::repair`]) and moves a store to a later format ([`Repo::upgrade`]).
//!
//! A request reads in one snapshot of the metadata ([`Repo::snapshot`], a [`RepoRead`]), which
//! resolves every revision and ref it names in the same view, and commits on the parents it
//! resolved there ([`Repo::commit_in`]); [`Repo`]'s read methods each take a snapshot of their
//! own. A snapshot also reads part of a file, keeping only that part while it verifies the whole
//! blob ([`RepoRead::read_file_span`]), and lists the directories below one to a depth, with each
//! leaf's size ([`RepoRead::list_tree_depth`]). A diff of two changesets reads both their trees in
//! one ([`RepoRead::diff`]).
//!
//! A three-way merge of what one changeset changed onto another reads only the paths that change
//! touches, and returns the delta, the contents it merged and the conflicts as data, writing
//! nothing ([`Repo::merge_with`]; the [`merge`] module). A land merges a change that way onto a
//! ref's head and publishes the result as one changeset, with the ref's move to it, in one write
//! transaction; a lost race re-merges and tries again, and a keyed land run again replays
//! ([`Repo::land`]; the [`land`] module). A rebase merges a change the same way and records the
//! result as one changeset on the ref's head, moving no ref ([`Repo::rebase`]; the [`rebase`]
//! module). A revert lands the inverse of a range of a ref's history as a land with changes
//! ([`Repo::revert`]; the [`revert`] module).
//!
//! Another store's objects are taken as they are: blobs ([`Repo::put_blobs`]) and changesets,
//! with their ids and no ref moved, their trees rebuilt and checked ([`Repo::adopt`]); what a
//! store lacks of another's history is listed by [`RepoRead::missing`].
//!
//! [`LocalRepo`] is the repository on the local filesystem: the loose object files and the
//! native metadata store of `swarmops-store`, which own durability. The operations take and
//! return plain values with no filesystem paths in them, so that they can move behind an RPC
//! boundary later; only [`LocalRepo::create`] and [`LocalRepo::open`] take the store's path.
//!
//! A target's landing queue is its Queue facts: an enqueue idempotent by its key, a fold of the
//! entries' states, version compare-and-swap writes of withdrawals, removals and verdicts, and a
//! round that builds the open entries into a chain on the target's head ([`Repo::queue_enqueue`],
//! [`RepoRead::queue`], [`Repo::queue_round`]; the [`queue`] module). A round's green prefix is
//! published exactly, all or nothing: the target's move and every Landed fact in one frame
//! ([`Repo::publish_exact`]).
//!
//! Values derived from the immutable objects are made when they are asked for, and cached in the
//! store ([`Repo::derived`]; the [`derive`](mod@derive) module). A path's history chases one of
//! them, the changeset that last touched the path ([`LastModified`]; the [`path_history`] module).

pub mod ancestry;
pub mod check;
pub mod commit;
pub mod derive;
pub mod diff;
pub mod error;
pub mod gc;
pub mod history;
pub mod land;
pub mod log;
pub mod merge;
pub mod oplog;
pub mod path_history;
pub mod protect;
pub mod queue;
pub mod raw;
pub mod read;
pub mod rebase;
pub mod repair;
pub mod repo;
pub mod revert;
#[allow(
    dead_code,
    reason = "the batched lands (the D2 design, slice D2-4) use it"
)]
mod staged;
pub mod tag;
mod transfer;
mod tree_edit;
pub mod upgrade;
pub mod verify;

pub use commit::{
    Advance, Advanced, BlobPut, Change, ChangeOp, CommitOutcome, CommitRequest,
    RESERVED_METADATA_KEY_SUFFIX, check_metadata,
};
pub use derive::{
    Derivation, DeriveCtx, DeriveError, FirstParentSkipList, LastModified, LastTouch, Need,
    PathKey, Registry, SkipList, Subject,
};
pub use error::RepoError;
pub use gc::{GcReport, GcRequest};
pub use history::{FirstParents, SKIP_AFTER};
pub use land::{
    LandOutcome, LandRequest, LandStatus, MergeConflicts, NothingToLandReason, Resolution,
    Resolutions, Side,
};
pub use merge::MergeOutcome;
pub use oplog::{OpId, OpIdError, OpNotFoundReason, OpRecord, Operation, UndoOutcome};
pub use oplog::{TxnMove, TxnOutcome, TxnResult};
pub use path_history::PathEvent;
pub use protect::{MoveClass, MoveMode};
pub use raw::{MAX_RAW_BATCH, RawBatch, RawBatchOutcome, RawChangeset, RawOutcome, max_raw_batch};
pub use read::{FileSpan, FileSpanRead, ListedEntry, RepoRead, StoredChangeset, TreePage};
pub use rebase::{RebaseOutcome, RebaseRequest, RebaseStatus};
pub use repair::{RepairAction, RepairKind, RepairReport, RepairRequest};
pub use repo::{CasOutcome, LocalRepo, Repo, RepoInfo};
pub use revert::{MAX_REVERT_CHANGESETS, MAX_REVERT_REASON_BYTES, RevertRequest};
pub use swarmops_store::{CasResult, InsertOutcome, RefKind, RefState, StoreError, StoreFormat};
pub use tag::{Applied, TAG_BATCH, TagKind, TagMade, TagObject, TagRead, TagWant};
pub use transfer::AdoptOutcome;
pub use upgrade::UpgradeReport;
pub use verify::{Depth, MismatchCause, VerifyProblem, VerifyReport};
