//! SwarmOps API: the operation contract (operations spec §0, §7).
//!
//! Every operation takes a request type and returns a response type or an [`OpError`]. All of
//! them are serde and JSON Schema types, so the local store, a future remote client and the CLI
//! exchange exactly the same JSON. [`StoreOps`] is the store boundary and [`Identity`] the caller
//! of a mutation. The CLI prints one [`Envelope`] per command and exits with [`OpError::exit`];
//! `swarmops schema` prints [`schema_for_all`], whose snapshot is where contract changes are
//! reviewed.

pub mod auth;
pub mod check;
pub mod envelope;
pub mod error;
pub mod health;
pub mod identity;
pub mod ops;
pub mod queue;
pub mod remote;
pub mod rev;
mod schema;
pub mod serve;
pub mod update;
pub mod wire;

pub use auth::{AuthEntry, AuthLogin, AuthLogout, AuthStatus};
pub use check::{
    CheckExpiredBy, CheckFindingLevel, CheckFindingOut, CheckGroupOut, CheckGroupScope,
    CheckLintFaultOut, CheckLintKind, CheckLintReq, CheckLintResp, CheckListReq, CheckListResp,
    CheckLogEnd, CheckLogLineOut, CheckLogMoreOut, CheckLogReq, CheckLogResp, CheckLogStream,
    CheckNotStarted, CheckOut, CheckOutcome, CheckOutsideOut, CheckPlanCheckOut, CheckPlanErrorOut,
    CheckPlanReason, CheckPlanReq, CheckPlanResp, CheckPlanState, CheckPlanWidened, CheckRecordOut,
    CheckRecordReq, CheckRecordResp, CheckRecordState, CheckReportBlob, CheckReportCounts,
    CheckReportFault, CheckReportFormat, CheckReportOut, CheckReportReadOut, CheckReportState,
    CheckRequiredBy, CheckRunLine, CheckRunOut, CheckRunReq, CheckRunResp, CheckRunsReq,
    CheckRunsResp, CheckRunsSource, CheckSectionOut, CheckSelection, CheckSelectionCheckOut,
    CheckSelectionOut, CheckStage, CheckStatusCheckOut, CheckStatusRecordOut, CheckStatusReq,
    CheckStatusResp, CheckStatusState, CheckUncountedOut, CheckVerdict, CheckWaitReq, CheckWaitsOn,
    DEFAULT_CHECK_LOG_TAIL, DEFAULT_CHECK_RUNS_LIMIT, MAX_CHECK_LOG_TAIL, MAX_CHECK_RUNS_LIMIT,
    MAX_FAILED_LOGS,
};
pub use envelope::{API_VERSION, Envelope, LogCutOut, Meta, RecoveredOut};
pub use error::{ErrorCode, OpError};
pub use identity::Identity;
pub use ops::TouchOut;
pub use ops::{
    Advanced, Attribution, ChangeInput, ChangeOp, ChangeOut, ChangesetDetail, ChangesetSummary,
    CommitReq, CommitResp, ConflictKindOut, ConflictReport, ContentEncoding, ContentInput,
    DEFAULT_DERIVE_LIMIT, DEFAULT_DIFF_CONTEXT, DEFAULT_DIFF_LIMIT, DEFAULT_DIFF_MAX_BYTES,
    DEFAULT_LOG_LIMIT, DEFAULT_MAX_ATTEMPTS, DEFAULT_MAX_BYTES, DEFAULT_MAX_CHANGES,
    DEFAULT_MAX_CHANGESETS, DEFAULT_MAX_CONFLICT_BYTES, DEFAULT_OP_LOG_LIMIT,
    DEFAULT_PATH_HISTORY_LIMIT, DEFAULT_READ_TREE_LIMIT, DeriveReq, DeriveResp, Diff, DiffFormat,
    DiffHunk, DiffLineOut, DiffReq, DiffStatus, EntryKindOut, FileConflictOut, FileContent,
    FileDiff, FileKind, GitExportReq, GitExportResp, GitImportReq, GitImportResp, HunkOut,
    IdentityInfo, InfoReq, InitReq, LandReq, LandResp, LandStatus, LineOp, LineRange, LinesOut,
    LogPage, LogReq, LossyClass, LossyCommitOut, MAX_LAND_ATTEMPTS, MAX_TREE_DEPTH, ModeInput,
    OpChangesetOut, OpLogPage, OpLogReq, OperationKind, OperationOut, PathHistoryEntry,
    PathHistoryPage, PathHistoryReq, ReadFileReq, ReadTreeReq, RefDeleteReq, RefListReq,
    RefListResp, RefMoveOut, RefOut, RefSetReq, RefSetResp, RepoInfo, ShowReq, SignatureFormat,
    SignatureOut, SignatureReport, SignatureStatus, Signatures, StoreOps, TreeEntryOut,
    TreeListing, UndoReq, UndoResp, VerifyFinding, VerifyReport, VerifyReq,
};
pub use ops::{AncestryReq, AncestryResp, DEFAULT_ANCESTRY_LIMIT, MAX_ANCESTRY_LIMIT};
pub use ops::{
    BlobGetReq, BlobGetResp, BlobOut, DEFAULT_BLOB_GET_MAX_BYTES, DEFAULT_CHECK_TIMEOUT_S,
    DEFAULT_WS_STATUS_LIMIT, LandMode, RebaseReq, RebaseResp, RebaseStatus, StatusAfter, WsChange,
    WsChangeKind, WsCheckInput, WsCommitReq, WsCommitResp, WsCreateReq, WsDeleteReq, WsDeleteResp,
    WsDiffReq, WsDiscardReq, WsDiscardResp, WsInfo, WsInfoReq, WsLandReq, WsLandResp, WsList,
    WsListReq, WsMaterializeReq, WsMaterializeResp, WsRebaseAction, WsRebaseReq, WsRebaseResp,
    WsRebasing, WsResolveReq, WsResolveResp, WsState, WsStatus, WsStatusReq,
};
pub use ops::{BlobHasReq, BlobHasResp, BlobPutReq, BlobPutResp};
pub use ops::{
    GcCount, GcReq, GcResp, RefKind, RepairAction, RepairReq, RepairResp, UpgradeReq, UpgradeResp,
    VERIFY_MAX_FINDINGS, VerifySummary,
};
pub use ops::{
    ItemOutcome, LandCheckItemOut, LandCheckReq, LandCheckResp, LandItemIn, PathChange,
    PathSummaryOut,
};
pub use ops::{LandAdmittedOut, LandGroupItemOut, LandGroupReq, LandGroupResp};
pub use ops::{MAX_REF_TXN_MOVES, RefTxnMoveIn, RefTxnReq, RefTxnResp};
pub use ops::{MergeBaseReq, MergeBaseResp};
pub use ops::{RefLogEntryOut, RefLogPage, RefLogReq};
pub use ops::{ResolutionInput, ResolutionsInput, Side};
pub use ops::{ResolveRevReq, ResolvedRev, RevKind};
pub use ops::{RevertReq, RevertResp};
pub use ops::{SnapshotWrite, WsSnapshotReq, WsSnapshotResp};
pub use queue::{
    QueueEnqueueReq, QueueEnqueueResp, QueueEntryOut, QueueEntryState, QueuePublishReq,
    QueuePublishResp, QueuePublishStatus, QueueRemovalIn, QueueRoundItem, QueueRoundReq,
    QueueRoundResp, QueueStatusReq, QueueStatusResp, QueueVerdictReq, QueueWaitReq,
    QueueWithdrawReq, RemovalReason, VerdictState,
};
pub use remote::{
    BranchUpdate, CloneReq, CloneResp, DropReason, DroppedChange, FetchReq, FetchResp, ForgeKind,
    HeadMove, PublishedChange, PushReq, PushResp, PushStatus, RemoteAddReq, RemoteHead, RemoteInfo,
    RemoteList, RemoteListReq, RemoteRemoveReq, RemoteRemoveResp, RemoteSetReq, SyncMode, SyncReq,
    SyncResp, SyncStatus, SyncStatusKind, SyncStatusReq,
};
pub use rev::Rev;
pub use schema::schema_for_all;
pub use serve::{ServeRecord, ServeService};
pub use update::{AutoUpdate, UpdateOut, UpdatePending, UpdatePendingKind};
pub use wire::{
    MAX_CHUNK_BYTES, MAX_WIRE_IDS, MAX_WIRE_LINE, WIRE_PROTOCOL, WIRE_STALL_SECS, WireBlobWant,
    WireChunks, WireCursor, WireGetReq, WireHas, WireHasReq, WireHello, WireHelloReq, WireLandReq,
    WireList, WireListReq, WireMove, WireMoveMode, WireMoveReq, WirePut, WirePutReq, WireRef,
    WireRefs, WireRefsReq, WireRequest,
};
