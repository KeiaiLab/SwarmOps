//! `check record` (M32-2): a check's result on a tree, written as one Check record under the
//! check key the store computes for that check of the tree's check file.
//!
//! ```text
//!   rev | tree ─▶ the tree's check file ─▶ the check ─▶ its key (needs first)
//!            ─▶ summary, stage, completed_at, report: the caller's grammar
//!            ─▶ expect_key ─▶ FORMAT 3 ─▶ report blob, then lock ─ one frame (Repo::check_record)
//! ```
//!
//! Everything is read and checked before the writer lock: the key, the report's shape and its
//! bytes. Under the lock the store only looks for the same record and writes one frame. Nothing
//! here runs a check.

use swarmops_api::{
    CheckRecordReq, CheckRecordResp, CheckRecordState, CheckReportBlob, EntryKindOut, ErrorCode,
    Identity, OpError, ResolveRevReq, ShowReq, StoreOps,
};
use swarmops_core::{EntryTarget, LeafKind, ObjectId, TreeId};
use swarmops_repo::RepoRead;
use swarmops_repo::check::{CheckRecord, CheckState, DEFAULT_STAGE, RecordRequest};
use swarmops_store::FsObjectStore;

use super::inputs::{Entry, Tree};
use super::key::{keys_in, keys_of};
use super::{
    Check, MAX_CHECK_REPORT_BLOB_BYTES, MAX_CHECK_SUMMARY_BYTES, MAX_RECORD_FINDINGS, Refusal,
    Sources, TreeFiles, read_from,
};
use crate::LocalOps;
use crate::error;
use crate::local::{Recording, Resolved, now_secs};
use crate::serve::access::Access;

/// The longest stage a record names, in bytes: the record's `str(32)`.
const MAX_STAGE_BYTES: usize = 32;

/// The report version this build writes and reads.
const REPORT_VERSION: u32 = 1;

/// `check_record` as `who`, at the clock's time ([`now_secs`]).
pub(crate) fn record(
    ops: &Recording<'_>,
    who: &Identity,
    req: CheckRecordReq,
) -> Result<CheckRecordResp, OpError> {
    record_in(ops, who, req, now_secs())
}

/// `check_record` as `who`, at `now` (Unix seconds), on `ops`: the time a test gives.
pub fn record_at(
    ops: &LocalOps,
    who: &Identity,
    req: CheckRecordReq,
    now: i64,
) -> Result<CheckRecordResp, OpError> {
    let resolved = Resolved::default();
    record_in(&ops.recording(&resolved), who, req, now)
}

/// `check_record` as `who`, at `now`. The refusals, in order: no access file (`E_AUTH`
/// `no_access_file`), no grant that names `who` (`E_AUTH` `unknown_identity`), none that gives
/// `who` this check name (`E_POLICY_DENIED` `not_granted`); no check of that name in the
/// tree's file (`E_INVALID_ARG` `no_such_check`); a need no key can be made of
/// (`E_CHECK_FILE`); the summary, stage and completion time (`E_INVALID_ARG` `summary`,
/// `stage`, `completed_at`); the report (`report`); another key than the one expected
/// (`key_mismatch`, `details.key` the store's); a store below FORMAT 3 (`E_FORMAT_REQUIRED`).
fn record_in(
    ops: &Recording<'_>,
    who: &Identity,
    req: CheckRecordReq,
    now: i64,
) -> Result<CheckRecordResp, OpError> {
    // 0. Who may record: the access file as it is now, before the tree is read or anything is
    // written. No file grants nothing; a caller no grant covers for this name is refused whether
    // or not the store has such a check.
    let access = Access::load(ops.ops)?;
    access.check_record(who, &req.check)?;
    let counted = access.grants_check(who.agent(), &req.check);

    // 1. The tree, its check file, the check and its key: needs first, before the lock.
    let (root, check, key) = keyed(ops, &req)?;

    // 2. The caller's grammar.
    check_summary(&req.summary)?;
    let stage = req
        .stage
        .clone()
        .unwrap_or_else(|| DEFAULT_STAGE.to_owned());
    check_stage(&check, &stage)?;
    if req.completed_at < 0 || req.completed_at > now {
        return Err(invalid(
            "completed_at",
            format!(
                "completed_at {} is not between 0 and the record's time, {now}",
                req.completed_at
            ),
        ));
    }
    let report = req.report.as_ref().map(encode_report).transpose()?;

    // 3. The key the caller expects.
    if let Some(expected) = &req.expect_key
        && expected.to_ascii_lowercase() != hex(&key)
    {
        let mut err = invalid(
            "key_mismatch",
            format!(
                "the store's key of check {:?} is {}, not {expected:?}",
                check.name,
                hex(&key)
            ),
        );
        err.details.insert("key".to_owned(), hex(&key).into());
        return Err(err);
    }

    // 4. A FORMAT 3 store; then the record, its report durable before its frame.
    let repo = &ops.ops.repo;
    repo.require_check().map_err(error::op)?;
    let definition = ObjectId::from_hex(&check.definition_digest())
        .map_err(|e| error::error(ErrorCode::Internal, format!("a definition digest: {e}")))?;
    let mut write = RecordRequest::new(
        root,
        key,
        state_of(req.state)?,
        &check.name,
        who.agent(),
        now,
    );
    write.stage = stage;
    write.definition = Some(definition.0);
    write.report = report;
    write.completed_at = req.completed_at;
    write.summary = req.summary;
    let recorded = repo.check_record(&write).map_err(error::op)?;
    let mut resp = answer(&recorded.record, recorded.replayed)?;
    resp.counted = counted;
    Ok(resp)
}

