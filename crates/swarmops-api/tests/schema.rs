//! The API contract: every type has a JSON Schema, error codes follow the operations spec, the
//! envelope has the spec's shape, and requests and responses keep their wire forms.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use swarmops_api::{
    API_VERSION, Attribution, ChangeInput, ChangeOp, ChangeOut, ChangesetDetail, ChangesetSummary,
    CommitReq, CommitResp, ContentEncoding, ContentInput, DEFAULT_LOG_LIMIT, DEFAULT_MAX_BYTES,
    DEFAULT_MAX_CHANGES, DEFAULT_READ_TREE_LIMIT, EntryKindOut, Envelope, ErrorCode, FileContent,
    FileKind, Identity, IdentityInfo, InfoReq, InitReq, LogCutOut, LogPage, LogReq, Meta,
    ModeInput, OpError, ReadFileReq, ReadTreeReq, RecoveredOut, RefDeleteReq, RefListReq,
    RefListResp, RefSetReq, RefSetResp, RepoInfo, Rev, ShowReq, SignatureOut, Signatures, StoreOps,
    TreeEntryOut, TreeListing, VerifyFinding, VerifyReport, VerifyReq, schema_for_all,
};

/// Requests and the input types inside them.
const REQUESTS: &[&str] = &[
    "CheckReportBlob",
    "CheckReportCounts",
    "AncestryReq",
    "BlobGetReq",
    "BlobHasReq",
    "BlobPutReq",
    "ChangeInput",
    "CheckLintReq",
    "CheckListReq",
    "CheckLogReq",
    "CheckPlanReq",
    "CheckRunReq",
    "CheckRunsReq",
    "CloneReq",
    "CommitReq",
    "DeriveReq",
    "GcReq",
    "DiffReq",
    "FetchReq",
    "GitExportReq",
    "GitImportReq",
    "Identity",
    "InfoReq",
    "InitReq",
    "LandCheckReq",
    "LandGroupReq",
    "LandItemIn",
    "LandReq",
    "LineRange",
    "LogReq",
    "MergeBaseReq",
    "OpLogReq",
    "PathHistoryReq",
    "PushReq",
    "ReadFileReq",
    "ReadTreeReq",
    "RebaseReq",
    "RefDeleteReq",
    "RefListReq",
    "RefLogReq",
    "RefSetReq",
    "RefTxnMoveIn",
    "RefTxnReq",
    "RemoteAddReq",
    "RemoteListReq",
    "RemoteRemoveReq",
    "RemoteSetReq",
    "RepairReq",
    "ResolutionInput",
    "ResolutionsInput",
    "ResolveRevReq",
    "RevertReq",
    "ShowReq",
    "SyncReq",
    "SyncStatusReq",
    "UndoReq",
    "UpgradeReq",
    "VerifyReq",
    "WsCheckInput",
    "WsCommitReq",
    "WsCreateReq",
    "WsDeleteReq",
    "WsDiffReq",
    "WsDiscardReq",
    "WsInfoReq",
    "WsLandReq",
    "WsListReq",
    "WsMaterializeReq",
    "WsRebaseReq",
    "WsResolveReq",
    "WsSnapshotReq",
    "WsStatusReq",
    "QueueEnqueueReq",
    "QueuePublishReq",
    "QueueRemovalIn",
    "QueueRoundReq",
    "QueueStatusReq",
    "QueueVerdictReq",
    "QueueWaitReq",
    "QueueWithdrawReq",
    "CheckRecordReq",
    "CheckStatusReq",
    "CheckWaitReq",
];

/// Responses and the output types inside them.
const RESPONSES: &[&str] = &[
    "CheckRecordOut",
    "CheckRecordResp",
    "CheckStatusResp",
    "CheckStatusCheckOut",
    "CheckStatusRecordOut",
    "CheckOutsideOut",
    "CheckUncountedOut",
    "Advanced",
    "AncestryResp",
    "Attribution",
    "AuthEntry",
    "AuthLogin",
    "AuthLogout",
    "AuthStatus",
    "BlobGetResp",
    "BlobHasResp",
    "BlobOut",
    "BlobPutResp",
    "BranchUpdate",
    "ChangeOut",
    "ChangesetDetail",
    "ChangesetSummary",
    "CheckLintFaultOut",
    "CheckLintResp",
    "CheckListResp",
    "CheckLogLineOut",
    "CheckLogMoreOut",
    "CheckLogResp",
    "CheckOut",
    "CheckPlanCheckOut",
    "CheckPlanErrorOut",
    "CheckPlanResp",
    "CheckFindingOut",
    "CheckGroupOut",
    "CheckReportOut",
    "CheckReportReadOut",
    "CheckRunLine",
    "CheckRunOut",
    "CheckRunResp",
    "CheckRunsResp",
    "CheckSectionOut",
    "CheckSelectionCheckOut",
    "CheckSelectionOut",
    "CloneResp",
    "CommitResp",
    "ConflictReport",
    "DeriveResp",
    "GcCount",
    "GcResp",
    "Diff",
    "DiffHunk",
    "DiffLineOut",
    "DroppedChange",
    "Envelope",
    "FetchResp",
    "FileConflictOut",
    "FileContent",
    "FileDiff",
    "GitExportResp",
    "GitImportResp",
    "HeadMove",
    "HunkOut",
    "IdentityInfo",
    "LandAdmittedOut",
    "LandCheckItemOut",
    "LandCheckResp",
    "LandGroupItemOut",
    "LandGroupResp",
    "LandResp",
    "LinesOut",
    "LogCutOut",
    "LogPage",
    "LossyCommitOut",
    "MergeBaseResp",
    "Meta",
    "OpChangesetOut",
    "OpError",
    "OpLogPage",
    "OperationOut",
    "PathHistoryEntry",
    "PathHistoryPage",
    "PathSummaryOut",
    "PublishedChange",
    "PushResp",
    "RebaseResp",
    "RecoveredOut",
    "RefListResp",
    "RefLogEntryOut",
    "RefLogPage",
    "RefMoveOut",
    "RefOut",
    "RefSetResp",
    "RefTxnResp",
    "RemoteHead",
    "RemoteInfo",
    "RemoteList",
    "RemoteRemoveResp",
    "RepairAction",
    "RepairResp",
    "RepoInfo",
    "ResolvedRev",
    "RevertResp",
    "ServeRecord",
    "SignatureOut",
    "SignatureReport",
    "Signatures",
    "SyncResp",
    "SyncStatus",
    "TouchOut",
    "TreeEntryOut",
    "TreeListing",
    "UndoResp",
    "UpdateOut",
    "UpdatePending",
    "VerifyFinding",
    "UpgradeResp",
    "VerifyReport",
    "VerifySummary",
    "WsChange",
    "WsCommitResp",
    "WsDeleteResp",
    "WsDiscardResp",
    "WsInfo",
    "WsLandResp",
    "WsList",
    "WsMaterializeResp",
    "WsRebaseResp",
    "WsRebasing",
    "WsResolveResp",
    "WsSnapshotResp",
    "WsStatus",
    "QueueEnqueueResp",
    "QueueEntryOut",
    "QueuePublishResp",
    "QueueRoundItem",
    "QueueRoundResp",
    "QueueStatusResp",
];

/// Enums and newtypes, which have no object fields of their own.
const SCALARS: &[&str] = &[
    "CheckRecordState",
    "CheckStatusState",
    "CheckExpiredBy",
    "CheckWaitsOn",
    "CheckRequiredBy",
    "CheckVerdict",
    "AutoUpdate",
    "ChangeOp",
    "CheckLintKind",
    "CheckLogEnd",
    "CheckLogStream",
    "CheckFindingLevel",
    "CheckGroupScope",
    "CheckNotStarted",
    "CheckOutcome",
    "CheckPlanReason",
    "CheckPlanState",
    "CheckPlanWidened",
    "CheckReportFault",
    "CheckReportFormat",
    "CheckReportState",
    "CheckRunsSource",
    "CheckSelection",
    "CheckStage",
    "ConflictKindOut",
    "ContentEncoding",
    "ContentInput",
    "DiffFormat",
    "DiffStatus",
    "DropReason",
    "EntryKindOut",
    "ErrorCode",
    "FileKind",
    "ForgeKind",
    "ItemOutcome",
    "LandMode",
    "LandStatus",
    "LineOp",
    "LossyClass",
    "ModeInput",
    "OperationKind",
    "PathChange",
    "PushStatus",
    "RebaseStatus",
    "Rev",
    "RefKind",
    "RevKind",
    "ServeService",
    "Side",
    "SignatureFormat",
    "SignatureStatus",
    "SnapshotWrite",
    "StatusAfter",
    "SyncMode",
    "SyncStatusKind",
    "UpdatePendingKind",
    "WsChangeKind",
    "WsRebaseAction",
    "WsState",
    "QueueEntryState",
    "QueuePublishStatus",
    "RemovalReason",
    "VerdictState",
];

#[test]
fn every_request_and_response_has_a_json_schema() {
    let all = schema_for_all();
    let all = all
        .as_object()
        .expect("schema_for_all returns an object keyed by type name");
    let expected: BTreeSet<&str> = REQUESTS
        .iter()
        .chain(RESPONSES)
        .chain(SCALARS)
        .copied()
        .collect();
    let actual: BTreeSet<&str> = all.keys().map(String::as_str).collect();
    assert_eq!(actual, expected);

    for (name, schema) in all {
        assert_eq!(
            schema["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{name}"
        );
        assert_eq!(schema["title"], name.as_str(), "{name}");
    }
    // The operations spec (§0) forbids `deny_unknown_fields`: requests and responses alike accept
    // fields they do not know.
    for name in REQUESTS.iter().chain(RESPONSES) {
        assert_eq!(all[*name]["type"], "object", "{name}");
        assert!(
            all[*name].get("additionalProperties").is_none(),
            "{name} must ignore unknown fields"
        );
    }
}

#[test]
fn every_nested_type_is_registered_too() {
    let all = schema_for_all();
    let all = all.as_object().expect("an object keyed by type name");
    for (name, schema) in all {
        let nested = schema.get("$defs").and_then(Value::as_object);
        for inner in nested.into_iter().flat_map(serde_json::Map::keys) {
            assert!(
                all.contains_key(inner),
                "{name} uses {inner}, which schema_for_all does not register"
            );
        }
    }
}

#[test]
fn schema_descriptions_name_no_rust_items() {
    fn check(at: &str, value: &Value) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(text)) = map.get("description") {
                    assert!(!text.contains("::") && !text.contains("[`"), "{at}: {text}");
                }
                for (key, inner) in map {
                    check(&format!("{at}/{key}"), inner);
                }
            }
            Value::Array(items) => {
                for (i, inner) in items.iter().enumerate() {
                    check(&format!("{at}[{i}]"), inner);
                }
            }
            _ => {}
        }
    }
    check("", &schema_for_all());
}

/// Pins every `StoreOps` method's name, request type and response type. Instantiated with
/// `S = dyn StoreOps`, it also proves the trait object-safe.
fn store_ops_signatures<S: StoreOps + ?Sized>() {
    let _: fn(&S, InfoReq) -> Result<RepoInfo, OpError> = S::repo_info;
    let _: fn(&S, &Identity, CommitReq) -> Result<CommitResp, OpError> = S::commit;
    let _: fn(&S, swarmops_api::ResolveRevReq) -> Result<swarmops_api::ResolvedRev, OpError> =
        S::resolve_rev;
    let _: fn(&S, ReadFileReq) -> Result<FileContent, OpError> = S::read_file;
    let _: fn(&S, ReadTreeReq) -> Result<TreeListing, OpError> = S::read_tree;
    let _: fn(&S, ShowReq) -> Result<ChangesetDetail, OpError> = S::show;
    let _: fn(&S, LogReq) -> Result<LogPage, OpError> = S::log;
    let _: fn(&S, swarmops_api::AncestryReq) -> Result<swarmops_api::AncestryResp, OpError> =
        S::ancestry;
    let _: fn(&S, swarmops_api::PathHistoryReq) -> Result<swarmops_api::PathHistoryPage, OpError> =
        S::path_history;
    let _: fn(&S, swarmops_api::DiffReq) -> Result<swarmops_api::Diff, OpError> = S::diff;
    let _: fn(&S, RefListReq) -> Result<RefListResp, OpError> = S::ref_list;
    let _: fn(&S, &Identity, RefSetReq) -> Result<RefSetResp, OpError> = S::ref_set;
    let _: fn(&S, &Identity, RefDeleteReq) -> Result<RefSetResp, OpError> = S::ref_delete;
    let _: fn(&S, VerifyReq) -> Result<VerifyReport, OpError> = S::verify;
    let _: fn(
        &S,
        &Identity,
        swarmops_api::BlobPutReq,
    ) -> Result<swarmops_api::BlobPutResp, OpError> = S::blob_put;
    let _: fn(&S, swarmops_api::BlobHasReq) -> Result<swarmops_api::BlobHasResp, OpError> =
        S::blob_has;
    let _: fn(&S, swarmops_api::DeriveReq) -> Result<swarmops_api::DeriveResp, OpError> = S::derive;
    let _: fn(&S, &Identity, swarmops_api::RebaseReq) -> Result<swarmops_api::RebaseResp, OpError> =
        S::rebase;
    let _: fn(&S, swarmops_api::BlobGetReq) -> Result<swarmops_api::BlobGetResp, OpError> =
        S::blob_get;
    let _: fn(
        &S,
        &Identity,
        swarmops_api::QueueEnqueueReq,
    ) -> Result<swarmops_api::QueueEnqueueResp, OpError> = S::queue_enqueue;
    let _: fn(&S, swarmops_api::QueueStatusReq) -> Result<swarmops_api::QueueStatusResp, OpError> =
        S::queue_status;
    let _: fn(
        &S,
        &Identity,
        swarmops_api::QueueWithdrawReq,
    ) -> Result<swarmops_api::QueueEntryOut, OpError> = S::queue_withdraw;
    let _: fn(
        &S,
        &Identity,
        swarmops_api::CheckRecordReq,
    ) -> Result<swarmops_api::CheckRecordResp, OpError> = S::check_record;
    let _: fn(&S, swarmops_api::CheckStatusReq) -> Result<swarmops_api::CheckStatusResp, OpError> =
        S::check_status;
}

#[test]
fn every_operation_takes_a_request_and_returns_a_response() {
    store_ops_signatures::<dyn StoreOps>();
}

