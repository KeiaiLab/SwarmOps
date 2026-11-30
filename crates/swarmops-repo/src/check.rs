//! Check records (M7-C1, M32-2): a check's result on a tree is one Check fact (kind 6), its
//! state the fact's type, about the tree (`subject`) under the check key (`other`).
//!
//! ```text
//!   record ──▶ report blob, durable (before the lock, W9)
//!          ──▶ lock ─ facts_by_other(key): the same record? ─ yes ─▶ answered, replayed
//!                                                            └ no ──▶ one frame, one Check
//!   read   ◀── facts_by_subject(tree) | facts_by_other(key), Check facts, in journal order
//! ```
//!
//! A record's id is [`check_record_id`] of its fact. "Latest" is journal order (the fact runs,
//! the rows past them, the frames past the checkpoint), never a record's time. Nothing here
//! runs a check: the writer lock is held for the replay read and the one frame alone.

use swarmops_core::{BlobId, Hashed, ObjectId, ObjectKind, TreeId};
use swarmops_store::{
    CommitInfo, Expect, Fact, FactKind, ObjectStore, StoreError, StoreFormat, check_record_id,
};

use crate::error::RepoError;
use crate::oplog::OpId;
use crate::read::RepoRead;
use crate::repo::{Repo, post_commit_warning};

/// The feature a Check fact needs (the FORMAT 3 design §2.6).
pub const FEATURE: &str = "check";

/// The longest check name a record holds, in bytes: the body's `str(128)`.
pub const MAX_NAME_BYTES: usize = 128;

/// The longest stage a record holds, in bytes: the body's `str(32)`.
pub const MAX_STAGE_BYTES: usize = 32;

/// The longest origin a record holds, in bytes: the body's `str(16)`.
pub const MAX_ORIGIN_BYTES: usize = 16;

/// The longest summary a record holds, in bytes: the body's `str(255)`.
pub const MAX_SUMMARY_BYTES: usize = 255;

/// The stage a record names when its caller names none.
pub const DEFAULT_STAGE: &str = "before-land";

/// The origin of a record this build writes from a local store.
pub const LOCAL_ORIGIN: &str = "local";

/// A record's state: the Check fact's type, frozen with the kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CheckState {
    /// 0: not final.
    Pending,
    /// 1: the only pass.
    Passed,
    /// 2: the check failed.
    Failed,
    /// 3: the check ran out of time.
    TimedOut,
    /// 4: the check was cancelled.
    Cancelled,
    /// 5: the infrastructure failed, not the check (a check not started among them).
    Error,
    /// 6: final, neither pass nor fail.
    Neutral,
}

impl CheckState {
    /// Every state, by code.
    pub const ALL: [CheckState; 7] = [
        Self::Pending,
        Self::Passed,
        Self::Failed,
        Self::TimedOut,
        Self::Cancelled,
        Self::Error,
        Self::Neutral,
    ];

    /// Its code: the Check fact's type.
    pub fn code(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::Passed => 1,
            Self::Failed => 2,
            Self::TimedOut => 3,
            Self::Cancelled => 4,
            Self::Error => 5,
            Self::Neutral => 6,
        }
    }

    /// The state of code `code`; `None` for a code no state has.
    pub fn from_code(code: u8) -> Option<CheckState> {
        Self::ALL.into_iter().find(|state| state.code() == code)
    }

    /// Its word, as answers and the CLI spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Error => "error",
            Self::Neutral => "neutral",
        }
    }

    /// Whether it is a final result: every state but `pending`.
    pub fn is_final(self) -> bool {
        self != Self::Pending
    }
}

/// Where a record was made, as its `origin` word reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CheckOrigin {
    /// `local`: recorded on a local store.
    Local,
    /// `serve`: recorded through a server.
    Serve,
    /// `forge`: recorded from a forge.
    Forge,
    /// Any other word, a later build's: read, never refused.
    Unknown,
}