/// The answer of `record`, `replayed` or new.
fn answer(record: &CheckRecord, replayed: bool) -> Result<CheckRecordResp, OpError> {
    let mut resp = CheckRecordResp::new(
        hex(&record.record),
        record.tree.to_string(),
        record.name.as_str(),
        hex(&record.key),
        state_out(record.state)?,
        record.stage.as_str(),
    );
    resp.replayed = replayed;
    Ok(resp)
}

/// The tree `req` names, the check of its file it names, and that check's key.
fn keyed(ops: &Recording<'_>, req: &CheckRecordReq) -> Result<(TreeId, Check, [u8; 32]), OpError> {
    let store: &dyn StoreOps = ops;
    let name = req.check.as_str();
    match (&req.rev, &req.tree) {
        // 1. A revision: the changeset, once, its root tree and its files.
        (Some(rev), None) => {
            let id = store.resolve_rev(ResolveRevReq::new(rev.clone()))?.id;
            let mut show = ShowReq::new(id.as_str());
            show.max_changes = 1;
            let root = tree_id(&store.show(show)?.root)?;
            let (_, _, checks) = read_from(&Sources::at(store, &id))?;
            let keys = keys_of(store, id.as_str(), &checks, &[name])?;
            pick(root, checks, &keys, name)
        }

        // 2. A tree: its files read from the store by the tree's id.
        (None, Some(tree)) => {
            let root = tree_id(tree).map_err(|_| {
                invalid(
                    "tree",
                    format!("tree {tree:?} is not a full id of 64 hex digits"),
                )
            })?;
            let read = ops.ops.repo.snapshot().map_err(error::op)?;
            read.tree(root).map_err(error::op)?;
            let files = RepoTree { read: &read, root };
            let (_, _, checks) = read_from(&Sources::tree(&files))?;
            let keys = keys_in(&files, root.0.0, &checks, &[name])?;
            pick(root, checks, &keys, name)
        }
        _ => Err(invalid(
            "target",
            "give the revision or the tree the result is about, one of them".to_owned(),
        )),
    }
}

/// The check `name` of `checks` and its key in `keys`, with `root`.
fn pick(
    root: TreeId,
    checks: Vec<Check>,
    keys: &std::collections::BTreeMap<String, super::key::Keyed>,
    name: &str,
) -> Result<(TreeId, Check, [u8; 32]), OpError> {
    let key = keys.get(name).map(|keyed| keyed.key);
    let check = checks.into_iter().find(|check| check.name == name);
    match (check, key) {
        (Some(check), Some(key)) => Ok((root, check, key)),
        _ => Err(super::key::no_such_check(name)),
    }
}

/// `E_INVALID_ARG`, `summary`: not 1 to 255 bytes on one line without control characters.
fn check_summary(summary: &str) -> Result<(), OpError> {
    let fits = (1..=MAX_CHECK_SUMMARY_BYTES).contains(&summary.len());
    if fits && !summary.chars().any(char::is_control) {
        return Ok(());
    }
    Err(invalid(
        "summary",
        format!(
            "a summary of {} bytes: 1 to {MAX_CHECK_SUMMARY_BYTES} bytes on one line, with no \
             control character",
            summary.len()
        ),
    ))
}

/// `E_INVALID_ARG`, `stage`: not a stage name (`[a-z][a-z0-9-]*`, at most 32 bytes), or not one
/// of `check`'s stages.
fn check_stage(check: &Check, stage: &str) -> Result<(), OpError> {
    let mut chars = stage.chars();
    let named = stage.len() <= MAX_STAGE_BYTES
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if named && check.stages.iter().any(|of| of.as_str() == stage) {
        return Ok(());
    }
    let stages: Vec<&str> = check.stages.iter().map(|stage| stage.as_str()).collect();
    let mut err = invalid(
        "stage",
        format!(
            "stage {stage:?} is not one of check {:?}'s stages: {}",
            check.name,
            stages.join(", ")
        ),
    );
    err.details.insert("stage".to_owned(), stage.into());
    Err(err)
}