/// Each code's string, exit code and retry advice, written out independently of the crate's
/// table: from the operations spec (§0 exit codes, §1 and §4 names and retryability) where it
/// names the code, from the M1 plan and rulings for `E_UNSUPPORTED_FS`, `E_BUSY` and
/// `E_INTERNAL`, from the M4 plan for `E_NOTHING_TO_UNDO` and `E_OP_NOT_FOUND`, from the M13
/// plan for the four `E_REMOTE_*` codes, from the M5 plan for `E_WS_UNPORTABLE` and
/// `E_CHECK_FAILED` (the other seven M5 codes are the operations spec's), from the M15 design §5
/// for `E_WS_OUTSIDE_PREFIXES` and `E_WS_STALE`, from the M30 plan for `E_CHECK_FILE`, and by the
/// `E_<NAME>` convention for `E_TYPE_CONFLICT`, `E_UNKNOWN_PARENT` and `E_IO`. A new variant fails
/// the test below until its row is added.
const ROWS: &[(ErrorCode, &str, i32, bool)] = &[
    (ErrorCode::ExistsAlready, "E_EXISTS", 1, false),
    (ErrorCode::NotARepo, "E_NOT_A_REPO", 6, false),
    (ErrorCode::IdentityRequired, "E_IDENTITY_REQUIRED", 5, false),
    (ErrorCode::RevNotFound, "E_REV_NOT_FOUND", 6, false),
    (ErrorCode::AmbiguousId, "E_AMBIGUOUS_ID", 1, false),
    (ErrorCode::PathNotFound, "E_PATH_NOT_FOUND", 6, false),
    (ErrorCode::IsDir, "E_IS_DIR", 1, false),
    (ErrorCode::TooLarge, "E_TOO_LARGE", 1, false),
    (ErrorCode::EmptyCommit, "E_EMPTY_COMMIT", 1, false),
    (ErrorCode::TypeConflict, "E_TYPE_CONFLICT", 1, false),
    (ErrorCode::UnknownParent, "E_UNKNOWN_PARENT", 6, false),
    (ErrorCode::CasMismatch, "E_CAS_MISMATCH", 4, true),
    (ErrorCode::RefNotFound, "E_REF_NOT_FOUND", 6, false),
    (ErrorCode::RefNameInvalid, "E_REF_NAME_INVALID", 1, false),
    (ErrorCode::StoreCorrupt, "E_STORE_CORRUPT", 1, false),
    (ErrorCode::InvalidArg, "E_INVALID_ARG", 2, false),
    (ErrorCode::UnsupportedFs, "E_UNSUPPORTED_FS", 1, false),
    (ErrorCode::Io, "E_IO", 1, false),
    (ErrorCode::IoTransient, "E_IO_TRANSIENT", 4, true),
    (ErrorCode::Busy, "E_BUSY", 4, true),
    (ErrorCode::Internal, "E_INTERNAL", 1, false),
    (ErrorCode::Conflict, "E_CONFLICT", 3, false),
    (
        ErrorCode::CasRetryExhausted,
        "E_CAS_RETRY_EXHAUSTED",
        4,
        true,
    ),
    (ErrorCode::NothingToLand, "E_NOTHING_TO_LAND", 1, false),
    (ErrorCode::NothingToUndo, "E_NOTHING_TO_UNDO", 1, false),
    (ErrorCode::OpNotFound, "E_OP_NOT_FOUND", 6, false),
    (ErrorCode::Auth, "E_AUTH", 5, false),
    (ErrorCode::PolicyDenied, "E_POLICY_DENIED", 5, false),
    (ErrorCode::MaintenanceBusy, "E_MAINTENANCE_BUSY", 4, true),
    (ErrorCode::FormatRequired, "E_FORMAT_REQUIRED", 1, false),
    (ErrorCode::TagImmutable, "E_TAG_IMMUTABLE", 1, false),
    (ErrorCode::RefProtected, "E_REF_PROTECTED", 1, false),
    (ErrorCode::GitNotARepo, "E_GIT_NOT_A_REPO", 6, false),
    (ErrorCode::GitRefNotFound, "E_GIT_REF_NOT_FOUND", 6, false),
    (
        ErrorCode::GitImportDiverged,
        "E_GIT_IMPORT_DIVERGED",
        3,
        false,
    ),
    (ErrorCode::GitImportLossy, "E_GIT_IMPORT_LOSSY", 1, false),
    (ErrorCode::GitUnsupported, "E_GIT_UNSUPPORTED", 1, false),
    (ErrorCode::GitRead, "E_GIT_READ", 1, false),
    (
        ErrorCode::GitExportDiverged,
        "E_GIT_EXPORT_DIVERGED",
        3,
        false,
    ),
    (ErrorCode::GitWrite, "E_GIT_WRITE", 1, false),
    (ErrorCode::RemoteDiverged, "E_REMOTE_DIVERGED", 3, false),
    (ErrorCode::RemoteRejected, "E_REMOTE_REJECTED", 5, false),
    (
        ErrorCode::RemoteUnreachable,
        "E_REMOTE_UNREACHABLE",
        4,
        true,
    ),
    (ErrorCode::RemoteNotFound, "E_REMOTE_NOT_FOUND", 6, false),
    (ErrorCode::WsExists, "E_WS_EXISTS", 1, false),
    (ErrorCode::WsNotFound, "E_WS_NOT_FOUND", 6, false),
    (ErrorCode::WsLocked, "E_WS_LOCKED", 4, true),
    (ErrorCode::WsDirty, "E_WS_DIRTY", 1, false),
    (ErrorCode::PathNotEmpty, "E_PATH_NOT_EMPTY", 1, false),
    (
        ErrorCode::UnresolvedConflicts,
        "E_UNRESOLVED_CONFLICTS",
        1,
        false,
    ),
    (ErrorCode::MarkersPresent, "E_MARKERS_PRESENT", 1, false),
    (ErrorCode::WsUnportable, "E_WS_UNPORTABLE", 1, false),
    (
        ErrorCode::WsOutsidePrefixes,
        "E_WS_OUTSIDE_PREFIXES",
        1,
        false,
    ),
    (ErrorCode::WsStale, "E_WS_STALE", 1, false),
    (ErrorCode::CheckFailed, "E_CHECK_FAILED", 1, false),
    (ErrorCode::StoreTooNew, "E_STORE_TOO_NEW", 1, false),
    (ErrorCode::QueueWaitTimeout, "E_QUEUE_WAIT_TIMEOUT", 4, true),
    (ErrorCode::CheckFile, "E_CHECK_FILE", 1, false),
    (ErrorCode::CheckPending, "E_CHECK_PENDING", 4, true),
];

#[test]
fn error_codes_map_to_spec_strings_and_exits() {
    assert_eq!(ErrorCode::CasMismatch.as_str(), "E_CAS_MISMATCH");
    assert_eq!(ErrorCode::CasMismatch.exit(), 4);
    assert!(ErrorCode::CasMismatch.retryable());
    assert_eq!(ErrorCode::IdentityRequired.exit(), 5);
    assert_eq!(ErrorCode::RevNotFound.exit(), 6);
    assert_eq!(ErrorCode::InvalidArg.exit(), 2);
    assert_eq!(ErrorCode::Internal.as_str(), "E_INTERNAL");
    assert_eq!(ErrorCode::Internal.exit(), 1);
    assert!(!ErrorCode::Internal.retryable());

    // ROWS holds one row for each code: none missing, none extra.
    assert_eq!(ROWS.len(), ErrorCode::ALL.len(), "ROWS and ErrorCode::ALL");
    let mut listed = BTreeSet::new();
    for &code in ErrorCode::ALL {
        let &(_, name, exit, retryable) = ROWS
            .iter()
            .find(|row| row.0 == code)
            .unwrap_or_else(|| panic!("{code:?} has no row in ROWS"));
        assert_eq!(
            (code.as_str(), code.exit(), code.retryable()),
            (name, exit, retryable),
            "{code:?}"
        );
        assert_eq!(serde_json::to_value(code).unwrap(), name, "{code:?}");
        assert_eq!(
            serde_json::from_value::<ErrorCode>(json!(name)).unwrap(),
            code
        );
        let error = OpError::new(code, "boom");
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            (name, "boom")
        );
        assert_eq!((error.retryable, error.exit), (retryable, exit));
        assert_eq!((error.details, error.hint), (Map::new(), None));
        assert!(listed.insert(name), "{name} is listed twice");
    }

    // The schema enumerates the enum itself, so ALL cannot miss a variant.
    let schema = schema_for_all();
    let in_schema: BTreeSet<&str> = schema["ErrorCode"]["oneOf"]
        .as_array()
        .expect("ErrorCode's schema is a oneOf of its codes")
        .iter()
        .flat_map(|alt| match (&alt["const"], &alt["enum"]) {
            (Value::String(one), _) => vec![one.as_str()],
            (_, Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
            _ => panic!("unexpected ErrorCode schema alternative {alt}"),
        })
        .collect();
    assert_eq!(listed, in_schema);

    let actual = Map::from_iter([("actual".to_owned(), json!("c9f1"))]);
    let err = OpError::new(ErrorCode::CasMismatch, "main moved")
        .with_details(actual.clone())
        .with_hint("swarmops ref list");
    assert_eq!(err.details, actual);
    assert_eq!(err.hint.as_deref(), Some("swarmops ref list"));
    assert_eq!(err.to_string(), "E_CAS_MISMATCH: main moved");
}

fn meta() -> Meta {
    Meta::new(
        12,
        BTreeMap::from([("main".to_owned(), "c9f1".to_owned())]),
        "trust",
    )
}