impl CheckOrigin {
    /// The origin `word` names; [`CheckOrigin::Unknown`] for a word this build does not know.
    pub fn of(word: &str) -> CheckOrigin {
        match word {
            "local" => Self::Local,
            "serve" => Self::Serve,
            "forge" => Self::Forge,
            _ => Self::Unknown,
        }
    }
}

/// One Check fact, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRecord {
    /// Its record id: [`check_record_id`] of its fact.
    pub record: [u8; 32],
    /// The tree it is about (the fact's subject).
    pub tree: TreeId,
    /// The check key (the fact's other).
    pub key: [u8; 32],
    /// Its state (the fact's type).
    pub state: CheckState,
    /// When it was recorded, in Unix seconds (the fact's `ts`).
    pub ts: i64,
    /// Who recorded it.
    pub actor: String,
    /// The check's name.
    pub name: String,
    /// The stage it was recorded for.
    pub stage: String,
    /// Where it was recorded: its word, as written ([`CheckRecord::origin`] reads it).
    pub origin: String,
    /// The check's definition digest; `None` for a result from outside the check file.
    pub definition: Option<[u8; 32]>,
    /// The run it came from; `None` for none.
    pub run: Option<[u8; 32]>,
    /// Its report blob; `None` for none.
    pub report: Option<BlobId>,
    /// When the check completed, in Unix seconds; 0 for the record's own time.
    pub completed_at: i64,
    /// Its one-line summary.
    pub summary: String,
}

impl CheckRecord {
    /// Where it was recorded.
    pub fn origin(&self) -> CheckOrigin {
        CheckOrigin::of(&self.origin)
    }

    /// Its fact, encoded again from its fields.
    pub fn fact(&self) -> Result<Fact, RepoError> {
        let body = encode_body(
            &self.name,
            &self.stage,
            &self.origin,
            self.definition,
            self.run,
            self.report,
            self.completed_at,
            &self.summary,
        )?;
        let fact = Fact::new(
            FactKind::Check,
            self.state.code(),
            self.tree.0.0,
            self.key,
            self.ts,
            self.actor.clone(),
            body,
        )?;
        Ok(fact)
    }
}

/// What [`Repo::check_record`] records.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecordRequest {
    /// The tree the result is about.
    pub tree: TreeId,
    /// The check key, which the caller computed before the lock.
    pub key: [u8; 32],
    /// The state.
    pub state: CheckState,
    /// The check's name.
    pub name: String,
    /// The stage; [`DEFAULT_STAGE`] unless set.
    pub stage: String,
    /// Where it is recorded; [`LOCAL_ORIGIN`] unless set.
    pub origin: String,
    /// The check's definition digest; `None` for none.
    pub definition: Option<[u8; 32]>,
    /// The run it came from; `None` for none.
    pub run: Option<[u8; 32]>,
    /// The report's bytes, stored as a blob before the lock; `None` for none.
    pub report: Option<Vec<u8>>,
    /// When the check completed, in Unix seconds; 0 for the record's own time.
    pub completed_at: i64,
    /// The one-line summary; empty unless set.
    pub summary: String,
    /// Who records it.
    pub actor: String,
    /// The record's time, in Unix seconds.
    pub ts: i64,
}

impl RecordRequest {
    /// A record of `state` for check `name` on `tree` under `key`, by `actor` at `ts`: stage
    /// [`DEFAULT_STAGE`], origin [`LOCAL_ORIGIN`], no definition, run or report, completed at
    /// the record's time, an empty summary.
    pub fn new(
        tree: TreeId,
        key: [u8; 32],
        state: CheckState,
        name: &str,
        actor: &str,
        ts: i64,
    ) -> RecordRequest {
        RecordRequest {
            tree,
            key,
            state,
            name: name.to_owned(),
            stage: DEFAULT_STAGE.to_owned(),
            origin: LOCAL_ORIGIN.to_owned(),
            definition: None,
            run: None,
            report: None,
            completed_at: 0,
            summary: String::new(),
            actor: actor.to_owned(),
            ts,
        }
    }