/// The report file's `bytes`, read as a version 1 report: at most 1 MiB, measured first, then
/// JSON with no field the version does not know, then [`encode_report`]'s rules.
/// `E_INVALID_ARG`, `report`, otherwise.
pub fn parse_report(bytes: &[u8]) -> Result<CheckReportBlob, OpError> {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if len > MAX_CHECK_REPORT_BLOB_BYTES {
        return Err(invalid(
            "report",
            format!("a report of {len} bytes: at most {MAX_CHECK_REPORT_BLOB_BYTES}"),
        ));
    }
    let read =
        |e: serde_json::Error| invalid("report", error::one_line(format!("the report: {e}")));
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(read)?;
    unknown_fields(&value)?;
    let report: CheckReportBlob = serde_json::from_value(value).map_err(read)?;
    encode_report(&report)?;
    Ok(report)
}

/// The fields a version 1 report, its counts and its findings know.
const REPORT_FIELDS: [&str; 7] = [
    "version",
    "findings",
    "findings_total",
    "counts",
    "log_digest",
    "duration_ms",
    "started_at",
];
const COUNT_FIELDS: [&str; 3] = ["error", "warning", "note"];
const FINDING_FIELDS: [&str; 8] = [
    "level", "title", "group", "path", "line", "end_line", "message", "report",
];

/// `E_INVALID_ARG`, `report`: a field of the report, its counts or a finding that version 1
/// does not know. The wire types ignore such fields, as every request does; a report file is
/// refused for one, so that a later version's report is never stored as version 1.
fn unknown_fields(value: &serde_json::Value) -> Result<(), OpError> {
    let check = |value: &serde_json::Value, known: &[&str], what: &str| {
        let Some(fields) = value.as_object() else {
            return Ok(());
        };
        match fields.keys().find(|key| !known.contains(&key.as_str())) {
            Some(key) => Err(invalid(
                "report",
                format!("the report's {what} holds {key:?}, a field version 1 does not know"),
            )),
            None => Ok(()),
        }
    };
    check(value, &REPORT_FIELDS, "top level")?;
    if let Some(counts) = value.get("counts") {
        check(counts, &COUNT_FIELDS, "counts")?;
    }
    if let Some(findings) = value.get("findings").and_then(|f| f.as_array()) {
        for finding in findings {
            check(finding, &FINDING_FIELDS, "finding")?;
        }
    }
    Ok(())
}