#[test]
fn envelope_serializes_without_nulls_for_success() {
    let result = CommitResp::new("c9f1", "7a0b", 2, 1);
    let envelope = Envelope::ok("commit", result, meta());
    assert_eq!(envelope.api, API_VERSION);
    assert_eq!(API_VERSION, 1);

    assert_eq!(
        serde_json::to_value(&envelope).unwrap(),
        json!({
            "ok": true,
            "op": "commit",
            "api": 1,
            "result": {
                "changeset": "c9f1", "root": "7a0b", "files_changed": 2, "blobs_written": 1,
                "replayed": false,
            },
            "meta": {"elapsed_ms": 12, "resolved": {"main": "c9f1"}, "auth": "trust"},
        })
    );
    let text = serde_json::to_string(&envelope).unwrap();
    assert!(!text.contains("null"), "{text}");
    assert!(
        text.starts_with(r#"{"ok":true,"op":"commit","api":1,"result":{"changeset":"c9f1","#),
        "fields keep the spec's order: {text}"
    );
    assert_eq!(
        serde_json::from_str::<Envelope<CommitResp>>(&text).unwrap(),
        envelope
    );
}

/// `meta.recovered` is there only when a write repaired something: after `auth`, every count
/// written out, and `log_cut` only when the journal was cut. It reads back as written, and its
/// schema holds offsets, counts and a flag, no path.
#[test]
fn meta_reports_a_recovery_only_when_a_write_made_one() {
    let mut meta = meta();
    let plain = serde_json::to_string(&meta).unwrap();
    assert_eq!(
        plain,
        r#"{"elapsed_ms":12,"resolved":{"main":"c9f1"},"auth":"trust"}"#
    );
    let counts = r#""frames_rewritten":0,"off_bytes_dropped":0,"index_records_dropped":0,"views_rebuilt":false"#;
    let mut listing = RecoveredOut::default();
    listing.frames_listed = 1;
    listing.records_replayed = 1;
    meta.recovered = Some(listing);
    let listed = serde_json::to_string(&meta).unwrap();
    let want = format!(
        r#"{{"elapsed_ms":12,"resolved":{{"main":"c9f1"}},"auth":"trust","recovered":{{"frames_listed":1,{counts},"records_replayed":1,"refs_replayed":0}}}}"#
    );
    assert_eq!(listed, want);
    assert_eq!(serde_json::from_str::<Meta>(&listed).unwrap(), meta);
    let mut cutting = RecoveredOut::default();
    cutting.log_cut = Some(LogCutOut::new(257, 18));
    meta.recovered = Some(cutting);
    let cut = serde_json::to_string(&meta).unwrap();
    assert!(
        cut.ends_with(&format!(
            r#""recovered":{{"log_cut":{{"at":257,"bytes":18}},"frames_listed":0,{counts},"records_replayed":0,"refs_replayed":0}}}}"#
        )),
        "{cut}"
    );
    assert_eq!(serde_json::from_str::<Meta>(&cut).unwrap(), meta);

    let all = schema_for_all();
    for name in ["RecoveredOut", "LogCutOut"] {
        let properties = all[name]["properties"].as_object().unwrap();
        for (field, schema) in properties {
            let kind = &schema["type"];
            let numeric = kind == "integer" && schema["format"] == "uint64";
            assert!(
                numeric || kind == "boolean" || field == "log_cut",
                "{name}.{field}: {schema}"
            );
        }
    }
}

#[test]
fn envelope_for_failure_carries_the_error_and_no_result() {
    let error = OpError::new(ErrorCode::CasMismatch, "ref main moved")
        .with_details(Map::from_iter([("actual".to_owned(), json!("d00d"))]))
        .with_hint("re-read the ref, then retry with --expect d00d");
    let envelope = Envelope::<RefSetResp>::err("ref_set", error, meta());
    assert_eq!(
        serde_json::to_value(&envelope).unwrap(),
        json!({
            "ok": false,
            "op": "ref_set",
            "api": 1,
            "error": {
                "code": "E_CAS_MISMATCH",
                "message": "ref main moved",
                "retryable": true,
                "exit": 4,
                "details": {"actual": "d00d"},
                "hint": "re-read the ref, then retry with --expect d00d",
            },
            "meta": {"elapsed_ms": 12, "resolved": {"main": "c9f1"}, "auth": "trust"},
        })
    );
    // Without details or a hint both keys are still written: details as `{}`, hint as null.
    let bare = OpError::new(ErrorCode::RevNotFound, "no rev x");
    assert_eq!(
        serde_json::to_string(&bare).unwrap(),
        r#"{"code":"E_REV_NOT_FOUND","message":"no rev x","retryable":false,"exit":6,"details":{},"hint":null}"#
    );
    let text = serde_json::to_string(&envelope).unwrap();
    assert_eq!(
        serde_json::from_str::<Envelope<RefSetResp>>(&text).unwrap(),
        envelope
    );
}

/// Whether `value` meets `branch`, a schema of the keywords the `oneOf` branches in this file
/// use: `required`, `properties` whose schemas are a `const` or a `type`, and `not`. Any other
/// keyword fails the test, so that a branch cannot gain a rule this reading would skip.
fn meets(branch: &Value, value: &Value) -> bool {
    let fields = value.as_object().expect("an object to check");
    let keyword = |(name, rule): (&String, &Value)| match name.as_str() {
        "required" => rule
            .as_array()
            .expect("required is an array")
            .iter()
            .all(|key| fields.contains_key(key.as_str().expect("a key"))),
        "properties" => rule
            .as_object()
            .expect("properties is an object")
            .iter()
            .all(|(key, schema)| fields.get(key).is_none_or(|field| is(schema, field))),
        "not" => !meets(rule, value),
        other => panic!("a keyword this test does not read: {other}"),
    };
    branch
        .as_object()
        .expect("a branch is a schema object")
        .iter()
        .all(keyword)
}

/// Whether `field` is what `schema`, a `const` or a `type`, allows.
fn is(schema: &Value, field: &Value) -> bool {
    let keyword = |(name, rule): (&String, &Value)| match name.as_str() {
        "const" => field == rule,
        "type" => match rule.as_str().expect("a type name") {
            "string" => field.is_string(),
            "null" => field.is_null(),
            other => panic!("a type this test does not read: {other}"),
        },
        other => panic!("a keyword this test does not read: {other}"),
    };
    schema
        .as_object()
        .expect("a property schema is an object")
        .iter()
        .all(keyword)
}

/// The branches of `schema`'s `oneOf` that `value` meets, by their index.
fn branches_met(schema: &Value, value: &Value) -> Vec<usize> {
    let branches = schema["oneOf"].as_array().expect("a oneOf");
    (0..branches.len())
        .filter(|&i| meets(&branches[i], value))
        .collect()
}

/// `Envelope`'s schema says what its two constructors keep: exactly one of `result` (when
/// `ok`) and `error` (when not), the other omitted, and `error` never null. The wire does not
/// change: each constructor's envelope meets its own branch alone, and the shapes they never
/// write meet none.
#[test]
fn envelope_schema_says_exactly_one_outcome() {
    let schema = &schema_for_all()["Envelope"];
    assert_eq!(
        schema["oneOf"],
        json!([
            {"properties": {"ok": {"const": true}}, "required": ["result"],
             "not": {"required": ["error"]}},
            {"properties": {"ok": {"const": false}}, "required": ["error"],
             "not": {"required": ["result"]}},
        ])
    );
    assert_eq!(
        schema["properties"]["error"],
        json!({
            "$ref": "#/$defs/OpError",
            "description": "The failure; present exactly when not `ok`.",
        })
    );
    assert_eq!(schema["required"], json!(["ok", "op", "api", "meta"]));

    let bare = || OpError::new(ErrorCode::RevNotFound, "no rev x");
    let error = serde_json::to_value(bare()).unwrap();
    let ok = serde_json::to_value(Envelope::ok("info", json!({}), meta())).unwrap();
    let failed = serde_json::to_value(Envelope::<Value>::err("info", bare(), meta())).unwrap();
    assert_eq!(branches_met(schema, &ok), [0]);
    assert_eq!(branches_met(schema, &failed), [1]);
    for never in [
        json!({"ok": true, "result": {}, "error": error}),
        json!({"ok": false, "result": {}, "error": error}),
        json!({"ok": true}),
        json!({"ok": false}),
        json!({"ok": true, "error": error}),
        json!({"ok": false, "result": {}}),
    ] {
        assert_eq!(branches_met(schema, &never), [0_usize; 0], "{never}");
    }
}

#[test]
fn error_object_always_carries_details_and_hint() {
    // `details` reads as `{}` when it is missing or null.
    let minimal = json!({"code": "E_IO", "message": "m", "retryable": false, "exit": 1});
    let mut nulls = minimal.clone();
    nulls["details"] = Value::Null;
    nulls["hint"] = Value::Null;
    for wire in [minimal.clone(), nulls] {
        let err: OpError = serde_json::from_value(wire).unwrap();
        assert_eq!((err.details, err.hint), (Map::new(), None));
    }
    let mut listed = minimal;
    listed["details"] = json!([1]);
    assert!(serde_json::from_value::<OpError>(listed).is_err());

    // The schema says what is always written: `details` an object, `hint` a string or null.
    let schema = &schema_for_all()["OpError"];
    assert_eq!(schema["properties"]["details"]["type"], "object");
    assert_eq!(
        schema["properties"]["hint"]["type"],
        json!(["string", "null"])
    );
    assert_eq!(
        schema["required"],
        json!(["code", "message", "retryable", "exit", "details", "hint"])
    );
}

fn with_unknown_field(mut value: Value) -> Value {
    value
        .as_object_mut()
        .expect("an object")
        .insert("zz_unknown".to_owned(), json!(1));
    value
}

/// `minimal` must parse, and parse to the same value with an extra unknown field.
fn assert_ignores_unknown_fields<T: DeserializeOwned + PartialEq + Debug>(
    name: &str,
    minimal: Value,
) {
    let plain: T = serde_json::from_value(minimal.clone())
        .unwrap_or_else(|e| panic!("{name}: the minimal form must parse: {e}"));
    let extended: T = serde_json::from_value(with_unknown_field(minimal))
        .unwrap_or_else(|e| panic!("{name} must ignore unknown fields: {e}"));
    assert_eq!(extended, plain, "{name}");
}

/// `ancestry`'s request and response read past fields they do not know, as the others do.
#[test]
fn ancestry_types_ignore_unknown_fields() {
    assert_ignores_unknown_fields::<swarmops_api::AncestryReq>(
        "AncestryReq",
        json!({"from": "main", "to": "main"}),
    );
    assert_ignores_unknown_fields::<swarmops_api::AncestryResp>(
        "AncestryResp",
        json!({"from": "a", "to": "b", "is_ancestor": false, "merge_bases": [], "merge_bases_truncated": false, "entries": []}),
    );
}

#[test]
fn requests_and_responses_ignore_unknown_fields() {
    assert_ignores_unknown_fields::<InitReq>("InitReq", json!({"path": "/srv/s", "name": "acme"}));
    assert_ignores_unknown_fields::<CommitReq>(
        "CommitReq",
        json!({"message": "m", "changes": [{"path": "a", "op": "delete", "zz_nested": 1}]}),
    );
    assert_ignores_unknown_fields::<ChangeInput>(
        "ChangeInput",
        json!({"path": "a", "op": "delete"}),
    );
    assert_ignores_unknown_fields::<ReadFileReq>(
        "ReadFileReq",
        json!({"rev": "main", "path": "a"}),
    );
    assert_ignores_unknown_fields::<ReadTreeReq>("ReadTreeReq", json!({"rev": "main"}));
    assert_ignores_unknown_fields::<ShowReq>("ShowReq", json!({"rev": "main"}));
    assert_ignores_unknown_fields::<LogReq>("LogReq", json!({}));
    assert_ignores_unknown_fields::<RefSetReq>("RefSetReq", json!({"name": "main", "new": "c9f1"}));
    assert_ignores_unknown_fields::<RefDeleteReq>(
        "RefDeleteReq",
        json!({"name": "main", "expected_old": "c9f1"}),
    );
    assert_ignores_unknown_fields::<Identity>("Identity", json!({"agent": "human/purple"}));
    assert_ignores_unknown_fields::<InfoReq>("InfoReq", json!({}));
    assert_ignores_unknown_fields::<RefListReq>("RefListReq", json!({}));
    assert_ignores_unknown_fields::<VerifyReq>("VerifyReq", json!({"deep": true}));
    assert_ignores_unknown_fields::<swarmops_api::BlobPutReq>(
        "BlobPutReq",
        json!({"content": {"inline": "x"}}),
    );
    assert_ignores_unknown_fields::<swarmops_api::BlobHasReq>("BlobHasReq", json!({"ids": ["b1"]}));

    let signature = json!({"name": "human/purple", "email": "purple@human.swarmops.local", "secs": 0, "offset_secs": 0});
    assert_ignores_unknown_fields::<RepoInfo>(
        "RepoInfo",
        json!({"repo_id": "r", "name": "acme", "store_version": 1, "changesets": 0, "refs": 0}),
    );
    assert_ignores_unknown_fields::<IdentityInfo>("IdentityInfo", json!({"auth": "trust"}));
    assert_ignores_unknown_fields::<CommitResp>(
        "CommitResp",
        json!({"changeset": "c", "root": "t", "files_changed": 1, "blobs_written": 1}),
    );
    assert_ignores_unknown_fields::<FileContent>(
        "FileContent",
        json!({"blob": "b", "size": 1, "kind": "file", "encoding": "utf8", "content": "x", "truncated": false}),
    );
    assert_ignores_unknown_fields::<TreeListing>(
        "TreeListing",
        json!({"entries": [{"name": "src", "kind": "dir", "id": "t", "zz_nested": 1}], "truncated": false}),
    );
    assert_ignores_unknown_fields::<ChangesetDetail>(
        "ChangesetDetail",
        json!({
            "id": "c", "seq": 0, "parents": [], "root": "t",
            "author": {"agent": "human/purple", "zz_nested": 1}, "created_at": 0, "message": "m",
            "changes": [{"path": "a", "op": "put", "kind": "file", "blob": "b"}, {"path": "b", "op": "delete"}],
            "files_changed": 2, "changes_truncated": false,
            "metadata": {"agent": "human/purple"},
            "signatures": {"author": signature, "committer": signature},
        }),
    );
    assert_ignores_unknown_fields::<LogPage>(
        "LogPage",
        json!({"entries": [{"id": "c", "parents": [], "author_agent": "human/purple", "created_at": 0, "title": "t"}], "truncated": false}),
    );
    assert_ignores_unknown_fields::<RefListResp>(
        "RefListResp",
        json!({"refs": [{"name": "main", "target": "c", "version": 1}]}),
    );
    assert_ignores_unknown_fields::<swarmops_api::BlobPutResp>(
        "BlobPutResp",
        json!({"blob": "b1", "size": 1, "written": true}),
    );
    assert_ignores_unknown_fields::<swarmops_api::BlobHasResp>(
        "BlobHasResp",
        json!({"present": ["b1"]}),
    );
    assert_ignores_unknown_fields::<RefSetResp>(
        "RefSetResp",
        json!({"name": "main", "new": "c", "already_applied": false}),
    );
    assert_ignores_unknown_fields::<VerifyReport>(
        "VerifyReport",
        json!({"objects_checked": 0, "changesets_checked": 0, "problems": []}),
    );
    assert_ignores_unknown_fields::<VerifyFinding>(
        "VerifyFinding",
        json!({"kind": "missing_object", "object": "b1", "changeset": "c9f1"}),
    );
    assert_ignores_unknown_fields::<Meta>(
        "Meta",
        json!({"elapsed_ms": 0, "resolved": {}, "auth": "trust"}),
    );
    // A code this client does not know still parses: `code` is a string, not the enum.
    assert_ignores_unknown_fields::<OpError>(
        "OpError",
        json!({"code": "E_FROM_THE_FUTURE", "message": "m", "retryable": false, "exit": 1}),
    );
    assert_ignores_unknown_fields::<Envelope<Value>>(
        "Envelope",
        json!({"ok": true, "op": "info", "api": 1, "result": {}, "meta": {"elapsed_ms": 0, "resolved": {}, "auth": "trust"}}),
    );
}

#[test]
fn omitted_request_fields_take_their_defaults() {
    assert_eq!(DEFAULT_MAX_BYTES, 1024 * 1024);
    assert_eq!(DEFAULT_LOG_LIMIT, 50);
    assert_eq!(
        serde_json::from_value::<InfoReq>(json!({})).unwrap(),
        InfoReq::default()
    );
    assert_eq!(
        serde_json::from_value::<RefListReq>(json!({})).unwrap(),
        RefListReq::default()
    );
    assert_eq!(
        serde_json::from_value::<VerifyReq>(json!({})).unwrap(),
        VerifyReq::default()
    );
    assert_eq!(
        serde_json::from_value::<ReadFileReq>(json!({"rev": "main", "path": "src/lib.rs"}))
            .unwrap(),
        ReadFileReq::new(Rev::from("main"), "src/lib.rs")
    );
    assert_eq!(
        serde_json::from_value::<LogReq>(json!({})).unwrap(),
        LogReq::default()
    );
    assert_eq!(
        serde_json::from_value::<RefSetReq>(json!({"name": "main", "new": "c9f1"})).unwrap(),
        RefSetReq::new("main", Rev::from("c9f1"))
    );
    assert_eq!(
        serde_json::from_value::<CommitReq>(json!({"message": "m", "changes": []})).unwrap(),
        CommitReq::new(Vec::new(), "m")
    );
}

#[test]
fn change_lists_and_enums_use_their_wire_forms() {
    let wire = json!({
        "message": "add files",
        "changes": [
            {"path": "a.txt", "op": "put", "content": {"inline": "hi\n"}},
            {"path": "bin/run", "op": "put", "content": {"base64": "AAE="}, "mode": "exec"},
            {"path": "link", "op": "put", "content": {"file": "./target.txt"}, "mode": "symlink"},
            {"path": "old.txt", "op": "delete"},
        ],
    });
    let commit: CommitReq = serde_json::from_value(wire).unwrap();
    let put = |path: &str, content: ContentInput, mode: Option<ModeInput>| {
        let mut change = ChangeInput::new(path, ChangeOp::Put);
        change.content = Some(content);
        change.mode = mode;
        change
    };
    assert_eq!(
        commit,
        CommitReq::new(
            vec![
                put("a.txt", ContentInput::Inline("hi\n".to_owned()), None),
                put(
                    "bin/run",
                    ContentInput::Base64("AAE=".to_owned()),
                    Some(ModeInput::Exec)
                ),
                put(
                    "link",
                    ContentInput::File("./target.txt".to_owned()),
                    Some(ModeInput::Symlink)
                ),
                ChangeInput::new("old.txt", ChangeOp::Delete),
            ],
            "add files"
        )
    );
    // Serializing writes no nulls for the options left out, and keeps the spec's field order
    // (`{parent, changes}, message, allow_empty`).
    let mut rooted = CommitReq::new(vec![commit.changes[3].clone()], "m");
    rooted.parent = Some(Rev::from("main"));
    rooted.allow_empty = true;
    assert_eq!(
        serde_json::to_string(&rooted).unwrap(),
        r#"{"parent":"main","changes":[{"path":"old.txt","op":"delete"}],"message":"m","allow_empty":true}"#
    );

    assert_eq!(serde_json::to_value(Rev::from("main~2")).unwrap(), "main~2");
    assert_eq!(
        serde_json::to_value([ModeInput::File, ModeInput::Exec, ModeInput::Symlink]).unwrap(),
        json!(["file", "exec", "symlink"])
    );
    assert_eq!(
        serde_json::to_value([
            EntryKindOut::File,
            EntryKindOut::Exec,
            EntryKindOut::Symlink,
            EntryKindOut::Dir
        ])
        .unwrap(),
        json!(["file", "exec", "symlink", "dir"])
    );
    assert_eq!(
        serde_json::to_value([FileKind::File, FileKind::Exec, FileKind::Symlink]).unwrap(),
        json!(["file", "exec", "symlink"])
    );
    assert_eq!(
        serde_json::to_value([ContentEncoding::Utf8, ContentEncoding::Base64]).unwrap(),
        json!(["utf8", "base64"])
    );
    for bad in [
        json!({"inline": "x", "base64": "eA=="}),
        json!({"carrier_pigeon": "c9f1"}),
        json!("x"),
    ] {
        assert!(
            serde_json::from_value::<ContentInput>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    assert!(serde_json::from_value::<ChangeOp>(json!("rename")).is_err());
    assert!(serde_json::from_value::<ModeInput>(json!("dir")).is_err());
    assert!(serde_json::from_value::<FileKind>(json!("dir")).is_err());
}

/// A commit's `advance` sits between `message` and `allow_empty`, as the operations spec's row
/// has it. A commit that advanced a ref says so in `advanced`, whose `old` is omitted for a root
/// commit's move, which created the ref; a commit that advanced none omits `advanced` (no null).
#[test]
fn a_commit_that_advances_a_ref_says_so() {
    let mut advancing = CommitReq::new(Vec::new(), "m");
    advancing.parent = Some(Rev::from("c9f0"));
    advancing.advance = Some("main".to_owned());
    advancing.allow_empty = true;
    assert_eq!(
        serde_json::to_string(&advancing).unwrap(),
        r#"{"parent":"c9f0","changes":[],"message":"m","advance":"main","allow_empty":true}"#
    );
    let moved = |old: Option<&str>| {
        let mut moved = swarmops_api::Advanced::new("main", "c9f1", false);
        moved.old = old.map(str::to_owned);
        moved
    };
    let resp = |parent: Option<&str>, advanced| {
        let mut resp = CommitResp::new("c9f1", "7a0b", 1, 1);
        resp.parent = parent.map(str::to_owned);
        resp.advanced = advanced;
        resp
    };
    let cases = [
        (
            resp(Some("c9f0"), Some(moved(Some("c9f0")))),
            json!({"name": "main", "old": "c9f0", "new": "c9f1", "already_applied": false}),
        ),
        (
            resp(None, Some(moved(None))),
            json!({"name": "main", "new": "c9f1", "already_applied": false}),
        ),
    ];
    for (resp, advanced) in cases {
        let value = serde_json::to_value(&resp).unwrap();
        assert_eq!(value["advanced"], advanced);
        assert_eq!(serde_json::from_value::<CommitResp>(value).unwrap(), resp);
    }
    let plain = serde_json::to_value(resp(Some("c9f0"), None)).unwrap();
    assert!(plain.get("advanced").is_none(), "{plain}");
}

fn signature() -> SignatureOut {
    SignatureOut::new(
        "agent/worker-17",
        "worker-17@agent.swarmops.local",
        1_760_000_000,
        0,
    )
}

#[test]
fn responses_follow_the_spec_shape_and_field_order() {
    let mut info = RepoInfo::new("r1", "acme", 1, 3, 1);
    info.main = Some("c9f1".to_owned());
    assert_eq!(
        serde_json::to_string(&info).unwrap(),
        r#"{"repo_id":"r1","name":"acme","main":"c9f1","store_version":1,"changesets":3,"refs":1}"#
    );

    let mut author = Attribution::new("agent/worker-17");
    author.run_id = Some("run-3".to_owned());
    let mut added = ChangeOut::new("a.txt", ChangeOp::Put);
    added.kind = Some(FileKind::File);
    added.blob = Some("b1".to_owned());
    let detail = ChangesetDetail::new(
        "c9f1",
        7,
        vec!["b0b0".to_owned()],
        "7a0b",
        author,
        1_760_000_000_000,
        "add files",
        vec![added, ChangeOut::new("old.txt", ChangeOp::Delete)],
        3,
        true,
        BTreeMap::from([
            ("agent".to_owned(), "agent/worker-17".to_owned()),
            ("run_id".to_owned(), "run-3".to_owned()),
        ]),
        Signatures::new(signature(), signature()),
    );
    let text = serde_json::to_string(&detail).unwrap();
    let git = r#"{"name":"agent/worker-17","email":"worker-17@agent.swarmops.local","secs":1760000000,"offset_secs":0}"#;
    assert_eq!(
        text,
        [
            r#"{"id":"c9f1","seq":7,"parents":["b0b0"],"root":"7a0b","#,
            r#""author":{"agent":"agent/worker-17","run_id":"run-3"},"#,
            r#""created_at":1760000000000,"message":"add files","#,
            r#""changes":[{"path":"a.txt","op":"put","kind":"file","blob":"b1"},{"path":"old.txt","op":"delete"}],"#,
            r#""files_changed":3,"changes_truncated":true,"#,
            r#""metadata":{"agent":"agent/worker-17","run_id":"run-3"},"#,
            &format!(r#""signatures":{{"author":{git},"committer":{git}}}}}"#),
        ]
        .concat()
    );
    assert_eq!(
        serde_json::from_str::<ChangesetDetail>(&text).unwrap(),
        detail
    );
    // `created_at` is Unix milliseconds (operations spec §5), never negative.
    let all = schema_for_all();
    for name in ["ChangesetDetail", "ChangesetSummary"] {
        assert_eq!(
            all[name]["properties"]["created_at"]["format"], "uint64",
            "{name}"
        );
    }

    let file = FileContent::new(
        "b1",
        3,
        FileKind::Exec,
        ContentEncoding::Utf8,
        "hi\n",
        false,
    );
    assert_eq!(
        serde_json::to_string(&file).unwrap(),
        r#"{"blob":"b1","size":3,"kind":"exec","encoding":"utf8","content":"hi\n","truncated":false}"#
    );
}

#[test]
fn ref_moves_carry_warnings_only_when_there_are_some() {
    let mut moved = RefSetResp::new("main", false);
    moved.old = Some("b0b0".to_owned());
    moved.new = Some("c9f1".to_owned());
    assert_eq!(
        serde_json::to_string(&moved).unwrap(),
        r#"{"name":"main","old":"b0b0","new":"c9f1","already_applied":false}"#
    );
    moved.warnings.push("the ref move is committed".to_owned());
    let text = serde_json::to_string(&moved).unwrap();
    assert_eq!(
        text,
        r#"{"name":"main","old":"b0b0","new":"c9f1","already_applied":false,"warnings":["the ref move is committed"]}"#
    );
    assert_eq!(serde_json::from_str::<RefSetResp>(&text).unwrap(), moved);
}

/// `RefSetReq`'s schema says what `ref set` checks: exactly one of `expected_old` and
/// `create`. Of the five shapes a request can take, the two that the operation accepts (its
/// side is `ref_set_takes_exactly_one_of_expected_old_and_create` in the ops tests) meet one
/// branch each, and the three it refuses meet none: both, neither, and a null `expected_old`.
/// The wire does not change: each shape still reads as a `RefSetReq`.
#[test]
fn ref_set_schema_says_exactly_one_of_expected_old_and_create() {
    let schema = &schema_for_all()["RefSetReq"];
    assert_eq!(
        schema["oneOf"],
        json!([
            {"required": ["expected_old"],
             "properties": {"expected_old": {"type": "string"}, "create": {"const": false}}},
            {"required": ["create"],
             "properties": {"create": {"const": true}, "expected_old": {"type": "null"}}},
        ])
    );
    // The shape, what it adds to a name and a new target, the branches it meets, and whether
    // the operation takes it.
    for (shape, fields, met, accepted) in [
        (
            "{expected_old}",
            json!({"expected_old": "b0b0"}),
            vec![0],
            true,
        ),
        ("{create}", json!({"create": true}), vec![1], true),
        (
            "{expected_old, create}",
            json!({"expected_old": "b0b0", "create": true}),
            vec![],
            false,
        ),
        ("{}", json!({}), vec![], false),
        (
            "{expected_old: null}",
            json!({"expected_old": null}),
            vec![],
            false,
        ),
    ] {
        let mut req = json!({"name": "main", "new": "c9f1"});
        for (key, value) in fields.as_object().unwrap() {
            req[key] = value.clone();
        }
        assert_eq!(branches_met(schema, &req), met, "{shape}");
        assert_eq!(met.len() == 1, accepted, "{shape}");
        serde_json::from_value::<RefSetReq>(req).unwrap_or_else(|e| panic!("{shape}: {e}"));
    }
}

/// `verify`'s report carries `findings` beside `problems`, for a program to act on: a finding
/// requires only its `kind`, a string with no list of values, so that a client reads kinds
/// newer than its own; it has no message, since `problems` holds the line at the same index; a
/// report written before findings existed reads as having none; and a finding omits the keys
/// its kind does not use and calls its ref `ref`.
#[test]
fn verify_report_carries_findings_beside_problems() {
    let all = schema_for_all();
    let report = &all["VerifyReport"];
    assert_eq!(
        report["properties"]["findings"]["items"],
        json!({"$ref": "#/$defs/VerifyFinding"})
    );
    assert_eq!(report["properties"]["findings"]["type"], "array");
    assert_eq!(report["properties"]["findings"]["default"], json!([]));
    assert_eq!(
        report["required"],
        json!(["objects_checked", "changesets_checked", "problems"])
    );
    let finding = &all["VerifyFinding"];
    assert_eq!(finding["required"], json!(["kind"]));
    assert_eq!(finding["properties"]["kind"]["type"], "string");
    assert!(finding["properties"]["kind"].get("enum").is_none());
    let keys: BTreeSet<&str> = finding["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "kind",
            "object",
            "changeset",
            "parent",
            "seq",
            "offset",
            "ref",
            "cause",
            "system",
            "key",
            "derivation"
        ])
    );

    let before: VerifyReport = serde_json::from_value(
        json!({"objects_checked": 3, "changesets_checked": 1, "problems": []}),
    )
    .unwrap();
    assert_eq!(before.findings, []);
    let mut dangling = VerifyFinding::new("dangling_ref");
    dangling.ref_name = Some("main".to_owned());
    let mut report = VerifyReport::new(
        3,
        1,
        vec!["ref main names no changeset in the store".to_owned()],
    );
    report.findings = vec![dangling];
    let text = serde_json::to_string(&report).unwrap();
    assert_eq!(
        text,
        r#"{"objects_checked":3,"changesets_checked":1,"problems":["ref main names no changeset in the store"],"findings":[{"kind":"dangling_ref","ref":"main"}],"truncated":false,"found":1}"#
    );
    assert_eq!(serde_json::from_str::<VerifyReport>(&text).unwrap(), report);
    let mut clean = report;
    clean.problems = Vec::new();
    clean.findings = Vec::new();
    clean.found = 0;
    assert_eq!(
        serde_json::to_string(&clean).unwrap(),
        r#"{"objects_checked":3,"changesets_checked":1,"problems":[],"findings":[],"truncated":false,"found":0}"#
    );
}

#[test]
fn listings_page_with_truncated_and_cursor() {
    // Default pages within the operations spec's 64 KiB target for a default response (§9).
    assert_eq!(DEFAULT_READ_TREE_LIMIT, 250);
    assert_eq!(DEFAULT_MAX_CHANGES, 400);
    assert_eq!(DEFAULT_LOG_LIMIT, 50);
    // An empty page is a mistake: limits start at 1, and 0 is `E_INVALID_ARG`.
    let all = schema_for_all();
    for (name, field) in [
        ("ReadTreeReq", "limit"),
        ("LogReq", "limit"),
        ("ShowReq", "max_changes"),
    ] {
        assert_eq!(
            all[name]["properties"][field]["minimum"], 1,
            "{name}.{field}"
        );
    }
    assert_eq!(
        serde_json::from_value::<ReadTreeReq>(json!({"rev": "main"})).unwrap(),
        ReadTreeReq::new(Rev::from("main"))
    );
    let mut paged = ReadTreeReq::new("main");
    paged.path = Some("src".to_owned());
    paged.depth = 1;
    paged.limit = 2;
    paged.cursor = Some("b.rs".to_owned());
    assert_eq!(
        serde_json::from_value::<ReadTreeReq>(
            json!({"rev": "main", "path": "src", "limit": 2, "cursor": "b.rs"})
        )
        .unwrap(),
        paged
    );
    assert_eq!(
        serde_json::from_value::<ShowReq>(json!({"rev": "main"})).unwrap(),
        ShowReq::new(Rev::from("main"))
    );
    let mut resumed = LogReq::default();
    resumed.limit = DEFAULT_LOG_LIMIT;
    resumed.cursor = Some("c9f1".to_owned());
    assert_eq!(
        serde_json::from_value::<LogReq>(json!({"cursor": "c9f1"})).unwrap(),
        resumed
    );

    let entry = |name: &str| TreeEntryOut::new(name.to_owned(), EntryKindOut::File, "b1");
    let mut page = TreeListing::new(vec![entry("a.rs"), entry("b.rs")], true);
    page.cursor = Some("b.rs".to_owned());
    assert_eq!(
        serde_json::to_string(&page).unwrap(),
        r#"{"entries":[{"name":"a.rs","kind":"file","id":"b1"},{"name":"b.rs","kind":"file","id":"b1"}],"truncated":true,"cursor":"b.rs"}"#
    );
    let last = TreeListing::new(vec![entry("c.rs")], false);
    assert_eq!(
        serde_json::to_string(&last).unwrap(),
        r#"{"entries":[{"name":"c.rs","kind":"file","id":"b1"}],"truncated":false}"#
    );

    let mut log = LogPage::new(
        vec![ChangesetSummary::new(
            "c9f1",
            vec!["b0b0".to_owned()],
            "human/purple",
            1_760_000_000_000,
            "add files",
        )],
        true,
    );
    log.cursor = Some("c9f1".to_owned());
    assert_eq!(
        serde_json::to_string(&log).unwrap(),
        r#"{"entries":[{"id":"c9f1","parents":["b0b0"],"author_agent":"human/purple","created_at":1760000000000,"title":"add files"}],"truncated":true,"cursor":"c9f1"}"#
    );
}

/// `docs/architecture.md` says how many types `swarmops schema` prints, and the count is the
/// schema's: it drifted as types were added (41 for 42, then 44 for 45).
#[test]
fn the_architecture_overview_counts_the_schema_s_types() {
    const OVERVIEW: &str = include_str!("../../../docs/architecture.md");
    let text = OVERVIEW.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = text
        .split_once("prints the JSON Schema of ")
        .and_then(|(_, rest)| rest.split_once(" types"))
        .and_then(|(count, _)| count.parse::<usize>().ok());
    let types = schema_for_all().as_object().map(Map::len);
    assert_eq!(
        said, types,
        "docs/architecture.md: `swarmops schema` prints the JSON Schema of <n> types"
    );
}

/// `path_history` and `log`'s `paths` (M2 Task 15).
mod path_history {
    use swarmops_api::{
        DEFAULT_PATH_HISTORY_LIMIT, PathHistoryEntry, PathHistoryPage, PathHistoryReq,
    };

    use super::*;

    /// A history request takes `main` and 50 entries by default, a limit of at least 1, and a
    /// cursor; `log`'s `paths` default to none and are omitted when empty. A page keeps the spec's
    /// field order, an entry after a delete has no kind and no id, and both ignore fields they do
    /// not know.
    #[test]
    fn history_requests_and_pages_keep_their_wire_form() {
        assert_eq!(DEFAULT_PATH_HISTORY_LIMIT, 50);
        let all = schema_for_all();
        assert_eq!(all["PathHistoryReq"]["properties"]["limit"]["minimum"], 1);
        assert_eq!(all["PathHistoryReq"]["required"], json!(["path"]));
        assert_eq!(
            serde_json::from_value::<PathHistoryReq>(json!({"path": "src"})).unwrap(),
            PathHistoryReq::new("src")
        );
        let mut req = PathHistoryReq::new("src/");
        req.rev = Some(Rev::from("main~1"));
        req.limit = 2;
        req.cursor = Some("c9f1".to_owned());
        assert_eq!(
            serde_json::to_string(&req).unwrap(),
            r#"{"rev":"main~1","path":"src/","limit":2,"cursor":"c9f1"}"#
        );
        assert_ignores_unknown_fields::<PathHistoryReq>("PathHistoryReq", json!({"path": "a"}));

        let log = serde_json::from_value::<LogReq>(json!({"paths": ["src", "README.md"]})).unwrap();
        assert_eq!(log.paths, ["src", "README.md"]);
        let mut every = log.clone();
        every.paths = Vec::new();
        let every = serde_json::to_value(every).unwrap();
        assert!(every.get("paths").is_none(), "{every}");
        assert_eq!(
            serde_json::to_value(&log).unwrap()["paths"],
            json!(["src", "README.md"])
        );
        assert!(
            all["LogReq"]["required"]
                .as_array()
                .is_none_or(|required| !required.contains(&json!("paths")))
        );

        let entry = |changeset: &str, put: bool| {
            let op = if put { ChangeOp::Put } else { ChangeOp::Delete };
            let mut entry =
                PathHistoryEntry::new(changeset, op, "human/purple", 1_760_000_000_000, "t");
            entry.kind = put.then_some(EntryKindOut::Dir);
            entry.id = put.then(|| "7a0b".to_owned());
            entry
        };
        let mut page =
            PathHistoryPage::new("src", vec![entry("c9f1", false), entry("b0b0", true)], true);
        page.cursor = Some("b0b0".to_owned());
        let text = serde_json::to_string(&page).unwrap();
        assert_eq!(
            text,
            [
                r#"{"path":"src","entries":["#,
                r#"{"changeset":"c9f1","op":"delete","author_agent":"human/purple","created_at":1760000000000,"title":"t"},"#,
                r#"{"changeset":"b0b0","op":"put","kind":"dir","id":"7a0b","author_agent":"human/purple","created_at":1760000000000,"title":"t"}"#,
                r#"],"truncated":true,"cursor":"b0b0"}"#,
            ]
            .concat()
        );
        assert_eq!(
            serde_json::from_str::<PathHistoryPage>(&text).unwrap(),
            page
        );
        assert_ignores_unknown_fields::<PathHistoryPage>(
            "PathHistoryPage",
            json!({"path": "a", "entries": [{"changeset": "c", "op": "put", "kind": "file", "id": "b", "author_agent": "human/purple", "created_at": 0, "title": "t", "zz_nested": 1}], "truncated": false}),
        );
        assert_eq!(
            all["PathHistoryEntry"]["properties"]["created_at"]["format"],
            "uint64"
        );
    }
}

/// A blob named by id is `{"blob": "<id>"}` content, beside `inline`, `base64` and `file`, and
/// `blob_put` and `blob_has` keep their wire forms: `blob_put` takes any content and answers
/// with the blob's id, size and whether it wrote it; `blob_has` takes ids and gives the present
/// ones.
#[test]
fn blobs_by_id_use_their_wire_forms() {
    use swarmops_api::{BlobHasReq, BlobHasResp, BlobPutReq, BlobPutResp};

    let id = "ab".repeat(32);
    let change: ChangeInput =
        serde_json::from_value(json!({"path": "a.bin", "op": "put", "content": {"blob": id}}))
            .unwrap();
    assert_eq!(change.content, Some(ContentInput::Blob(id.clone())));
    assert_eq!(
        serde_json::to_value(&change).unwrap(),
        json!({"path": "a.bin", "op": "put", "content": {"blob": id}})
    );
    let put: BlobPutReq = serde_json::from_value(json!({"content": {"base64": "AAE="}})).unwrap();
    assert_eq!(put.content, ContentInput::Base64("AAE=".to_owned()));
    let stored = BlobPutResp::new(id.clone(), 2, false);
    assert_eq!(
        serde_json::to_string(&stored).unwrap(),
        format!(r#"{{"blob":"{id}","size":2,"written":false}}"#)
    );
    let has: BlobHasReq = serde_json::from_value(json!({"ids": [id]})).unwrap();
    assert_eq!(has.ids, vec![id.clone()]);
    let present = BlobHasResp::new(vec![id.clone()]);
    assert_eq!(
        serde_json::to_string(&present).unwrap(),
        format!(r#"{{"present":["{id}"]}}"#)
    );
}

/// `read_file` at an offset or by lines, and `read_tree` to a depth with sizes (operations spec
/// §1): their defaults, their bounds in the schema, and their wire forms.
mod spans {
    use swarmops_api::{LineRange, MAX_TREE_DEPTH};

    use super::*;

    #[test]
    fn offsets_lines_and_depths_take_their_defaults_and_bounds() {
        assert_eq!(MAX_TREE_DEPTH, 64);
        let all = schema_for_all();
        assert_eq!(all["ReadFileReq"]["properties"]["offset"]["default"], 0);
        let depth = &all["ReadTreeReq"]["properties"]["depth"];
        assert_eq!(
            (&depth["default"], &depth["minimum"], &depth["maximum"]),
            (&json!(1), &json!(1), &json!(MAX_TREE_DEPTH))
        );
        for field in ["first", "last"] {
            assert_eq!(
                all["LineRange"]["properties"][field]["minimum"], 1,
                "{field}"
            );
        }
        let by_lines = json!({"rev": "main", "path": "a", "lines": {"first": 3, "last": 5}});
        let req: ReadFileReq = serde_json::from_value(by_lines).unwrap();
        assert_eq!((req.offset, req.lines), (0, Some(LineRange::new(3, 5))));
        let req: ReadTreeReq = serde_json::from_value(json!({"rev": "main"})).unwrap();
        assert_eq!(req.depth, 1);
    }

    #[test]
    fn a_part_of_a_file_and_an_entry_below_say_where_they_are() {
        let mut part =
            FileContent::new("b1", 30, FileKind::File, ContentEncoding::Utf8, "x\n", true);
        part.offset = Some(10);
        part.lines = Some(LineRange::new(3, 5));
        part.next_offset = Some(12);
        assert_eq!(
            serde_json::to_string(&part).unwrap(),
            r#"{"blob":"b1","size":30,"kind":"file","encoding":"utf8","content":"x\n","truncated":true,"offset":10,"lines":{"first":3,"last":5},"next_offset":12}"#
        );
        let mut below = TreeEntryOut::new("b.rs", EntryKindOut::File, "b1");
        below.path = Some("a/b.rs".to_owned());
        below.size = Some(10);
        assert_eq!(
            serde_json::to_string(&below).unwrap(),
            r#"{"name":"b.rs","path":"a/b.rs","kind":"file","size":10,"id":"b1"}"#
        );
    }
}

/// `derive`'s request and response (operations spec §1): `after` and `limit`, 1,000 frames by
/// default, in; the counts and `next` out, `next` omitted when there is none.
mod derive {
    use swarmops_api::{DEFAULT_DERIVE_LIMIT, DeriveReq, DeriveResp};

    use super::*;

    #[test]
    fn derive_takes_after_and_limit_and_gives_counts_and_next() {
        assert_eq!(DEFAULT_DERIVE_LIMIT, 1000);
        let defaults: DeriveReq = serde_json::from_value(json!({})).unwrap();
        let mut expected = DeriveReq::default();
        expected.limit = DEFAULT_DERIVE_LIMIT;
        assert_eq!(defaults, expected);
        assert_ignores_unknown_fields::<DeriveReq>("DeriveReq", json!({"after": 7}));
        assert_ignores_unknown_fields::<DeriveResp>(
            "DeriveResp",
            json!({"derived": 1, "cached": 2, "next": 7}),
        );
        let mut req = DeriveReq::default();
        req.limit = 5;
        assert_eq!(serde_json::to_value(&req).unwrap(), json!({"limit": 5}));
        let resp = DeriveResp::new(1, 2);
        let printed = serde_json::to_string(&resp).unwrap();
        assert_eq!(
            printed, r#"{"derived":1,"cached":2}"#,
            "in this order, next omitted"
        );
    }
}

/// `diff`'s request and page on the wire (operations spec §1).
mod diff {
    use swarmops_api::{
        DEFAULT_DIFF_CONTEXT, DEFAULT_DIFF_LIMIT, DEFAULT_DIFF_MAX_BYTES, Diff, DiffFormat,
        DiffHunk, DiffLineOut, DiffReq, DiffStatus, FileDiff, LineOp,
    };

    use super::*;

    /// A request needs only `from` and `to`: the rest default to `names`, three lines of
    /// context, 500 files and 32 KiB, and an unknown field is ignored. It writes its fields in
    /// the spec's order, without nulls or an empty `paths`; its limits start at 1; and its
    /// format and a page's statuses and line operations have their wire names.
    #[test]
    fn diff_requests_keep_their_defaults_and_wire_names() {
        assert_eq!(
            (
                DEFAULT_DIFF_LIMIT,
                DEFAULT_DIFF_MAX_BYTES,
                DEFAULT_DIFF_CONTEXT
            ),
            (500, 32_768, 3)
        );
        let minimal = json!({"from": "main~1", "to": "main"});
        let req: DiffReq = serde_json::from_value(minimal.clone()).unwrap();
        let mut expected = DiffReq::new("main~1", "main");
        expected.format = DiffFormat::Names;
        expected.context = DEFAULT_DIFF_CONTEXT;
        expected.limit = DEFAULT_DIFF_LIMIT;
        expected.max_bytes = DEFAULT_DIFF_MAX_BYTES;
        assert_eq!(req, expected);
        assert_ignores_unknown_fields::<DiffReq>("DiffReq", minimal);
        assert_eq!(
            serde_json::to_string(&req).unwrap(),
            r#"{"from":"main~1","to":"main","format":"names","context":3,"limit":500,"max_bytes":32768}"#
        );
        let mut full = req;
        full.paths = vec!["src".to_owned()];
        full.format = DiffFormat::Unified;
        full.cursor = Some("src/a.rs".to_owned());
        assert_eq!(
            serde_json::to_string(&full).unwrap(),
            r#"{"from":"main~1","to":"main","paths":["src"],"format":"unified","context":3,"limit":500,"cursor":"src/a.rs","max_bytes":32768}"#
        );
        let all = schema_for_all();
        let schema = &all["DiffReq"];
        assert_eq!(schema["required"], json!(["from", "to"]));
        for field in ["limit", "max_bytes"] {
            assert_eq!(schema["properties"][field]["minimum"], 1, "{field}");
        }
        assert_eq!(
            serde_json::to_value([DiffFormat::Names, DiffFormat::Stat, DiffFormat::Unified])
                .unwrap(),
            json!(["names", "stat", "unified"])
        );
        assert_eq!(
            serde_json::to_value([
                DiffStatus::Added,
                DiffStatus::Deleted,
                DiffStatus::Modified,
                DiffStatus::TypeChanged
            ])
            .unwrap(),
            json!(["added", "deleted", "modified", "type_changed"])
        );
        assert_eq!(
            serde_json::to_value([LineOp::Context, LineOp::Add, LineOp::Remove]).unwrap(),
            json!(["context", "add", "remove"])
        );
        assert!(serde_json::from_value::<DiffFormat>(json!("patch")).is_err());
    }

    /// A page: each file writes only the fields its format gives (a `names` file its path and
    /// status, a `unified` one everything), in the spec's order, without nulls; the page reads
    /// back as written, and ignores fields it does not know, a file's too.
    #[test]
    fn diff_pages_write_what_each_format_gives() {
        let named = FileDiff::new("a.txt", DiffStatus::Deleted);
        let line = |op, text: &str| DiffLineOut::new(op, text.to_owned());
        let mut unified = FileDiff::new("b.txt", DiffStatus::Modified);
        unified.old_kind = Some(FileKind::File);
        unified.new_kind = Some(FileKind::Exec);
        unified.old_blob = Some("b0".to_owned());
        unified.new_blob = Some("b1".to_owned());
        unified.binary = Some(false);
        unified.insertions = Some(1);
        unified.deletions = Some(1);
        unified.hunks = Some(vec![DiffHunk::new(
            1,
            1,
            1,
            1,
            vec![line(LineOp::Remove, "x\n"), line(LineOp::Add, "y")],
        )]);
        unified.hunks_truncated = Some(true);
        let mut page = Diff::new("c0", "c1", vec![named, unified], true);
        page.cursor = Some("b.txt".to_owned());
        let text = serde_json::to_string(&page).unwrap();
        assert_eq!(
            text,
            [
                r#"{"from":"c0","to":"c1","files":[{"path":"a.txt","status":"deleted"},"#,
                r#"{"path":"b.txt","status":"modified","old_kind":"file","new_kind":"exec","#,
                r#""old_blob":"b0","new_blob":"b1","binary":false,"insertions":1,"deletions":1,"#,
                r#""hunks":[{"old_start":1,"old_lines":1,"new_start":1,"new_lines":1,"lines":"#,
                r#"[{"op":"remove","text":"x\n"},{"op":"add","text":"y"}]}],"#,
                r#""hunks_truncated":true}],"truncated":true,"cursor":"b.txt"}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<Diff>(&text).unwrap(), page);
        assert_ignores_unknown_fields::<Diff>(
            "Diff",
            json!({"from": "c0", "to": "c1", "files": [{"path": "a", "status": "added", "zz_nested": 1}], "truncated": false}),
        );
    }
}

/// `resolve_rev` takes a revision and answers with the full id of the changeset it names and its
/// kind, `ref` or `changeset` in snake case; both ignore fields they do not know, as every request
/// and response does.
#[test]
fn resolve_rev_uses_its_wire_forms() {
    use swarmops_api::{ResolveRevReq, ResolvedRev, RevKind};

    assert_ignores_unknown_fields::<ResolveRevReq>("ResolveRevReq", json!({"rev": "main~1"}));
    assert_ignores_unknown_fields::<ResolvedRev>("ResolvedRev", json!({"id": "c", "kind": "ref"}));
    let resolved = ResolvedRev::new("c", RevKind::Changeset);
    assert_eq!(
        serde_json::to_value(&resolved).unwrap(),
        json!({"id": "c", "kind": "changeset"})
    );
    assert_eq!(serde_json::to_value(RevKind::Ref).unwrap(), "ref");
}

/// `git import`'s contract (M3 Decisions 7, 13 and 14): a request with its defaults, the
/// classes of content an import may take lossily, the response, and six error codes. The
/// operation runs on the client, as `init` does, so it is no `StoreOps` method.
mod git_import {
    use serde_json::json;
    use swarmops_api::{
        ErrorCode, GitImportReq, GitImportResp, LossyClass, LossyCommitOut, OpError, schema_for_all,
    };

    use super::assert_ignores_unknown_fields;

    /// A request names only the repository: it imports what `HEAD` reaches into `main`, and
    /// takes nothing lossily. The schema gives the same defaults, and the other fields are taken
    /// as given and written back in the operations spec's order.
    #[test]
    fn a_git_import_request_takes_its_defaults() {
        assert_eq!(
            serde_json::from_value::<GitImportReq>(json!({"git_path": "x"})).unwrap(),
            GitImportReq::new("x")
        );
        assert!(serde_json::from_value::<GitImportReq>(json!({"git_ref": "HEAD"})).is_err());
        let schema = &schema_for_all()["GitImportReq"];
        assert_eq!(schema["required"], json!(["git_path"]));
        let properties = &schema["properties"];
        assert_eq!(properties["git_ref"]["default"], "HEAD");
        assert_eq!(properties["target_ref"]["default"], "main");
        assert_eq!(properties["lossy"]["default"], json!([]));
        assert_eq!(
            properties["lossy"]["items"],
            json!({"$ref": "#/$defs/LossyClass"})
        );

        let wire = r#"{"git_path":"../example","git_ref":"refs/heads/stable","target_ref":"release/example","lossy":["gitlinks","tree_order"]}"#;
        let req: GitImportReq = serde_json::from_str(wire).unwrap();
        let mut expected = GitImportReq::new("../example");
        expected.git_ref = "refs/heads/stable".to_owned();
        expected.target_ref = "release/example".to_owned();
        expected.lossy = vec![LossyClass::Gitlinks, LossyClass::TreeOrder];
        assert_eq!(req, expected);
        assert_eq!(serde_json::to_string(&req).unwrap(), wire);
        assert_ignores_unknown_fields::<GitImportReq>("GitImportReq", json!({"git_path": "x"}));
    }

    /// The six classes have one spelling each, the one `git.lossy` metadata and the CLI's
    /// `--lossy` use: snake case, as `as_str` gives it, in `ALL`'s order; the schema lists the
    /// same six, each with what an import does to it.
    #[test]
    fn lossy_classes_are_snake_case() {
        let names = [
            "gitlinks",
            "paths",
            "modes",
            "tree_order",
            "empty_trees",
            "nonstandard",
        ];
        assert_eq!(serde_json::to_value(LossyClass::ALL).unwrap(), json!(names));
        for (class, name) in LossyClass::ALL.into_iter().zip(names) {
            assert_eq!(class.as_str(), name);
            assert_eq!(
                serde_json::from_value::<LossyClass>(json!(name)).unwrap(),
                class
            );
        }
        for wrong in [
            "TreeOrder",
            "treeOrder",
            "tree-order",
            "empty_tree",
            "all",
            "",
        ] {
            assert!(
                serde_json::from_value::<LossyClass>(json!(wrong)).is_err(),
                "{wrong}"
            );
        }
        let schema = &schema_for_all()["LossyClass"];
        let listed: Vec<&str> = schema["oneOf"]
            .as_array()
            .expect("LossyClass's schema is a oneOf of its classes")
            .iter()
            .map(|class| {
                assert!(class["description"].is_string(), "{class}");
                class["const"].as_str().expect("one class a branch")
            })
            .collect();
        assert_eq!(listed, names);
    }

    /// `E_GIT_IMPORT_DIVERGED` exits 3, the conflict exit; a repository or a ref that is not
    /// there exits 6, as the store's own not-founds do; the rest exit 1. None is retryable:
    /// running the same import again meets the same source.
    #[test]
    fn the_git_error_codes_have_their_exits() {
        for (code, name, exit) in [
            (ErrorCode::GitNotARepo, "E_GIT_NOT_A_REPO", 6),
            (ErrorCode::GitRefNotFound, "E_GIT_REF_NOT_FOUND", 6),
            (ErrorCode::GitImportDiverged, "E_GIT_IMPORT_DIVERGED", 3),
            (ErrorCode::GitImportLossy, "E_GIT_IMPORT_LOSSY", 1),
            (ErrorCode::GitUnsupported, "E_GIT_UNSUPPORTED", 1),
            (ErrorCode::GitRead, "E_GIT_READ", 1),
        ] {
            assert_eq!(
                (code.as_str(), code.exit(), code.retryable()),
                (name, exit, false),
                "{code:?}"
            );
            assert!(ErrorCode::ALL.contains(&code), "{name}");
            assert_eq!(serde_json::to_value(code).unwrap(), name);
            let error = OpError::new(code, "m");
            assert_eq!(
                (error.code.as_str(), error.exit, error.retryable),
                (name, exit, false)
            );
        }
    }

    /// The response follows the operations spec's field order; `old_head` is omitted when the
    /// import created the target, and `warnings` when there are none, while `lossy` and
    /// `lossy_total` are always written. A lossy commit names the git commit, its changeset and
    /// its classes.
    #[test]
    fn a_git_import_response_follows_the_spec_shape() {
        let created = GitImportResp::new(5, 0, "c9f1", "4b82", "main", true, Vec::new(), 0);
        assert_eq!(
            serde_json::to_string(&created).unwrap(),
            r#"{"imported":5,"skipped":0,"head_changeset":"c9f1","git_head_sha":"4b82","target_ref":"main","ref_moved":true,"lossy":[],"lossy_total":0}"#
        );
        let mut again = created;
        again.imported = 3;
        again.skipped = 1;
        again.old_head = Some("b0b0".to_owned());
        again.lossy = vec![LossyCommitOut::new(
            "4b82",
            "c9f1",
            vec![LossyClass::EmptyTrees, LossyClass::Gitlinks],
        )];
        again.lossy_total = 1;
        again.warnings = vec!["the ref move is committed".to_owned()];
        let text = serde_json::to_string(&again).unwrap();
        assert_eq!(
            text,
            [
                r#"{"imported":3,"skipped":1,"head_changeset":"c9f1","git_head_sha":"4b82","#,
                r#""target_ref":"main","ref_moved":true,"old_head":"b0b0","#,
                r#""lossy":[{"commit":"4b82","changeset":"c9f1","classes":["empty_trees","gitlinks"]}],"#,
                r#""lossy_total":1,"warnings":["the ref move is committed"]}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<GitImportResp>(&text).unwrap(), again);

        let all = schema_for_all();
        assert_eq!(
            all["GitImportResp"]["required"],
            json!([
                "imported",
                "skipped",
                "head_changeset",
                "git_head_sha",
                "target_ref",
                "ref_moved",
                "lossy",
                "lossy_total"
            ])
        );
        assert_eq!(
            all["LossyCommitOut"]["required"],
            json!(["commit", "changeset", "classes"])
        );
        assert_ignores_unknown_fields::<GitImportResp>(
            "GitImportResp",
            json!({
                "imported": 0, "skipped": 1, "head_changeset": "c9f1", "git_head_sha": "4b82",
                "target_ref": "main", "ref_moved": false, "old_head": "c9f1",
                "lossy": [{"commit": "4b82", "changeset": "c9f1", "classes": ["paths"], "zz_nested": 1}],
                "lossy_total": 1,
            }),
        );
        assert_ignores_unknown_fields::<LossyCommitOut>(
            "LossyCommitOut",
            json!({"commit": "4b82", "changeset": "c9f1", "classes": []}),
        );
    }
}

/// `git export`'s contract (M8 Decisions 1, 8 to 11): a request with its defaults, the
/// response, and two error codes. The operation runs on the client, as `init` and `git import`
/// do, so it is no `StoreOps` method.
mod git_export {
    use serde_json::json;
    use swarmops_api::{ErrorCode, GitExportReq, GitExportResp, OpError, schema_for_all};

    use super::assert_ignores_unknown_fields;

    /// A request names only the repository: it exports `main` into the branch `main`, and a
    /// diverged branch stops it. The schema gives the same defaults, the other fields are taken
    /// as given and written back in the operations spec's order, and `git_path` says that it is
    /// read and written on the caller's host.
    #[test]
    fn a_git_export_request_takes_its_defaults() {
        assert_eq!(
            serde_json::from_value::<GitExportReq>(json!({"git_path": "x"})).unwrap(),
            GitExportReq::new("x")
        );
        assert!(serde_json::from_value::<GitExportReq>(json!({"branch": "main"})).is_err());
        let schema = &schema_for_all()["GitExportReq"];
        assert_eq!(schema["required"], json!(["git_path"]));
        let properties = &schema["properties"];
        assert_eq!(properties["source_ref"]["default"], "main");
        assert_eq!(properties["branch"]["default"], "main");
        assert_eq!(properties["force"]["default"], false);
        let path = properties["git_path"]["description"].as_str().unwrap();
        assert!(path.contains("caller's host"), "{path}");

        let wire = r#"{"git_path":"../example","source_ref":"release/example","branch":"stable","force":true}"#;
        let req: GitExportReq = serde_json::from_str(wire).unwrap();
        let mut expected = GitExportReq::new("../example");
        expected.source_ref = "release/example".to_owned();
        expected.branch = "stable".to_owned();
        expected.force = true;
        assert_eq!(req, expected);
        assert_eq!(serde_json::to_string(&req).unwrap(), wire);
        assert_ignores_unknown_fields::<GitExportReq>("GitExportReq", json!({"git_path": "x"}));
    }

    /// `E_GIT_EXPORT_DIVERGED` exits 3, the conflict exit, as `E_GIT_IMPORT_DIVERGED` does;
    /// `E_GIT_WRITE` exits 1. Neither is retryable: running the same export again meets the
    /// same branch, and a hint says what to do first.
    #[test]
    fn the_git_export_codes_have_their_exits() {
        for (code, name, exit) in [
            (ErrorCode::GitExportDiverged, "E_GIT_EXPORT_DIVERGED", 3),
            (ErrorCode::GitWrite, "E_GIT_WRITE", 1),
        ] {
            assert_eq!(
                (code.as_str(), code.exit(), code.retryable()),
                (name, exit, false),
                "{code:?}"
            );
            assert!(ErrorCode::ALL.contains(&code), "{name}");
            assert_eq!(serde_json::to_value(code).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<ErrorCode>(json!(name)).unwrap(),
                code
            );
            let error = OpError::new(code, "m");
            assert_eq!(
                (error.code.as_str(), error.exit, error.retryable),
                (name, exit, false)
            );
        }
    }

    /// The response follows the operations spec's field order; `old_sha` is omitted when the
    /// export created the branch, and `warnings` when there are none, while the counts and
    /// flags are always written.
    #[test]
    fn a_git_export_response_omits_what_it_lacks() {
        let created = GitExportResp::new(5, 17, "c9f1", "4b82", "main", true, false, 0);
        let value = serde_json::to_value(&created).unwrap();
        assert!(value.get("old_sha").is_none(), "{value}");
        assert!(value.get("warnings").is_none(), "{value}");
        assert_eq!(
            serde_json::to_string(&created).unwrap(),
            [
                r#"{"exported":5,"objects_written":17,"head_changeset":"c9f1","#,
                r#""head_sha":"4b82","branch":"main","branch_moved":true,"#,
                r#""incremental":false,"rewritten":0}"#,
            ]
            .concat()
        );
        let mut again = created;
        again.exported = 1;
        again.objects_written = 3;
        again.old_sha = Some("b0b0".to_owned());
        again.incremental = true;
        again.rewritten = 2;
        again.warnings = vec!["2 exported commits are new commits".to_owned()];
        let text = serde_json::to_string(&again).unwrap();
        assert_eq!(
            text,
            [
                r#"{"exported":1,"objects_written":3,"head_changeset":"c9f1","#,
                r#""head_sha":"4b82","branch":"main","old_sha":"b0b0","branch_moved":true,"#,
                r#""incremental":true,"rewritten":2,"#,
                r#""warnings":["2 exported commits are new commits"]}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<GitExportResp>(&text).unwrap(), again);

        assert_eq!(
            schema_for_all()["GitExportResp"]["required"],
            json!([
                "exported",
                "objects_written",
                "head_changeset",
                "head_sha",
                "branch",
                "branch_moved",
                "incremental",
                "rewritten"
            ])
        );
        assert_ignores_unknown_fields::<GitExportResp>(
            "GitExportResp",
            json!({
                "exported": 0, "objects_written": 0, "head_changeset": "c9f1",
                "head_sha": "4b82", "branch": "main", "branch_moved": false,
                "incremental": true, "rewritten": 0,
            }),
        );
    }
}

/// `update`'s result and the values inside it.
mod update {
    use serde_json::json;
    use swarmops_api::{AutoUpdate, UpdateOut, UpdatePending, UpdatePendingKind, schema_for_all};

    use super::assert_ignores_unknown_fields;

    /// Whether an install updates itself is one of eight words: `on`, and one for each thing
    /// that turns it off. The schema lists the same eight, in the order that decides.
    #[test]
    fn automatic_update_is_on_or_off_for_a_named_reason() {
        let values = [
            (AutoUpdate::On, "on"),
            (AutoUpdate::OffSourceBuild, "off_source_build"),
            (AutoUpdate::OffNoReceipt, "off_no_receipt"),
            (AutoUpdate::Off, "off"),
            (AutoUpdate::OffEnv, "off_env"),
            (AutoUpdate::OffCi, "off_ci"),
            (AutoUpdate::OffContainer, "off_container"),
            (AutoUpdate::OffOwner, "off_owner"),
        ];
        for (value, word) in values {
            assert_eq!(serde_json::to_value(value).unwrap(), word);
            assert_eq!(
                serde_json::from_value::<AutoUpdate>(json!(word)).unwrap(),
                value
            );
        }
        let all = schema_for_all();
        let listed: Vec<&str> = all["AutoUpdate"]["oneOf"]
            .as_array()
            .expect("one schema a value")
            .iter()
            .filter_map(|one| one["const"].as_str())
            .collect();
        let words: Vec<&str> = values.iter().map(|(_, word)| *word).collect();
        assert_eq!(listed, words);
        assert!(serde_json::from_value::<AutoUpdate>(json!("maybe")).is_err());
    }

    /// A result that installed nothing and looked for nothing holds three fields; every other
    /// one is omitted until it is known, and they are written in the documented order.
    #[test]
    fn an_update_result_omits_what_it_lacks() {
        let status = UpdateOut::new("0.12.0", false, AutoUpdate::OffSourceBuild);
        assert_eq!(
            serde_json::to_string(&status).unwrap(),
            r#"{"current":"0.12.0","updated":false,"auto_update":"off_source_build"}"#
        );
        assert_eq!(
            schema_for_all()["UpdateOut"]["required"],
            json!(["current", "updated", "auto_update"])
        );

        let mut pending = UpdatePending::new(UpdatePendingKind::Updated, "0.13.0");
        pending.from = Some("0.12.0".to_owned());
        let mut updated = UpdateOut::new("0.13.0", true, AutoUpdate::On);
        updated.previous = Some("0.12.0".to_owned());
        updated.latest = Some("0.13.0".to_owned());
        updated.dir = Some("/home/me/.local/bin".to_owned());
        updated.notes = Some("https://example.com/v0.13.0".to_owned());
        updated.pending = Some(pending);
        let text = serde_json::to_string(&updated).unwrap();
        assert_eq!(
            text,
            [
                r#"{"current":"0.13.0","previous":"0.12.0","latest":"0.13.0","updated":true,"#,
                r#""auto_update":"on","dir":"/home/me/.local/bin","#,
                r#""notes":"https://example.com/v0.13.0","#,
                r#""pending":{"kind":"updated","from":"0.12.0","to":"0.13.0"}}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<UpdateOut>(&text).unwrap(), updated);
        assert_ignores_unknown_fields::<UpdateOut>(
            "UpdateOut",
            json!({"current": "0.12.0", "updated": false, "auto_update": "on"}),
        );
    }

    /// A pending note names its kind and the release it is about; only an update that happened
    /// has a version it replaced.
    #[test]
    fn a_pending_note_is_one_of_three_kinds() {
        for (kind, word) in [
            (UpdatePendingKind::Updated, "updated"),
            (UpdatePendingKind::Available, "available"),
            (UpdatePendingKind::Failed, "failed"),
        ] {
            assert_eq!(
                serde_json::to_string(&UpdatePending::new(kind, "0.13.0")).unwrap(),
                format!(r#"{{"kind":"{word}","to":"0.13.0"}}"#)
            );
        }
        assert_eq!(
            schema_for_all()["UpdatePending"]["required"],
            json!(["kind", "to"])
        );
        assert_ignores_unknown_fields::<UpdatePending>(
            "UpdatePending",
            json!({"kind": "available", "to": "0.13.0"}),
        );
    }
}

/// `check list`'s and `check run`'s requests and results (M30, M31).
mod check {
    use serde_json::json;
    use swarmops_api::{
        CheckFindingLevel, CheckFindingOut, CheckGroupOut, CheckGroupScope, CheckLintFaultOut,
        CheckLintKind, CheckLintReq, CheckLintResp, CheckListReq, CheckListResp, CheckLogEnd,
        CheckLogLineOut, CheckLogReq, CheckLogResp, CheckLogStream, CheckNotStarted, CheckOut,
        CheckOutcome, CheckPlanCheckOut, CheckPlanReason, CheckPlanReq, CheckPlanResp,
        CheckPlanState, CheckPlanWidened, CheckReportFault, CheckReportFormat, CheckReportOut,
        CheckReportReadOut, CheckReportState, CheckRunLine, CheckRunOut, CheckRunReq, CheckRunResp,
        CheckRunsReq, CheckRunsResp, CheckRunsSource, CheckSectionOut, CheckStage,
        DEFAULT_CHECK_RUNS_LIMIT, ItemOutcome, MAX_CHECK_RUNS_LIMIT, MAX_FAILED_LOGS, Rev,
        schema_for_all,
    };

    /// A request for the run lines names a workspace; no filter, the first page of 100 when it
    /// names nothing else, and its limit is 1 to 1,000 in the schema.
    #[test]
    fn a_check_runs_request_defaults_to_the_newest_page() {
        let read: CheckRunsReq = serde_json::from_value(json!({"workspace": "w"})).unwrap();
        assert_eq!(read, CheckRunsReq::new("w"));
        assert_eq!((read.limit, DEFAULT_CHECK_RUNS_LIMIT), (100, 100));
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r#"{"workspace":"w","limit":100}"#
        );
        let mut filtered = CheckRunsReq::new("w");
        filtered.checks = vec!["unit".to_owned()];
        filtered.tree = Some("abcdef012345".to_owned());
        filtered.outcomes = vec![CheckOutcome::Failed, CheckOutcome::TimedOut];
        filtered.run = Some("0193".to_owned());
        filtered.since = Some(1);
        filtered.until = Some(2);
        filtered.limit = 5;
        filtered.cursor = Some("r1.x".to_owned());
        let text = serde_json::to_string(&filtered).unwrap();
        assert_eq!(
            text,
            [
                r#"{"workspace":"w","checks":["unit"],"tree":"abcdef012345","#,
                r#""outcomes":["failed","timed_out"],"run":"0193","since":1,"until":2,"#,
                r#""limit":5,"cursor":"r1.x"}"#,
            ]
            .concat()
        );
        assert_eq!(
            serde_json::from_str::<CheckRunsReq>(&text).unwrap(),
            filtered
        );
        let schema = &schema_for_all()["CheckRunsReq"];
        assert_eq!(schema["required"], json!(["workspace"]));
        let limit = &schema["properties"]["limit"];
        assert_eq!(
            (&limit["minimum"], &limit["maximum"]),
            (&json!(1), &json!(1_000))
        );
        assert_eq!(MAX_CHECK_RUNS_LIMIT, 1_000);
        assert_ignores_unknown_fields::<CheckRunsReq>("CheckRunsReq", json!({"workspace": "w"}));
    }

    /// A page of run lines in the documented order: where it was read from, its lines, and the
    /// cursor and the skipped count only when there is one.
    #[test]
    fn a_check_runs_page_omits_what_it_lacks() {
        let empty = CheckRunsResp::new(false, "/w/.swarmws/check-runs");
        assert_eq!(
            serde_json::to_string(&empty).unwrap(),
            [
                r#"{"vouched":false,"source":"run_lines","dir":"/w/.swarmws/check-runs","#,
                r#""runs":[],"scanned":0}"#,
            ]
            .concat()
        );
        let mut page = CheckRunsResp::new(true, "/lines");
        page.runs = vec![CheckRunLine::new(
            1,
            "0193",
            "unit",
            CheckStage::BeforeLand,
            CheckOutcome::Passed,
        )];
        page.cursor = Some("r1.1.0193.1.unit".to_owned());
        page.scanned = 3;
        page.skipped = 2;
        let text = serde_json::to_string(&page).unwrap();
        assert!(
            text.ends_with(r#""cursor":"r1.1.0193.1.unit","scanned":3,"skipped":2}"#),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<CheckRunsResp>(&text).unwrap(), page);
        assert_eq!(
            serde_json::to_value(CheckRunsSource::RunLines).unwrap(),
            json!("run_lines")
        );
        assert_eq!(
            schema_for_all()["CheckRunsResp"]["required"],
            json!(["vouched", "source", "dir", "runs", "scanned"])
        );
        assert_ignores_unknown_fields::<CheckRunsResp>(
            "CheckRunsResp",
            json!({"vouched": true, "source": "run_lines", "dir": "/l", "runs": [], "scanned": 0}),
        );
    }

    /// A plan's request names a head and nothing else: `main`, every stage and every check when
    /// it names no more.
    #[test]
    fn a_check_plan_request_names_a_head() {
        let read: CheckPlanReq = serde_json::from_value(json!({"head": "h"})).unwrap();
        assert_eq!(read, CheckPlanReq::new("h"));
        assert_eq!(read.target, "main");
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r#"{"head":"h","target":"main"}"#
        );
        assert_eq!(
            schema_for_all()["CheckPlanReq"]["required"],
            json!(["head"])
        );
        let mut asked = CheckPlanReq::new("h");
        asked.base = Some(Rev::from("b"));
        asked.idempotency_key = Some("k".to_owned());
        asked.stage = Some(CheckStage::Manual);
        asked.checks = vec!["docs".to_owned()];
        let text = serde_json::to_string(&asked).unwrap();
        assert_eq!(
            text,
            [
                r#"{"head":"h","base":"b","target":"main","idempotency_key":"k","#,
                r#""stage":"manual","checks":["docs"]}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<CheckPlanReq>(&text).unwrap(), asked);
        assert_ignores_unknown_fields::<CheckPlanReq>("CheckPlanReq", json!({"head": "h"}));
    }

    /// A plan's answer writes what it knows in the documented order and omits the rest; the
    /// states, the reasons and the causes of a widening are the words the roadmap names.
    #[test]
    fn a_check_plan_result_omits_what_it_lacks() {
        let least = CheckPlanResp::new(true, Vec::new());
        assert_eq!(
            serde_json::to_string(&least).unwrap(),
            r#"{"vouched":true,"checks":[]}"#
        );
        let mut check = CheckPlanCheckOut::new(
            "docs",
            CheckPlanState::NotApplicable,
            CheckPlanReason::NoInputChanged,
            "ab",
        );
        assert_eq!(
            serde_json::to_string(&check).unwrap(),
            [
                r#"{"name":"docs","state":"not_applicable","reason":"no_input_changed","#,
                r#""definition_digest":"ab","stages":["before-land"]}"#,
            ]
            .concat()
        );
        check.needs = vec!["build".to_owned()];
        check.needed_by = Some("site".to_owned());
        let mut plan = CheckPlanResp::new(false, vec![check]);
        plan.file = Some(".swarmops/checks.toml".to_owned());
        plan.version = Some(1);
        plan.stage = Some(CheckStage::BeforeLand);
        plan.target = Some("main".to_owned());
        plan.onto = Some("o".to_owned());
        plan.head = Some("h".to_owned());
        plan.workspace = Some("w".to_owned());
        plan.outcome = Some(ItemOutcome::Clean);
        plan.tree = Some("t".to_owned());
        plan.changed = Some(3);
        plan.widened_by = Some(CheckPlanWidened::EditsOutside);
        plan.removed = vec!["old".to_owned()];
        let text = serde_json::to_string(&plan).unwrap();
        let head = [
            r#"{"vouched":false,"file":".swarmops/checks.toml","version":1,"#,
            r#""stage":"before-land","target":"main","onto":"o","head":"h","workspace":"w","#,
            r#""outcome":"clean","tree":"t","changed":3,"widened_by":"edits_outside","#,
            r#""checks":[{"#,
        ]
        .concat();
        assert!(text.starts_with(&head), "{text}");
        assert!(text.ends_with(r#"],"removed":["old"]}"#), "{text}");
        assert_eq!(serde_json::from_str::<CheckPlanResp>(&text).unwrap(), plan);
        assert_eq!(
            schema_for_all()["CheckPlanResp"]["required"],
            json!(["vouched", "checks"])
        );
        for (state, word) in [
            (CheckPlanState::Run, "run"),
            (CheckPlanState::NotApplicable, "not_applicable"),
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), json!(word));
        }
        for (reason, word) in [
            (CheckPlanReason::InputChanged, "input_changed"),
            (CheckPlanReason::WholeTree, "whole_tree"),
            (CheckPlanReason::DefinitionChanged, "definition_changed"),
            (CheckPlanReason::Widened, "widened"),
            (CheckPlanReason::Needed, "needed"),
            (CheckPlanReason::NoInputChanged, "no_input_changed"),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), json!(word));
        }
        for (cause, word) in [
            (CheckPlanWidened::ChangesUnknown, "changes_unknown"),
            (CheckPlanWidened::PathUnreadable, "path_unreadable"),
            (CheckPlanWidened::ChangesTruncated, "changes_truncated"),
            (CheckPlanWidened::Conflict, "conflict"),
            (CheckPlanWidened::DefinitionsMerged, "definitions_merged"),
            (CheckPlanWidened::EditsOutside, "edits_outside"),
        ] {
            assert_eq!(serde_json::to_value(cause).unwrap(), json!(word));
        }
        assert_ignores_unknown_fields::<CheckPlanResp>(
            "CheckPlanResp",
            json!({"vouched": true, "checks": []}),
        );
        assert_ignores_unknown_fields::<CheckPlanCheckOut>(
            "CheckPlanCheckOut",
            json!({"name": "a", "state": "run", "reason": "widened", "definition_digest": "ab"}),
        );
    }

    /// A log's request names the workspace and the check; the newest run and 1,000 lines when
    /// it names neither.
    #[test]
    fn a_check_log_request_defaults_to_the_newest_run() {
        let read: CheckLogReq =
            serde_json::from_value(json!({"workspace": "w", "check": "unit"})).unwrap();
        assert_eq!(read, CheckLogReq::new("w", "unit"));
        assert_eq!((read.run.as_deref(), read.tail), (None, 1_000));
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r#"{"workspace":"w","check":"unit","tail":1000}"#
        );
        assert_eq!(
            schema_for_all()["CheckLogReq"]["required"],
            json!(["workspace"])
        );
        assert_ignores_unknown_fields::<CheckLogReq>(
            "CheckLogReq",
            json!({"workspace": "w", "check": "unit"}),
        );
    }

    /// A log's request for the failed checks names no check: `{workspace, failed: true}` reads
    /// and writes back, and a request of a check writes no `failed`.
    #[test]
    fn a_check_log_request_asks_for_a_check_or_for_the_failed_ones() {
        let read: CheckLogReq =
            serde_json::from_value(json!({"workspace": "w", "failed": true})).unwrap();
        assert_eq!(read, CheckLogReq::failed("w"));
        assert_eq!(
            (read.check.as_deref(), read.failed, read.tail),
            (None, true, 1_000)
        );
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r#"{"workspace":"w","failed":true,"tail":1000}"#
        );
        let of_check = CheckLogReq::new("w", "unit");
        assert_eq!(
            (of_check.check.as_deref(), of_check.failed),
            (Some("unit"), false)
        );
        let neither: CheckLogReq = serde_json::from_value(json!({"workspace": "w"})).unwrap();
        assert_eq!(
            (neither.check, neither.failed),
            (None, false),
            "the operation refuses it"
        );
        assert_eq!(MAX_FAILED_LOGS, 20);
    }

    /// The failed checks' logs in one answer: the first failed check's log at the top, then
    /// `failed`, every check that did not pass, `more`, the logs after the first, and
    /// `logs_omitted`; an answer of one check's log writes none of the three.
    #[test]
    fn a_check_log_result_carries_the_failed_checks_logs() {
        let plain = CheckLogResp::new(true, "0193", "bad");
        let text = serde_json::to_string(&plain).unwrap();
        assert!(!text.contains("failed") && !text.contains("more"), "{text}");
        let mut first = plain.clone();
        first.failed = vec!["bad".to_owned(), "worse".to_owned(), "worst".to_owned()];
        first.more = vec![CheckLogResp::new(true, "0193", "worse").into()];
        first.logs_omitted = 1;
        let text = serde_json::to_string(&first).unwrap();
        assert!(
            text.ends_with(
                &[
                    r#""lines":[],"failed":["bad","worse","worst"],"more":[{"vouched":true,"#,
                    r#""run":"0193","check":"worse","ended":false,"first_line":1,"#,
                    r#""total_lines":0,"lines":[]}],"logs_omitted":1}"#,
                ]
                .concat()
            ),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<CheckLogResp>(&text).unwrap(), first);

        // One more log has one check's log's keys, required and not, and none of the three.
        let all = schema_for_all();
        let (whole, more) = (&all["CheckLogResp"], &all["CheckLogMoreOut"]);
        let mut keys: Vec<&String> = whole["properties"].as_object().unwrap().keys().collect();
        keys.retain(|key| !["failed", "more", "logs_omitted"].contains(&key.as_str()));
        let of_more: Vec<&String> = more["properties"].as_object().unwrap().keys().collect();
        assert_eq!(of_more, keys);
        assert_eq!(more["required"], whole["required"]);
        let one = serde_json::to_value(&first.more[0]).unwrap();
        assert_eq!(
            one,
            serde_json::to_value(CheckLogResp::new(true, "0193", "worse")).unwrap()
        );
    }

    /// A log's answer in the documented order: a running one without its end; an ended one with
    /// how and its outcome; a line of `other` without a time.
    #[test]
    fn a_check_log_result_says_how_it_ended() {
        let mut running = CheckLogResp::new(false, "0193", "unit");
        running.log = Some("/w/.swarmws/check-runs/0193/logs/unit.log".to_owned());
        running.first_line = 2;
        running.total_lines = 3;
        let mut line = CheckLogLineOut::new(2, CheckLogStream::Out, "a");
        line.at_ms = Some(12);
        running.lines = vec![line, CheckLogLineOut::new(3, CheckLogStream::Other, "b")];
        let text = serde_json::to_string(&running).unwrap();
        assert_eq!(
            text,
            [
                r#"{"vouched":false,"run":"0193","check":"unit","#,
                r#""log":"/w/.swarmws/check-runs/0193/logs/unit.log","ended":false,"#,
                r#""first_line":2,"total_lines":3,"lines":[{"n":2,"at_ms":12,"stream":"out","#,
                r#""text":"a"},{"n":3,"stream":"other","text":"b"}]}"#,
            ]
            .concat()
        );
        assert_eq!(
            serde_json::from_str::<CheckLogResp>(&text).unwrap(),
            running
        );
        let mut ended = CheckLogResp::new(true, "0193", "unit");
        ended.ended = true;
        ended.ended_by = Some(CheckLogEnd::End);
        ended.outcome = Some(CheckOutcome::Passed);
        ended.duration_ms = Some(5);
        let text = serde_json::to_string(&ended).unwrap();
        assert!(
            text.contains(r#""ended":true,"ended_by":"end","outcome":"passed","duration_ms":5,"#),
            "{text}"
        );
        assert_eq!(
            serde_json::to_value(CheckLogEnd::RunnerGone).unwrap(),
            json!("runner_gone")
        );
        let all = schema_for_all();
        assert_eq!(
            all["CheckLogResp"]["required"],
            json!([
                "vouched",
                "run",
                "check",
                "ended",
                "first_line",
                "total_lines",
                "lines"
            ])
        );
        assert_ignores_unknown_fields::<CheckLogLineOut>(
            "CheckLogLineOut",
            json!({"n": 1, "stream": "run", "text": "start {}"}),
        );
    }

    /// A run's request names a workspace; its stage is `before-land` and its checks every one
    /// of the stage when omitted.
    #[test]
    fn a_check_run_request_defaults_to_the_whole_gate() {
        let read: CheckRunReq = serde_json::from_value(json!({"workspace": "w"})).unwrap();
        assert_eq!(read, CheckRunReq::new("w"));
        assert_eq!((read.stage, read.checks.len()), (CheckStage::BeforeLand, 0));
        assert_eq!(
            serde_json::to_string(&read).unwrap(),
            r#"{"workspace":"w","stage":"before-land"}"#
        );
        assert_eq!(
            schema_for_all()["CheckRunReq"]["required"],
            json!(["workspace"])
        );
        assert_ignores_unknown_fields::<CheckRunReq>("CheckRunReq", json!({"workspace": "w"}));
    }

    /// A run's result in the documented order: the directory form's without workspace,
    /// changeset or tree; a passed check without tails or exit details it lacks; a failed one
    /// with its tails; a check not started with its reason; one not run without a log.
    #[test]
    fn a_check_run_result_keeps_its_order_and_omits_what_it_lacks() {
        let mut passed = CheckRunOut::new("a", CheckOutcome::Passed, "ab", 900);
        passed.duration_ms = 12;
        passed.exit_code = Some(0);
        passed.log = Some("/r/logs/a.log".to_owned());
        passed.sections = vec![CheckSectionOut::new("build", 1, 2)];
        let mut failed = CheckRunOut::new("b", CheckOutcome::Failed, "cd", 60);
        failed.signal = Some(15);
        failed.log = Some("/r/logs/b.log".to_owned());
        failed.dropped_bytes = 3;
        failed.stdout_tail = Some(String::new());
        failed.stderr_tail = Some("boom\n".to_owned());
        let mut missing = CheckRunOut::new("c", CheckOutcome::NotStarted, "ef", 1);
        missing.not_started = Some(CheckNotStarted::Program);
        missing.message = Some("cannot run \"x\"".to_owned());
        missing.log = Some("/r/logs/c.log".to_owned());
        let never = CheckRunOut::new("d", CheckOutcome::NotRun, "01", 1);
        let mut run = CheckRunResp::new(true, "0193", CheckStage::BeforeLand, ".f", "/r");
        run.version = Some(1);
        run.inherited_env = vec!["HOME".to_owned()];
        run.cancelled = true;
        run.failed = vec!["b".to_owned(), "c".to_owned(), "d".to_owned()];
        run.duration_ms = 20;
        run.checks = vec![passed, failed, missing, never];
        let text = serde_json::to_string(&run).unwrap();
        assert_eq!(
            text,
            [
                r#"{"vouched":true,"run":"0193","stage":"before-land","file":".f","version":1,"#,
                r#""dir":"/r","inherited_env":["HOME"],"inherited_all":false,"cancelled":true,"#,
                r#""failed":["b","c","d"],"duration_ms":20,"checks":["#,
                r#"{"name":"a","outcome":"passed","definition_digest":"ab","timeout_s":900,"#,
                r#""duration_ms":12,"exit_code":0,"log":"/r/logs/a.log","sections":"#,
                r#"[{"title":"build","start_ms":1,"duration_ms":2}]},"#,
                r#"{"name":"b","outcome":"failed","definition_digest":"cd","timeout_s":60,"#,
                r#""duration_ms":0,"signal":15,"log":"/r/logs/b.log","dropped_bytes":3,"#,
                r#""stdout_tail":"","stderr_tail":"boom\n"},"#,
                r#"{"name":"c","outcome":"not_started","definition_digest":"ef","timeout_s":1,"#,
                r#""duration_ms":0,"not_started":"program","message":"cannot run \"x\"","#,
                r#""log":"/r/logs/c.log"},"#,
                r#"{"name":"d","outcome":"not_run","definition_digest":"01","timeout_s":1,"#,
                r#""duration_ms":0}]}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<CheckRunResp>(&text).unwrap(), run);

        // The workspace form names the workspace, the changeset and the tree.
        run.workspace = Some("w".to_owned());
        run.changeset = Some("c1".to_owned());
        run.tree = Some("7f".to_owned());
        let text = serde_json::to_string(&run).unwrap();
        assert!(
            text.contains(r#""stage":"before-land","workspace":"w","changeset":"c1","tree":"7f","#),
            "{text}"
        );
    }

    /// A check's findings and reports in the documented order, after `dropped_bytes` and before
    /// the tails; the run's count left out after `failed`; each omitted when empty or 0.
    #[test]
    fn a_check_run_result_carries_findings_in_order() {
        let mut first = CheckFindingOut::new(CheckFindingLevel::Warning, "unused");
        first.group = Some("lint".to_owned());
        first.path = Some("src/lib.rs".to_owned());
        first.line = Some(3);
        first.end_line = Some(4);
        first.message = Some("remove it".to_owned());
        let bare = CheckFindingOut::new(CheckFindingLevel::Notice, "slow");
        let mut report = CheckReportReadOut::new(
            CheckReportFormat::Findings,
            "/r/checks/a/report.jsonl",
            CheckReportState::Read,
        );
        report.findings = Some(3);
        report.message = Some("line 2: not JSON".to_owned());
        report.invalid_lines = 1;
        let mut failed = CheckRunOut::new("a", CheckOutcome::Failed, "ab", 60);
        failed.exit_code = Some(1);
        failed.dropped_bytes = 2;
        failed.findings = vec![first, bare];
        failed.findings_total = 3;
        failed.reports = vec![report];
        failed.stderr_tail = Some(String::new());
        let mut run = CheckRunResp::new(true, "0193", CheckStage::BeforeLand, ".f", "/r");
        run.failed = vec!["a".to_owned()];
        run.findings_omitted = 1;
        run.checks = vec![failed];
        let text = serde_json::to_string(&run).unwrap();
        assert_eq!(
            text,
            [
                r#"{"vouched":true,"run":"0193","stage":"before-land","file":".f","dir":"/r","#,
                r#""inherited_env":[],"inherited_all":false,"cancelled":false,"failed":["a"],"#,
                r#""findings_omitted":1,"duration_ms":0,"checks":["#,
                r#"{"name":"a","outcome":"failed","definition_digest":"ab","timeout_s":60,"#,
                r#""duration_ms":0,"exit_code":1,"dropped_bytes":2,"findings":["#,
                r#"{"level":"warning","title":"unused","group":"lint","path":"src/lib.rs","#,
                r#""line":3,"end_line":4,"message":"remove it","report":0},"#,
                r#"{"level":"notice","title":"slow","report":0}],"findings_total":3,"#,
                r#""reports":[{"format":"findings","path":"/r/checks/a/report.jsonl","#,
                r#""state":"read","message":"line 2: not JSON","findings":3,"#,
                r#""invalid_lines":1}],"stderr_tail":""}]}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<CheckRunResp>(&text).unwrap(), run);

        // A refused report names its fault; a cut one says so.
        let mut refused = CheckReportReadOut::new(
            CheckReportFormat::Findings,
            "/r/report.jsonl",
            CheckReportState::Refused,
        );
        refused.fault = Some(CheckReportFault::NotAFile);
        refused.message = Some("a symbolic link".to_owned());
        assert_eq!(
            serde_json::to_string(&refused).unwrap(),
            r#"{"format":"findings","path":"/r/report.jsonl","state":"refused","fault":"not_a_file","message":"a symbolic link"}"#
        );
        let mut cut =
            CheckReportReadOut::new(CheckReportFormat::Findings, "/r", CheckReportState::Read);
        cut.findings = Some(0);
        cut.cut = true;
        assert!(
            serde_json::to_string(&cut)
                .unwrap()
                .ends_with(r#""findings":0,"cut":true}"#)
        );
    }

    /// What a finding and a report require, and the words of their levels, formats, states and
    /// faults.
    #[test]
    fn a_finding_s_schema_names_its_levels_and_a_report_s_its_faults() {
        let all = schema_for_all();
        assert_eq!(
            all["CheckFindingOut"]["required"],
            json!(["level", "title", "report"])
        );
        assert_eq!(
            all["CheckReportReadOut"]["required"],
            json!(["format", "path", "state"])
        );
        let words = |name: &str| -> Vec<String> {
            let schema = &all[name];
            let alternatives: Vec<&str> = (schema["oneOf"].as_array())
                .map(|alts| {
                    alts.iter()
                        .filter_map(|alt| alt["const"].as_str())
                        .collect()
                })
                .or_else(|| {
                    (schema["enum"].as_array())
                        .map(|alts| alts.iter().filter_map(|alt| alt.as_str()).collect())
                })
                .unwrap_or_default();
            alternatives.into_iter().map(str::to_owned).collect()
        };
        assert_eq!(words("CheckFindingLevel"), ["error", "warning", "notice"]);
        assert_eq!(words("CheckReportFormat"), ["findings", "junit", "sarif"]);
        assert_eq!(
            words("CheckReportState"),
            ["read", "missing", "stale", "refused"]
        );
        assert_eq!(
            words("CheckReportFault"),
            [
                "too_large",
                "not_a_file",
                "not_text",
                "syntax",
                "doctype",
                "too_deep",
                "shape",
                "io"
            ]
        );
        for level in CheckFindingLevel::ALL {
            assert_eq!(serde_json::to_value(level).unwrap(), json!(level.as_str()));
            assert_eq!(CheckFindingLevel::parse(level.as_str()), Some(level));
        }
        assert_eq!(CheckFindingLevel::parse("info"), None);
        for format in [
            CheckReportFormat::Findings,
            CheckReportFormat::Junit,
            CheckReportFormat::Sarif,
        ] {
            assert_eq!(
                serde_json::to_value(format).unwrap(),
                json!(format.as_str())
            );
        }
        assert_eq!(
            CheckReportFormat::DECLARED,
            [CheckReportFormat::Junit, CheckReportFormat::Sarif]
        );

        // A JUnit report's counts and a SARIF report's, after `cut`.
        let mut junit = CheckReportReadOut::new(
            CheckReportFormat::Junit,
            "target/junit.xml",
            CheckReportState::Read,
        );
        junit.findings = Some(2);
        junit.tests = Some(5);
        junit.failed = Some(2);
        junit.skipped = Some(1);
        assert_eq!(
            serde_json::to_string(&junit).unwrap(),
            r#"{"format":"junit","path":"target/junit.xml","state":"read","findings":2,"tests":5,"failed":2,"skipped":1}"#
        );
        let mut sarif =
            CheckReportReadOut::new(CheckReportFormat::Sarif, "a.sarif", CheckReportState::Read);
        sarif.findings = Some(1);
        sarif.results = Some(3);
        assert_eq!(
            serde_json::to_string(&sarif).unwrap(),
            r#"{"format":"sarif","path":"a.sarif","state":"read","findings":1,"results":3}"#
        );
        assert_ignores_unknown_fields::<CheckFindingOut>(
            "CheckFindingOut",
            json!({"level": "error", "title": "t", "report": 0}),
        );
        assert_ignores_unknown_fields::<CheckReportReadOut>(
            "CheckReportReadOut",
            json!({"format": "findings", "path": "/r", "state": "missing"}),
        );
    }

    /// What a run's result requires, and the outcomes' words.
    #[test]
    fn a_check_run_result_s_schema_names_its_outcomes() {
        let all = schema_for_all();
        assert_eq!(
            all["CheckRunResp"]["required"],
            json!([
                "vouched",
                "run",
                "stage",
                "file",
                "dir",
                "inherited_env",
                "inherited_all",
                "cancelled",
                "failed",
                "duration_ms",
                "checks"
            ])
        );
        assert_eq!(
            all["CheckRunOut"]["required"],
            json!([
                "name",
                "outcome",
                "definition_digest",
                "timeout_s",
                "duration_ms"
            ])
        );
        let words: Vec<&str> = (all["CheckOutcome"]["oneOf"].as_array().unwrap().iter())
            .filter_map(|alt| alt["const"].as_str())
            .collect();
        assert_eq!(
            words,
            [
                "passed",
                "failed",
                "timed_out",
                "not_started",
                "cancelled",
                "not_run",
                "skipped"
            ]
        );
        for outcome in [
            CheckOutcome::Passed,
            CheckOutcome::NotRun,
            CheckOutcome::TimedOut,
        ] {
            assert_eq!(
                serde_json::to_value(outcome).unwrap(),
                json!(outcome.as_str())
            );
        }
        assert_ignores_unknown_fields::<CheckRunOut>(
            "CheckRunOut",
            json!({"name": "a", "outcome": "passed", "definition_digest": "ab",
                   "timeout_s": 1, "duration_ms": 0}),
        );
        assert_ignores_unknown_fields::<CheckSectionOut>(
            "CheckSectionOut",
            json!({"title": "t", "start_ms": 0, "duration_ms": 0}),
        );
    }

    use super::assert_ignores_unknown_fields;

    /// The request names a revision, `main` when it names none.
    #[test]
    fn a_check_list_request_defaults_to_main() {
        let read: CheckListReq = serde_json::from_str("{}").unwrap();
        assert_eq!(read.rev, Rev::from("main"));
        assert_eq!(
            serde_json::to_string(&CheckListReq::new("release/1.0")).unwrap(),
            r#"{"rev":"release/1.0"}"#
        );
        assert_eq!(schema_for_all()["CheckListReq"].get("required"), None);
        assert_ignores_unknown_fields::<CheckListReq>("CheckListReq", json!({}));

        // A stage, when one is asked for.
        let mut staged = CheckListReq::default();
        staged.stage = Some(CheckStage::AfterLand);
        assert_eq!(
            serde_json::to_string(&staged).unwrap(),
            r#"{"rev":"main","stage":"after-land"}"#
        );
    }

    /// A lint request names a revision, `main` by default; an answer with no fault is an empty
    /// list; one with faults lists each with its check, kind, key and value, and its line when the
    /// check has one, and counts the faults it did not return.
    #[test]
    fn a_check_lint_answer_omits_what_it_lacks() {
        let read: CheckLintReq = serde_json::from_str("{}").unwrap();
        assert_eq!(read, CheckLintReq::default());
        assert_eq!(read.rev, Rev::from("main"));
        assert_eq!(
            serde_json::to_string(&CheckLintReq::new("release/1.0")).unwrap(),
            r#"{"rev":"release/1.0"}"#
        );
        assert_eq!(schema_for_all()["CheckLintReq"].get("required"), None);
        assert_ignores_unknown_fields::<CheckLintReq>("CheckLintReq", json!({}));

        let clean = CheckLintResp::new(true, 3);
        assert_eq!(
            serde_json::to_string(&clean).unwrap(),
            r#"{"vouched":true,"checks":3,"faults":[]}"#
        );
        let mut resp = CheckLintResp::new(false, 4);
        resp.tree = Some("ab".to_owned());
        resp.file = Some(".swarmops/checks.toml".to_owned());
        resp.version = Some(1);
        let mut docs = CheckLintFaultOut::new(
            "docs",
            CheckLintKind::NeedUndefined,
            "check.docs.needs",
            "biuld",
        );
        docs.line = Some(7);
        let default = CheckLintFaultOut::new(
            "default",
            CheckLintKind::DirMissing,
            "check.default.dir",
            "x",
        );
        resp.faults = vec![docs, default];
        resp.faults_omitted = 2;
        let text = serde_json::to_string(&resp).unwrap();
        assert_eq!(
            text,
            [
                r#"{"vouched":false,"tree":"ab","file":".swarmops/checks.toml","version":1,"#,
                r#""checks":4,"faults":[{"check":"docs","kind":"need_undefined","#,
                r#""key":"check.docs.needs","value":"biuld","line":7},"#,
                r#"{"check":"default","kind":"dir_missing","key":"check.default.dir","#,
                r#""value":"x"}],"faults_omitted":2}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<CheckLintResp>(&text).unwrap(), resp);

        // The four kinds, as words, in the order a check's faults are listed.
        let kinds = [
            (CheckLintKind::NeedUndefined, "need_undefined"),
            (CheckLintKind::NeedOffStage, "need_off_stage"),
            (CheckLintKind::InputMatchesNothing, "input_matches_nothing"),
            (CheckLintKind::DirMissing, "dir_missing"),
        ];
        for (kind, word) in kinds {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(word));
        }
        assert!(kinds.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let all = schema_for_all();
        assert_eq!(
            all["CheckLintResp"]["required"],
            json!(["vouched", "checks", "faults"])
        );
        assert_eq!(
            all["CheckLintFaultOut"]["required"],
            json!(["check", "kind", "key", "value"])
        );
    }

    /// The six stages, written as the check file writes them, in their own order; `before-land`
    /// the default; a name outside them refused.
    #[test]
    fn the_stages_are_six_words_in_their_order() {
        let names: Vec<&str> = CheckStage::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            names,
            [
                "before-land",
                "after-land",
                "scheduled",
                "release",
                "manual",
                "deploy"
            ]
        );
        for stage in CheckStage::ALL {
            let text = serde_json::to_string(&stage).unwrap();
            assert_eq!(text, format!("\"{stage}\""));
            assert_eq!(serde_json::from_str::<CheckStage>(&text).unwrap(), stage);
            assert_eq!(CheckStage::parse(stage.as_str()), Some(stage));
        }
        let mut sorted = CheckStage::ALL;
        sorted.sort();
        assert_eq!(sorted, CheckStage::ALL, "Ord is the stages' own order");
        assert_eq!(CheckStage::default(), CheckStage::BeforeLand);
        assert_eq!(CheckStage::parse("nightly"), None);
        assert!(serde_json::from_str::<CheckStage>(r#""nightly""#).is_err());
        let all = schema_for_all();
        let alts = all["CheckStage"]["oneOf"].as_array().unwrap();
        let one_of: Vec<&str> = alts
            .iter()
            .filter_map(|alt| alt["const"].as_str())
            .collect();
        assert_eq!(one_of, names);
    }

    /// A directory's answer holds `vouched` and its checks, in the documented order; the store's
    /// also names the tree, the file and its version; a check read from workspaces.json has no
    /// line.
    #[test]
    fn a_check_list_result_omits_what_it_lacks() {
        let mut check = CheckOut::new("default", vec!["make".to_owned()], ".", 900, "ab");
        assert_eq!(
            serde_json::to_string(&CheckListResp::new(true, vec![check.clone()])).unwrap(),
            [
                r#"{"vouched":true,"checks":[{"name":"default","argv":["make"],"dir":".","#,
                r#""timeout_s":900,"definition_digest":"ab","stages":["before-land"]}]}"#,
            ]
            .concat()
        );
        check.line = Some(4);
        check.stages = vec![CheckStage::BeforeLand, CheckStage::Manual];
        check.reports = vec![
            CheckReportOut::new(CheckReportFormat::Junit, "out/junit.xml"),
            CheckReportOut::new(CheckReportFormat::Sarif, "out/a.sarif"),
        ];
        let mut stored = CheckListResp::new(false, vec![check]);
        stored.tree = Some("7f".to_owned());
        stored.file = Some(".swarmops/checks.toml".to_owned());
        stored.version = Some(1);
        stored.stage = Some(CheckStage::Manual);
        let text = serde_json::to_string(&stored).unwrap();
        assert_eq!(
            text,
            [
                r#"{"vouched":false,"tree":"7f","file":".swarmops/checks.toml","version":1,"#,
                r#""stage":"manual","checks":[{"name":"default","argv":["make"],"dir":".","#,
                r#""timeout_s":900,"definition_digest":"ab","stages":["before-land","manual"],"#,
                r#""reports":[{"format":"junit","path":"out/junit.xml"},"#,
                r#"{"format":"sarif","path":"out/a.sarif"}],"line":4}]}"#,
            ]
            .concat()
        );
        assert_eq!(
            serde_json::from_str::<CheckListResp>(&text).unwrap(),
            stored
        );

        let all = schema_for_all();
        assert_eq!(
            all["CheckListResp"]["required"],
            json!(["vouched", "checks"])
        );
        assert_eq!(
            all["CheckOut"]["required"],
            json!(["name", "argv", "dir", "timeout_s", "definition_digest"])
        );
        assert_ignores_unknown_fields::<CheckListResp>(
            "CheckListResp",
            json!({"vouched": true, "checks": []}),
        );
        assert_ignores_unknown_fields::<CheckOut>(
            "CheckOut",
            json!({"name": "a", "argv": ["a"], "dir": ".", "timeout_s": 1,
                   "definition_digest": "ab"}),
        );
        assert_eq!(all["CheckReportOut"]["required"], json!(["format", "path"]));
        assert_ignores_unknown_fields::<CheckReportOut>(
            "CheckReportOut",
            json!({"format": "junit", "path": "a.xml"}),
        );

        // An answer of a build before stages reads as before-land.
        let older: CheckOut = serde_json::from_value(json!({"name": "a", "argv": ["a"],
            "dir": ".", "timeout_s": 1, "definition_digest": "ab"}))
        .unwrap();
        assert_eq!(older.stages, [CheckStage::BeforeLand]);
        assert_eq!(older.reports, []);
    }

    /// A check's group (M31-8): listed after `always` and before the line, `{name, scope,
    /// wait_s}`; a check without one lists no key, and one as an older build wrote reads with
    /// none. A run's check and a run line carry `group` and `group_wait_ms` after the wait
    /// they belong to, each omitted without a group; the reason `group` is a word of its own.
    #[test]
    fn a_group_is_listed_and_its_run_says_so() {
        let mut check = CheckOut::new("bench", vec!["just".to_owned()], ".", 900, "ab");
        check.always = true;
        check.group = Some(CheckGroupOut::new("heavy", CheckGroupScope::Host, 3600));
        check.line = Some(4);
        let text = serde_json::to_string(&check).unwrap();
        assert_eq!(
            text,
            [
                r#"{"name":"bench","argv":["just"],"dir":".","timeout_s":900,"#,
                r#""definition_digest":"ab","stages":["before-land"],"always":true,"#,
                r#""group":{"name":"heavy","scope":"host","wait_s":3600},"line":4}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<CheckOut>(&text).unwrap(), check);
        let older: CheckOut = serde_json::from_str(&text.replace(
            r#""group":{"name":"heavy","scope":"host","wait_s":3600},"#,
            "",
        ))
        .unwrap();
        assert_eq!(older.group, None);

        let all = schema_for_all();
        assert_eq!(
            all["CheckGroupOut"]["required"],
            json!(["name", "scope", "wait_s"])
        );
        assert_ignores_unknown_fields::<CheckGroupOut>(
            "CheckGroupOut",
            json!({"name": "heavy", "scope": "host", "wait_s": 1}),
        );
        let words: Vec<&str> = (all["CheckGroupScope"]["oneOf"].as_array().unwrap().iter())
            .map(|v| v["const"].as_str().unwrap())
            .collect();
        assert_eq!(words, ["host"]);
        assert_eq!(CheckGroupScope::Host.as_str(), "host");

        // A check that waited for its group: the keys follow `need` in its result.
        let mut out = CheckRunOut::new("bench", CheckOutcome::NotStarted, "ab", 900);
        out.not_started = Some(CheckNotStarted::Group);
        out.message = Some("the group heavy stayed held for 3600 s".to_owned());
        out.group = Some("heavy".to_owned());
        out.group_wait_ms = Some(3_600_000);
        assert_eq!(
            serde_json::to_string(&out).unwrap(),
            [
                r#"{"name":"bench","outcome":"not_started","definition_digest":"ab","#,
                r#""timeout_s":900,"duration_ms":0,"not_started":"group","message":"#,
                r#""the group heavy stayed held for 3600 s","group":"heavy","#,
                r#""group_wait_ms":3600000}"#,
            ]
            .concat()
        );

        // Its run line, after `wait_ms`.
        let mut line = CheckRunLine::new(
            7,
            "r",
            "bench",
            CheckStage::BeforeLand,
            CheckOutcome::Passed,
        );
        line.wait_ms = 250;
        line.group = Some("heavy".to_owned());
        line.group_wait_ms = Some(250);
        let text = serde_json::to_string(&line).unwrap();
        assert!(
            text.contains(r#""wait_ms":250,"group":"heavy","group_wait_ms":250,"duration_ms""#),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<CheckRunLine>(&text).unwrap(), line);
    }

    /// A check as 0.13.0 wrote it, before `inputs`, reads with no input and is written back
    /// byte for byte; one that declares inputs lists them after its reports and reads back.
    #[test]
    fn a_check_out_of_0_13_reads_and_writes_unchanged() {
        let written = [
            r#"{"name":"unit","argv":["cargo","test"],"dir":"crates/app","timeout_s":600,"#,
            r#""definition_digest":"ab","stages":["before-land","manual"],"#,
            r#""reports":[{"format":"junit","path":"out/junit.xml"}],"line":4}"#,
        ]
        .concat();
        let mut check: CheckOut = serde_json::from_str(&written).unwrap();
        assert_eq!(check.inputs, Vec::<String>::new());
        assert_eq!(serde_json::to_string(&check).unwrap(), written);

        check.inputs = vec!["README.md".to_owned(), "docs/**".to_owned()];
        let text = serde_json::to_string(&check).unwrap();
        assert_eq!(
            text,
            written.replace(
                r#","line":4}"#,
                r#","inputs":["README.md","docs/**"],"line":4}"#
            )
        );
        assert_eq!(serde_json::from_str::<CheckOut>(&text).unwrap(), check);

        // The key is optional in the schema, an array of strings.
        let all = schema_for_all();
        assert_eq!(
            all["CheckOut"]["required"],
            json!(["name", "argv", "dir", "timeout_s", "definition_digest"])
        );
        let inputs = &all["CheckOut"]["properties"]["inputs"];
        assert_eq!(
            (&inputs["type"], &inputs["items"]["type"]),
            (&json!("array"), &json!("string"))
        );
    }

    /// A check of 0.13.0 reads with no need and not `always`, and is written back byte for byte;
    /// one that declares them lists `needs` and `always` after its inputs, and reads back.
    #[test]
    fn a_check_out_with_needs_lists_them_after_its_inputs() {
        let written = [
            r#"{"name":"unit","argv":["cargo","test"],"dir":".","timeout_s":600,"#,
            r#""definition_digest":"ab","stages":["before-land"],"inputs":["src/**"],"line":4}"#,
        ]
        .concat();
        let mut check: CheckOut = serde_json::from_str(&written).unwrap();
        assert_eq!((check.needs.is_empty(), check.always), (true, false));
        assert_eq!(serde_json::to_string(&check).unwrap(), written);

        check.needs = vec!["build".to_owned(), "lint".to_owned()];
        check.always = true;
        let text = serde_json::to_string(&check).unwrap();
        assert_eq!(
            text,
            written.replace(
                r#","line":4}"#,
                r#","needs":["build","lint"],"always":true,"line":4}"#
            )
        );
        assert_eq!(serde_json::from_str::<CheckOut>(&text).unwrap(), check);

        // Both keys are optional in the schema.
        let all = schema_for_all();
        let properties = &all["CheckOut"]["properties"];
        assert_eq!(properties["needs"]["items"]["type"], json!("string"));
        assert_eq!(properties["always"]["type"], json!("boolean"));
        assert!(
            !all["CheckOut"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|key| key == "needs" || key == "always")
        );
    }

    /// A check skipped for a need names it, has no log, and reads back; the outcome is the word
    /// `skipped`.
    #[test]
    fn a_skipped_check_names_the_need_that_did_not_pass() {
        let mut skipped = CheckRunOut::new("b", CheckOutcome::Skipped, "cd", 60);
        skipped.need = Some("a".to_owned());
        let text = serde_json::to_string(&skipped).unwrap();
        assert_eq!(
            text,
            [
                r#"{"name":"b","outcome":"skipped","definition_digest":"cd","timeout_s":60,"#,
                r#""duration_ms":0,"need":"a"}"#,
            ]
            .concat()
        );
        assert_eq!(serde_json::from_str::<CheckRunOut>(&text).unwrap(), skipped);
        assert_eq!(CheckOutcome::Skipped.as_str(), "skipped");
        let outcomes = &schema_for_all()["CheckOutcome"];
        assert!(outcomes.to_string().contains("\"skipped\""), "{outcomes}");
    }
}