    /// The Check fact `req` records, naming `report` as its report blob. A field longer than
    /// its body field holds is [`StoreError::BadCall`]; an actor past 255 bytes
    /// [`StoreError::Limit`].
    pub fn fact_of(req: &RecordRequest, report: Option<BlobId>) -> Result<Fact, RepoError> {
        let body = encode_body(
            &req.name,
            &req.stage,
            &req.origin,
            req.definition,
            req.run,
            report,
            req.completed_at,
            &req.summary,
        )?;
        let fact = Fact::new(
            FactKind::Check,
            req.state.code(),
            req.tree.0.0,
            req.key,
            req.ts,
            req.actor.clone(),
            body,
        )?;
        Ok(fact)
    }
}

/// What [`Repo::check_record`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Recorded {
    /// The record: the new one, or the one already there.
    pub record: CheckRecord,
    /// Whether the store held the same record already, and nothing was written.
    pub replayed: bool,
    /// The seq of the frame written; `None` when replayed.
    pub op: Option<u64>,
    /// What went wrong after the frame was durable.
    pub warnings: Vec<String>,
}

/// The Check fact `fact`, decoded with its record id. A fact of another kind, or a body its
/// layout does not read as exactly, is [`RepoError::Internal`]: the store checked both.
pub fn decode_check(fact: &Fact) -> Result<CheckRecord, RepoError> {
    // 1. The kind and the state.
    if fact.kind() != FactKind::Check {
        return Err(RepoError::Internal(format!(
            "a {:?} fact is no check record",
            fact.kind()
        )));
    }
    let record_state = CheckState::from_code(fact.ty())
        .ok_or_else(|| RepoError::Internal(format!("a Check fact of type {}", fact.ty())))?;

    // 2. The body, field by field, all of it.
    let mut r = Body { bytes: fact.body() };
    let name = r.string(MAX_NAME_BYTES)?;
    let stage = r.string(MAX_STAGE_BYTES)?;
    let origin = r.string(MAX_ORIGIN_BYTES)?;
    let definition = r.optional_id()?;
    let run = r.optional_id()?;
    let report = r.optional_id()?.map(|id| BlobId::new(ObjectId::new(id)));
    let completed_at = r.i64()?;
    let summary = r.string(MAX_SUMMARY_BYTES)?;
    if !r.bytes.is_empty() {
        return Err(RepoError::Internal(
            "a Check fact body with bytes past its summary".to_owned(),
        ));
    }

    // 3. The record, and its id.
    let record = check_record_id(fact)?;
    Ok(CheckRecord {
        record,
        tree: TreeId::new(ObjectId::new(fact.subject())),
        key: fact.other(),
        state: record_state,
        ts: fact.ts(),
        actor: fact.actor().to_owned(),
        name,
        stage,
        origin,
        definition,
        run,
        report,
        completed_at,
        summary,
    })
}

/// The Check body of these fields, in the frozen order; a string longer than its field holds
/// is [`StoreError::BadCall`].
#[allow(
    clippy::too_many_arguments,
    reason = "the body's eight fields, in order"
)]
fn encode_body(
    name: &str,
    stage: &str,
    origin: &str,
    definition: Option<[u8; 32]>,
    run: Option<[u8; 32]>,
    report: Option<BlobId>,
    completed_at: i64,
    summary: &str,
) -> Result<Vec<u8>, RepoError> {
    let mut body = Vec::new();
    for (what, text, max) in [
        ("name", name, MAX_NAME_BYTES),
        ("stage", stage, MAX_STAGE_BYTES),
        ("origin", origin, MAX_ORIGIN_BYTES),
    ] {
        put_str(&mut body, what, text, max)?;
    }
    body.extend_from_slice(&definition.unwrap_or([0; 32]));
    body.extend_from_slice(&run.unwrap_or([0; 32]));
    body.extend_from_slice(&report.map_or([0; 32], |id| id.0.0));
    body.extend_from_slice(&completed_at.to_le_bytes());
    put_str(&mut body, "summary", summary, MAX_SUMMARY_BYTES)?;
    Ok(body)
}