/// `report`'s bytes, as its blob holds them: version 1, at most 1,000 findings, a log digest of
/// 64 lowercase hex digits if any, at most 1 MiB encoded. `E_INVALID_ARG`, `report`, otherwise.
pub fn encode_report(report: &CheckReportBlob) -> Result<Vec<u8>, OpError> {
    if report.version != REPORT_VERSION {
        return Err(invalid(
            "report",
            format!(
                "a report of version {}: this build reads {REPORT_VERSION}",
                report.version
            ),
        ));
    }
    if report.findings.len() > MAX_RECORD_FINDINGS {
        return Err(invalid(
            "report",
            format!(
                "a report listing {} findings: at most {MAX_RECORD_FINDINGS}",
                report.findings.len()
            ),
        ));
    }
    if let Some(digest) = &report.log_digest
        && !(digest.len() == 64
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    {
        return Err(invalid(
            "report",
            "a report's log_digest is 64 lowercase hex digits".to_owned(),
        ));
    }
    let bytes = serde_json::to_vec(report)
        .map_err(|e| error::error(ErrorCode::Internal, format!("encoding a report: {e}")))?;
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if len > MAX_CHECK_REPORT_BLOB_BYTES {
        return Err(invalid(
            "report",
            format!("a report of {len} bytes encoded: at most {MAX_CHECK_REPORT_BLOB_BYTES}"),
        ));
    }
    Ok(bytes)
}

/// `E_INVALID_ARG` with `details.reason` `reason`.
pub(super) fn invalid(reason: &str, message: String) -> OpError {
    error::error(ErrorCode::InvalidArg, error::one_line(message))
        .with_details(error::details([("reason", reason.into())]))
}

/// The tree id `hex` names: 64 hex digits.
pub(super) fn tree_id(hex: &str) -> Result<TreeId, OpError> {
    let id = ObjectId::from_hex(hex)
        .map_err(|e| error::error(ErrorCode::Internal, format!("the tree id {hex:?}: {e}")))?;
    Ok(TreeId::new(id))
}

/// `bytes` in lowercase hex.
pub(super) fn hex(bytes: &[u8; 32]) -> String {
    ObjectId::new(*bytes).to_string()
}

/// The store's state of the wire's. Every state is named; both enums are `non_exhaustive`, so
/// the last arm is the one a state this build does not know falls into: refused, never taken
/// for `error`.
fn state_of(state: CheckRecordState) -> Result<CheckState, OpError> {
    Ok(match state {
        CheckRecordState::Pending => CheckState::Pending,
        CheckRecordState::Passed => CheckState::Passed,
        CheckRecordState::Failed => CheckState::Failed,
        CheckRecordState::TimedOut => CheckState::TimedOut,
        CheckRecordState::Cancelled => CheckState::Cancelled,
        CheckRecordState::Error => CheckState::Error,
        CheckRecordState::Neutral => CheckState::Neutral,
        other => {
            return Err(invalid(
                "state",
                format!("the state {other:?} is not known"),
            ));
        }
    })
}

/// The wire's state of the store's, as [`state_of`] names every state.
pub(super) fn state_out(state: CheckState) -> Result<CheckRecordState, OpError> {
    Ok(match state {
        CheckState::Pending => CheckRecordState::Pending,
        CheckState::Passed => CheckRecordState::Passed,
        CheckState::Failed => CheckRecordState::Failed,
        CheckState::TimedOut => CheckRecordState::TimedOut,
        CheckState::Cancelled => CheckRecordState::Cancelled,
        CheckState::Error => CheckRecordState::Error,
        CheckState::Neutral => CheckRecordState::Neutral,
        other => {
            return Err(error::error(
                ErrorCode::Internal,
                format!("the stored state {other:?} has no wire name"),
            ));
        }
    })
}

/// A tree of the store, read by its id in one snapshot: its directories for the keys' inputs,
/// its files for the check file.
pub(super) struct RepoTree<'r> {
    /// The snapshot.
    pub(super) read: &'r RepoRead<'r, FsObjectStore>,
    /// The tree's root.
    pub(super) root: TreeId,
}

impl RepoTree<'_> {
    /// What `path` holds: a leaf, a directory, or nothing (also below a file).
    fn at(&self, path: &str) -> Result<Option<EntryTarget>, OpError> {
        let mut target = EntryTarget::Dir(self.root);
        for part in path.split('/') {
            let EntryTarget::Dir(dir) = target else {
                return Ok(None);
            };
            let tree = self.read.tree(dir).map_err(error::op)?;
            let Some(entry) = tree.entries().iter().find(|entry| entry.name == part) else {
                return Ok(None);
            };
            target = entry.target;
        }
        Ok(Some(target))
    }
}

impl Tree for RepoTree<'_> {
    fn list(&self, dir: Option<&str>) -> Result<Vec<Entry>, OpError> {
        let id = match dir {
            None => self.root,
            Some(dir) => match self.at(dir)? {
                Some(EntryTarget::Dir(id)) => id,
                _ => return Ok(Vec::new()),
            },
        };
        let tree = self.read.tree(id).map_err(error::op)?;
        let entries = tree.entries().iter().map(|entry| {
            let kind = match entry.target {
                EntryTarget::Dir(_) => EntryKindOut::Dir,
                EntryTarget::Leaf(LeafKind::Exec, _) => EntryKindOut::Exec,
                EntryTarget::Leaf(LeafKind::Symlink, _) => EntryKindOut::Symlink,
                _ => EntryKindOut::File,
            };
            let path = match dir {
                Some(dir) => format!("{dir}/{}", entry.name),
                None => entry.name.clone(),
            };
            let mut out = Entry::new(path, kind);
            out.id = Some(entry.target.id().to_string());
            out
        });
        Ok(entries.collect())
    }
}

impl TreeFiles for RepoTree<'_> {
    fn file(&self, path: &'static str, limit: u64) -> Result<Option<Vec<u8>>, OpError> {
        match self.at(path)? {
            None => Ok(None),
            Some(EntryTarget::Leaf(LeafKind::File | LeafKind::Exec, blob)) => {
                let size = self.read.blob_len(blob).map_err(error::op)?;
                if size > limit {
                    return Err(Refusal::too_large(path, size, limit).into_error(false));
                }
                self.read.blob(blob).map(Some).map_err(error::op)
            }
            Some(_) => Err(Refusal::not_a_file(path).into_error(false)),
        }
    }

    fn linked(&self, path: &'static str) -> Result<bool, OpError> {
        Ok(matches!(
            self.at(path)?,
            Some(EntryTarget::Leaf(LeafKind::Symlink, _))
        ))
    }
}
