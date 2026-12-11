//! SwarmOps store: content-addressed object files plus metadata.
//!
//! Objects live in loose, self-verifying files ([`FsObjectStore`]), read whole or handed over in
//! pieces as they decode ([`ObjectStore::read_chunks`]), under a store root whose paths
//! [`Layout`] computes. Metadata lives in `meta/` ([`meta`]), behind the
//! [`MetaStore`] facade: a CRC-framed, append-only [`Journal`] is its source of truth,
//! [`MetaLock`] serializes its writers, the columnar changeset [`Index`] answers lookups by
//! id, id prefix and delta hash, and ref files hold the refs. Values derived from the objects
//! are cached beside them in `meta/derived/` ([`DerivedStore`]), outside the journal. Outside the
//! journal, the external id index ([`ExternalIds`]) tells which changeset an id of another system
//! names, a git commit's oid say. The object store's filesystem access (all but its listing and its
//! header reads, [`ObjectStore::list`] and [`ObjectStore::stat`], which use `std::fs`), the
//! metadata store's writes and the derived values' reads and writes go through [`FsOps`], so tests
//! can count calls and, in a build with the `test-hooks` feature, crash the process mid-write
//! (`CrashAtFs`), fail calls (`FailAtFs`) or check the order of the writes (`OrderCheckFs`).
//!
//! A store has a format ([`StoreFormat`], its `FORMAT` file), which [`Layout`] carries: it names
//! the journal and ref files. [`gc`], [`meta::fsck`], [`meta::upgrade`] and [`MaintLease`] are
//! the maintenance a gc, a repair and an upgrade do. [`flock_wait`] is the bounded wait for a file
//! lock, which [`MetaLock`] and the serving repository's lock wait through.

pub mod error;
pub mod external_ids;
pub mod flock_wait;
pub mod format;
pub mod fs_kind;
pub mod fs_objects;
pub mod fs_ops;
pub mod gc;
pub mod layout;
pub mod maint;
pub mod meta;
#[cfg(feature = "test-hooks")]
pub mod order_check;

pub use error::{FileOp, IoFailure, LimitKind, StoreError};
pub use external_ids::{ExternalEntry, ExternalIds, ExternalPut, ListedEntry, SYSTEM_GIT};
pub use format::{
    DEFAULT_INIT_FORMAT, INIT_FORMATS, StoreFormat, UPGRADE_POISON, UPGRADE_POISON_V3, read_format,
};
pub use fs_kind::check_supported_fs;
pub use fs_objects::{FsObjectStore, MAX_OBJECT_LEN, ObjectStat, ObjectStore, PutOutcome};
#[cfg(feature = "test-hooks")]
pub use fs_objects::{RAW_OBJECTS_ENV, raw_writes_by_default};
pub use fs_ops::{
    CRASH_AT_ENV, FAIL_AT_ENV, FS_CALLS_ENV, FsMethod, FsOps, HookedFs, LEAD_WAIT_ENV, LinkOutcome,
    ORDER_CHECK_ENV, RealFs, StoreFs,
};
#[cfg(feature = "test-hooks")]
pub use fs_ops::{CrashAtFs, FailAt, FailAtFs, FailMode, InjectedError};
pub use gc::{GC_TEMP_GRACE, Leftover, LeftoverKind};
pub use layout::{Layout, is_native_linux_fs};
pub use maint::MaintLease;
#[cfg(feature = "test-hooks")]
pub use meta::features::{Guard, seed_nonces, supported_for_tests, unsupported_for_tests};
pub use meta::features::{MAX_FEATURES, SUPPORTED_FEATURES};
pub use meta::frame::{Base, Fact, FactKind, MAX_FACT_BODY, check_record_id, ref_name_key};
pub use meta::queue::{ANSWER_MAX, ANSWER_POLL, MAX_BATCH, PLAN_BUDGET, REQUEST_MAX, WARNING_MAX};
pub use meta::refs::{
    RefKind, check_move, check_ref_name, check_ref_name_in, check_remote_segment, ref_kind,
};
pub use meta::runs::{MAX_RUNS, RUN_BACKLOG_MAX, RUN_FANOUT, RUN_MIN};
pub use meta::store::Expect;
pub use meta::views::Step;
pub use meta::{
    Answer, BadRecord, CasResult, ChangesetMeta, CommitInfo, DerivedSlot, DerivedStore, Frame,
    FrameUse, IdHits, Index, InsertOutcome, Journal, JournalEntry, LaneLock, Lead, ListedValue,
    LogCut, LookupHits, MetaLock, MetaRead, MetaStore, MetaWrite, Outcome, Planned, Record,
    Recovered, RefFile, RefMismatch, RefMoveEntry, RefState, Request, RequestId, Serve, SortedView,
    StoredValue, TailRepair, Turn, Whose,
};
pub use meta::{MetaCheck, Rebuilt, Upgraded};
#[cfg(feature = "test-hooks")]
pub use order_check::OrderCheckFs;