/// Appends `text` as `u8 len | UTF-8`; past `max` bytes, [`StoreError::BadCall`].
fn put_str(body: &mut Vec<u8>, what: &str, text: &str, max: usize) -> Result<(), RepoError> {
    let len = u8::try_from(text.len())
        .ok()
        .filter(|&len| usize::from(len) <= max)
        .ok_or_else(|| {
            StoreError::BadCall(format!(
                "a check record's {what} of {} bytes: at most {max}",
                text.len()
            ))
        })?;
    body.push(len);
    body.extend_from_slice(text.as_bytes());
    Ok(())
}

/// A Check fact body, read field by field.
struct Body<'a> {
    bytes: &'a [u8],
}

impl<'a> Body<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], RepoError> {
        if self.bytes.len() < n {
            return Err(RepoError::Internal(
                "a Check fact body cut short".to_owned(),
            ));
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }

    fn string(&mut self, max: usize) -> Result<String, RepoError> {
        let len = usize::from(self.take(1)?[0]);
        if len > max {
            return Err(RepoError::Internal(format!(
                "a Check fact string of {len} bytes: at most {max}"
            )));
        }
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| RepoError::Internal("a Check fact string not UTF-8".to_owned()))
    }

    /// An id field: `None` when all zero.
    fn optional_id(&mut self) -> Result<Option<[u8; 32]>, RepoError> {
        let mut id = [0; 32];
        id.copy_from_slice(self.take(32)?);
        Ok((id != [0; 32]).then_some(id))
    }

    fn i64(&mut self) -> Result<i64, RepoError> {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(i64::from_le_bytes(bytes))
    }
}

/// How long before a request a held record may have been written and still be its replay, in
/// seconds: one day, the smallest `retention_days` of the access file (1). A replayed record is
/// then always still inside what `check status` reads; a held record written earlier is not
/// answered, a new record is written. A held record time later than the request's (the clock
/// moved back) counts as inside the window: only the completion times then decide.
pub const CHECK_REPLAY_WINDOW_S: i64 = 86_400;

/// When a result completed: `completed_at` when set, else the record's own time.
fn effective_completed_at(completed_at: i64, ts: i64) -> i64 {
    if completed_at == 0 { ts } else { completed_at }
}

/// Whether `held` is the record `req` would write: the same actor, tree, stage and key, the
/// same state, summary, report blob, run and origin, the same effective completion time (see
/// [`effective_completed_at`]; for `req`, its time is the one the new record would carry), and
/// `held` written at most [`CHECK_REPLAY_WINDOW_S`] before `req`'s time.
fn same(held: &CheckRecord, req: &RecordRequest, report: Option<BlobId>) -> bool {
    held.actor == req.actor
        && held.tree == req.tree
        && held.stage == req.stage
        && held.key == req.key
        && held.state == req.state
        && held.summary == req.summary
        && held.report == report
        && effective_completed_at(held.completed_at, held.ts)
            == effective_completed_at(req.completed_at, req.ts)
        && req.ts.saturating_sub(held.ts) <= CHECK_REPLAY_WINDOW_S
        && held.run == req.run
        && held.origin == req.origin
}

impl<O: ObjectStore> RepoRead<'_, O> {
    /// The check records about `tree`, in journal order.
    pub fn check_records_by_tree(&self, tree: TreeId) -> Result<Vec<CheckRecord>, RepoError> {
        decode_all(&self.meta.facts_by_subject(tree.0.0)?)
    }

    /// The check records under `key`, in journal order.
    pub fn check_records_by_key(&self, key: [u8; 32]) -> Result<Vec<CheckRecord>, RepoError> {
        decode_all(&self.meta.facts_by_other(key)?)
    }
}

/// The Check facts among `facts`, decoded, in their order.
fn decode_all(facts: &[Fact]) -> Result<Vec<CheckRecord>, RepoError> {
    (facts.iter())
        .filter(|fact| fact.kind() == FactKind::Check)
        .map(decode_check)
        .collect()
}

impl<O: ObjectStore> Repo<O> {
    /// Records `req` as one Check fact, answering once its frame is committed (full sync).
    ///
    /// A store before FORMAT 3 is [`StoreError::FormatRequired`] (`check`), nothing written.
    /// The report, if any, is stored as a blob and flushed first, outside the lock (W9). Then,
    /// under the lock: the last record under the key for the same stage, by anyone and for any
    /// tree, is answered, replayed, writing nothing (the blob stays for gc), when it has the
    /// same actor, tree, stage, key, state, summary, report blob, run and origin, completed at
    /// the same time (`completed_at`, or the record's own time when that is 0, so a repeat with
    /// no `completed_at` is a replay only within the same second), and was written at most
    /// [`CHECK_REPLAY_WINDOW_S`] before the request; otherwise one frame with the one fact. An earlier equal record, with another result after
    /// it (another recorder's or another tree's too), is not a replay. The first Check fact
    /// enables the store's `check` feature, which no build without it opens after.
    pub fn check_record(&self, req: &RecordRequest) -> Result<Recorded, RepoError> {
        // 1. A FORMAT 3 store, and the fact as it will be, before anything is written.
        self.require_check()?;
        let blob =
            (req.report.as_deref()).map(|bytes| Hashed::new(ObjectKind::Blob, bytes.to_vec()));
        let report = blob.as_ref().map(|blob| BlobId::new(blob.id()));
        let fact = RecordRequest::fact_of(req, report)?;

        // 2. The report, durable before the frame.
        if let Some(blob) = blob {
            self.objects.put_hashed_batch(vec![blob])?;
            self.objects.flush()?;
        }

        // 3. Under the lock: the same record answered, else the one frame.
        let mut write = self.meta.write()?;
        let read = self.snapshot()?;
        let held = read.check_records_by_key(req.key)?;
        drop(read);
        // Only the LAST record under this key for this stage (journal order), whoever recorded
        // it and for whatever tree, can be replayed, and only when it is equal in every field,
        // the tree and the actor included, completed at the same time and written at most a day
        // before: the same content after another result, another recorder's or another tree's
        // too, a re-run that completes later, or a repeat past the window, is a new record.
        let last = (held.into_iter())
            .rfind(|held| held.stage == req.stage)
            .filter(|held| same(held, req, report));
        if let Some(held) = last {
            return Ok(Recorded {
                record: held,
                replayed: true,
                op: None,
                warnings: Vec::new(),
            });
        }
        let record = decode_check(&fact)?;
        write.put_fact(fact, Expect::Any)?;
        let (op, warnings) = match write.commit() {
            Ok(CommitInfo { frame_seq, .. }) => (frame_seq, Vec::new()),
            Err(StoreError::PostCommit {
                frame_seq,
                frame_crc,
                source,
            }) => {
                let id = OpId::new(frame_seq, frame_crc);
                (
                    frame_seq,
                    vec![post_commit_warning("the check record", id, &source)],
                )
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Recorded {
            record,
            replayed: false,
            op: Some(op),
            warnings,
        })
    }

    /// Refuses a store before FORMAT 3, which holds no fact.
    pub fn require_check(&self) -> Result<(), RepoError> {
        if self.format() == StoreFormat::V3 {
            return Ok(());
        }
        Err(StoreError::FormatRequired {
            name: FEATURE.to_owned(),
            needs: StoreFormat::V3.version(),
            store: self.format().version(),
        }
        .into())
    }
}
