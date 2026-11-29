//! The land itself: [`Repo::land`] and [`Repo::land_gated`], its request and outcome, and the
//! merge and publication steps the detached land and the rebase share.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::fmt;
use std::thread;
use std::time::Duration;

use swarmops_core::{
    BlobId, Changeset, ChangesetId, DeltaEntry, Hashed, ObjectId, ObjectKind, RepoPath, Signature,
    TreeId,
};
use swarmops_merge::diff3;
use swarmops_merge::tree_merge::FileConflict;
use swarmops_store::{ObjectStore, Recovered, Serve, Turn};

use crate::commit::{CommitRequest, Draft, WrittenChangeset};
use crate::error::RepoError;
use crate::merge::MergeOutcome;
use crate::read::{RepoRead, StoredChangeset};
use crate::repo::Repo;

use super::batch;
use super::key::{KeyFound, Ours, TargetWalk};
use super::resolve::Resolving;
use super::{Publication, Published, Relocate, Resolutions, SealFn};

/// The metadata key of a landed changeset's idempotency key.
pub(super) const LAND_KEY: &str = "land_key";

/// The metadata key that names who landed a changeset: every changeset a land makes carries it.
const LANDER: &str = "lander";

/// The metadata key of the chain a landed changeset squashed.
pub(super) const SQUASHED_FROM: &str = "squashed_from";

/// The keys of a head's metadata that a land copies to the changeset it makes: who made the change.
const COPIED: [&str; 2] = ["agent", "run_id"];

/// The attempts a land makes by default ([`LandRequest::new`]).
const MAX_ATTEMPTS: u32 = 8;

/// The most changesets a conflict report lists for one path ([`MergeConflicts::touches`]), newest
/// first (the M18 design §5).
pub const MAX_TOUCHES_PER_FILE: usize = 16;

/// A land to make ([`Repo::land`]): the change, the first-parent chain from `base` to `head`, onto
/// the ref `target`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LandRequest {
    /// The change's head: the last changeset of the chain the land squashes.
    pub head: ChangesetId,
    /// Where the change starts: a first-parent ancestor of `head`, whose own changes are not part
    /// of it, on the target or not. `None`: the merge base of `head` and the target's head, along
    /// first parents.
    pub base: Option<ChangesetId>,
    /// The ref to land on: `main` or `release/<x>`, which must exist.
    pub target: String,
    /// The land's idempotency key, which the landed changeset records as `land_key`: a land with
    /// one looks for it on the target first, and replays the land it finds. The land takes it as
    /// it is; the operations layer checks its form (1 to 64 letters, digits and `-`).
    pub key: Option<String>,
    /// The landed changeset's message; `None`: the head's.
    pub message: Option<Vec<u8>>,
    /// Who lands: the landed changeset's committer, whose name the land records as `lander`, and
    /// who moves the target, as the reflog names them (at most 255 bytes).
    pub lander: Signature,
    /// More metadata for the landed changeset, beside what the land records itself (`agent`,
    /// `run_id`, `land_key`, `lander` and `squashed_from`): the lander's run as `lander_run_id`,
    /// say, or a change request's id. Any order: the land sorts it. A key the land records too
    /// makes a changeset it cannot encode: [`RepoError::Codec`], before anything is written.
    pub lander_metadata: Vec<(String, Vec<u8>)>,
    /// How many attempts the land makes at most before [`RepoError::RetryExhausted`]; 0 counts as
    /// 1. The operations layer takes 1 to 32. A land with `expect_target` makes one.
    pub max_attempts: u32,
    /// Publish only while the target names this changeset (M5): one attempt, merged onto it and
    /// published by compare-and-swap, never relocated; a target that names another, when the
    /// attempt reads it or when it publishes, is [`RepoError::CasMismatch`], and nothing is
    /// recorded. `None`: the
    /// land merges onto whatever the target names, and retries.
    pub expect_target: Option<ChangesetId>,
    /// What to make of some paths of the merge, decided against a head of the target, which
    /// each attempt applies to its merge before its conflict check ([`Resolutions`]); `None`:
    /// none.
    pub resolutions: Option<Resolutions>,
    /// A change to commit on `head` first, `C` (the M16 design §4): its parents `[head]`, no
    /// `advance` ([`RepoError::LandCommit`] otherwise). The land writes `C`'s blobs and trees
    /// once, outside the lock, and its changeset object with `L`'s, so a land that conflicts or
    /// has nothing to land writes none; it squashes the chain with `C` at its end, and records
    /// `C` and `L` in its one frame; an attempt that lands nothing records neither. A keyed land with one replays the land
    /// whose last squashed changeset is on `head` with `C`'s tree. `None`: the head as it is.
    pub commit: Option<CommitRequest>,
}

impl LandRequest {
    /// A land of `head` onto `target` by `lander`: its base the merge base, no key, the head's
    /// message, no metadata of the lander's, 8 attempts at most, no expected target, and no
    /// resolutions.
    pub fn new(head: ChangesetId, target: &str, lander: Signature) -> LandRequest {
        LandRequest {
            head,
            base: None,
            target: target.to_owned(),
            key: None,
            message: None,
            lander,
            lander_metadata: Vec::new(),
            max_attempts: MAX_ATTEMPTS,
            expect_target: None,
            resolutions: None,
            commit: None,
        }
    }
}

/// What a land did ([`Repo::land`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LandOutcome {
    /// Whether it landed the change now, or found it landed by a land with its key.
    pub status: LandStatus,
    /// The landed changeset, `L`: the change squashed, on the target.
    pub landed: ChangesetId,
    /// The target's head `L` landed on: its parent.
    pub rebased_onto: ChangesetId,
    /// The base the change was taken from.
    pub base: ChangesetId,
    /// How many attempts it made: each read the target in a snapshot of its own, and published,
    /// or found the land made before.
    pub attempts: u32,
    /// Whether the publish made `L` anew on a head the target moved to after the land read it
    /// (the lock holder's relocation, [`crate::land`] step 6); a land with `expect_target` never
    /// is.
    pub relocated: bool,
    /// The changesets `L` squashed, oldest first: the head's first-parent chain after the base,
    /// ending at the head; for a replay, those the replayed changeset records.
    pub squashed_from: Vec<ChangesetId>,
    /// How many paths `L` changes: its delta's length.
    pub files_changed: usize,
    /// The paths both sides changed whose contents merged into content neither had, sorted;
    /// empty for a replay.
    pub auto_merged: Vec<RepoPath>,
    /// Steps after the commit point that failed, one line each: the land is committed all the
    /// same, and the next write to the store repairs what is missing.
    pub warnings: Vec<String>,
}

impl LandOutcome {
    /// Makes one of the fields given.
    #[expect(
        clippy::too_many_arguments,
        reason = "every field is required (the non-exhaustive design, decision 2)"
    )]
    pub fn new(
        status: LandStatus,
        landed: ChangesetId,
        rebased_onto: ChangesetId,
        base: ChangesetId,
        attempts: u32,
        relocated: bool,
        squashed_from: Vec<ChangesetId>,
        files_changed: usize,
        auto_merged: Vec<RepoPath>,
        warnings: Vec<String>,
    ) -> LandOutcome {
        LandOutcome {
            status,
            landed,
            rebased_onto,
            base,
            attempts,
            relocated,
            squashed_from,
            files_changed,
            auto_merged,
            warnings,
        }
    }
}

/// Whether a land landed its change ([`LandOutcome::status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LandStatus {
    /// It landed the change now.
    Landed,
    /// A land with the same key had landed the change before: nothing was written.
    Replayed,
}

/// Why a land has nothing to land ([`RepoError::NothingToLand`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NothingToLandReason {
    /// The head is on the target's first-parent chain.
    OnTarget,
    /// The target holds the change already: merged onto it, the change leaves its tree as it is.
    NoChanges,
}

impl NothingToLandReason {
    /// The reason's name, as the operations layer reports it: `on_target` or `no_changes`.
    pub fn as_str(self) -> &'static str {
        match self {
            NothingToLandReason::OnTarget => "on_target",
            NothingToLandReason::NoChanges => "no_changes",
        }
    }
}

/// The reason as a clause: "the head is on the target", "the target has the change already".
impl fmt::Display for NothingToLandReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NothingToLandReason::OnTarget => "the head is on the target",
            NothingToLandReason::NoChanges => "the target has the change already",
        })
    }
}

/// Why a land conflicts ([`RepoError::Conflict`]): the three-way merge of the change onto the
/// target's head, and what a report of it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MergeConflicts {
    /// The base the change was taken from.
    pub base: ChangesetId,
    /// The change's head.
    pub ours: ChangesetId,
    /// The target's head the change was merged onto.
    pub theirs: ChangesetId,
    /// The paths that conflict, sorted, each with its kind and the leaf each side holds there:
    /// every one, its hunks as a merge holds them ([`crate::merge`]: the first ones as diff3 made
    /// them, and each file's past those as one that spans them).
    pub conflicts: Vec<FileConflict>,
    /// The paths both sides changed whose contents merged cleanly into content neither had,
    /// sorted.
    pub auto_merged: Vec<RepoPath>,
    /// For each conflicting path, the newest changeset on the target's first-parent chain since
    /// the base whose delta touches it (the path, a path below it, or one above it), and that
    /// changeset's `agent` metadata (empty when it names none). A path none of them touched has
    /// none: a base off the target can leave theirs' change below the walk.
    pub last_touched: BTreeMap<RepoPath, (ChangesetId, String)>,
    /// For each conflicting path, every changeset on the target's first-parent chain since the
    /// base whose delta touches it, newest first, with its `agent`, up to
    /// [`MAX_TOUCHES_PER_FILE`]: `last_touched`'s is the first. Empty unless set by
    /// [`MergeConflicts::with_touches`]; a land's conflict sets it.
    pub touches: BTreeMap<RepoPath, Touches>,
    /// The paths whose resolutions did not apply, sorted: the target's head holds there what the
    /// resolutions' `against` does not ([`Resolutions`]). Empty for a land without resolutions.
    pub stale: Vec<RepoPath>,
}

impl MergeConflicts {
    /// Makes one of the fields given.
    pub fn new(
        base: ChangesetId,
        ours: ChangesetId,
        theirs: ChangesetId,
        conflicts: Vec<FileConflict>,
        auto_merged: Vec<RepoPath>,
        last_touched: BTreeMap<RepoPath, (ChangesetId, String)>,
        stale: Vec<RepoPath>,
    ) -> MergeConflicts {
        MergeConflicts {
            base,
            ours,
            theirs,
            conflicts,
            auto_merged,
            last_touched,
            touches: BTreeMap::new(),
            stale,
        }
    }

    /// These conflicts with `touches` ([`MergeConflicts::touches`]).
    #[must_use]
    pub fn with_touches(mut self, touches: BTreeMap<RepoPath, Touches>) -> MergeConflicts {
        self.touches = touches;
        self
    }
}

/// The changesets that touched one conflicting path ([`MergeConflicts::touches`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Touches {
    /// The changesets, newest first, each with its `agent` metadata (empty when it names none):
    /// at most [`MAX_TOUCHES_PER_FILE`].
    pub list: Vec<(ChangesetId, String)>,
    /// Whether more changesets since the base touched the path than `list` holds.
    pub more: More,
}

impl Touches {
    /// Makes one of the fields given.
    pub fn new(list: Vec<(ChangesetId, String)>, more: More) -> Touches {
        Touches { list, more }
    }
}

/// Whether a list left something out ([`Touches::more`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum More {
    /// It holds everything.
    #[default]
    No,
    /// There was more than it holds.
    Yes,
}

/// Why a gated land ([`Repo::land_gated`]) failed: the land's own error, or its gate's refusal
/// of an attempt, as the gate gave it.
#[derive(Debug)]
#[non_exhaustive]
pub enum Gated<R> {
    /// The land failed as [`Repo::land`] fails.
    Repo(RepoError),
    /// The gate refused an attempt: nothing of that attempt was prepared, written or published.
    Refused(R),
}

/// How long a land waits before its attempt `attempt`, counted from 1 (operations spec §3 step
/// 7): nothing before the fourth; from it, `min(2 s, 25 ms·2^attempt)·U(0.5, 1.5)`, `U` drawn from
/// the BLAKE3 hash of `seed` and the attempt's number, so that the same land waits the same each
/// time, and landers of other changes spread out. A land's seed is its key, or its head's id.
pub fn backoff(attempt: u32, seed: &[u8]) -> Duration {
    if attempt < 4 {
        return Duration::ZERO;
    }
    let step = Duration::from_millis(25)
        .saturating_mul(1_u32 << attempt.min(16))
        .min(Duration::from_secs(2));
    let mut hasher = blake3::Hasher::new();
    hasher.update(seed);
    hasher.update(&attempt.to_le_bytes());
    let [a, b, c, d, ..] = *hasher.finalize().as_bytes();
    let unit = f64::from(u32::from_le_bytes([a, b, c, d])) / 4_294_967_296.0;
    step.mul_f64(0.5 + unit)
}

impl<O: ObjectStore> Repo<O> {
    /// Lands `req`: merges its change three-way onto the target's head and publishes the result
    /// as one changeset in one write transaction, by the steps [the module documentation](super)
    /// gives, with their errors. Nothing is recorded unless it lands; a replay writes nothing.
    /// Its resolutions are read before the first attempt: [`RepoError::NotFound`] for an
    /// `against` the store does not hold, [`RepoError::MissingBlob`] for a blob one names by id
    /// that it does not hold.
    pub fn land(&self, req: LandRequest) -> Result<LandOutcome, RepoError> {
        // A gate that never refuses.
        let open = |_| Ok::<(), Infallible>(());
        match self.land_gated(req, open) {
            Ok(outcome) => Ok(outcome),
            Err(Gated::Repo(e)) => Err(e),
            Err(Gated::Refused(never)) => match never {},
        }
    }

    /// [`Repo::land`], `gate` asked before each attempt with the attempt's number, counted from
    /// 1: after the attempt's backoff, before its snapshot (before the request's check, for the
    /// first). A refusal stops the land there, as [`Gated::Refused`]: that attempt prepares,
    /// writes and publishes nothing, so the journal holds no frame of the land. The gate is asked
    /// outside the store's lock: what it decides holds for the attempt it is asked about, not up
    /// to that attempt's publish.
    pub fn land_gated<R>(
        &self,
        req: LandRequest,
        gate: impl FnMut(u32) -> Result<(), R>,
    ) -> Result<LandOutcome, Gated<R>> {
        self.land_sealed(req, gate, None)
    }

    /// [`Repo::land_gated`] whose changeset is sealed (M42), when `seal` is given: each attempt
    /// that reaches its write stages the changeset it would write, `U`, writes and flushes its
    /// blobs and trees, calls `seal` with `U` outside every lock, and writes the changeset the
    /// seal makes of it, `L`, with the change's `C` in one batch and one flush; `U`'s object is
    /// never written. A sealed land publishes as an exact land does, never made anew under the
    /// lock ([`Relocate::Never`]): a target that moved before its publish makes the next attempt
    /// merge and seal again, and `relocated` is always false. A refusal of `seal` ends the land
    /// with [`RepoError::SealRefused`], as [`Gated::Repo`], nothing of it recorded. Without
    /// `seal` it is [`Repo::land_gated`].
    pub fn land_sealed<R>(
        &self,
        req: LandRequest,
        mut gate: impl FnMut(u32) -> Result<(), R>,
        mut seal: Option<&mut SealFn<'_>>,
    ) -> Result<LandOutcome, Gated<R>> {
        // 1. The request, checked in the snapshot the first attempt reads in, once the gate lets
        //    the first attempt start.
        gate(1).map_err(Gated::Refused)?;
        let Started {
            mut landing,
            read,
            theirs,
        } = self.start(req).map_err(Gated::Repo)?;
        let seed = match &landing.req.key {
            Some(key) => key.as_bytes().to_vec(),
            None => landing.req.head.0.0.to_vec(),
        };
        let expected = landing.req.expect_target;
        let max_attempts = match expected {
            Some(_) => 1,
            None => landing.req.max_attempts.max(1),
        };

        // 2. The attempts, each from what the target names.
        let (mut read, mut theirs) = (Some(read), theirs);
        let mut lost = Recovered::default();
        for attempt in 1..=max_attempts {
            // The first attempt reads in the snapshot the request was checked in; a later one
            // waits, asks the gate, then reads afresh.
            let read = if let Some(read) = read.take() {
                read
            } else {
                thread::sleep(backoff(attempt, &seed));
                gate(attempt).map_err(Gated::Refused)?;
                let read = self.snapshot().map_err(Gated::Repo)?;
                theirs = target_head(&read, &landing.req.target).map_err(Gated::Repo)?;
                read
            };
            let tried = landing.attempt(read, theirs, attempt, seal.as_deref_mut());
            match tried.map_err(Gated::Repo)? {
                Attempt::Done(outcome) => return Ok(outcome),
                Attempt::Moved { actual, recovered } => (theirs, lost) = (actual, recovered),
            }
        }

        // 3. Every attempt lost: an exact land's one, or all of them.
        if let Some(expected) = expected {
            return Err(Gated::Repo(RepoError::CasMismatch {
                target: landing.req.target,
                actual: theirs,
                expected,
                recovered: Box::new(lost),
            }));
        }
        Err(Gated::Repo(RepoError::RetryExhausted {
            attempts: max_attempts,
            actual: theirs,
        }))
    }

    /// Starts a land of `req` (step 1 of [the module documentation](super)): checks the request in
    /// a snapshot of its own, in which it reads the target's head, the change's head and base, and
    /// the resolutions. A rebase starts so too ([`crate::rebase`]).
    pub(crate) fn start(&self, mut req: LandRequest) -> Result<Started<'_, O>, RepoError> {
        self.check_ref_name(&req.target)?;
        let read = self.snapshot()?;
        let theirs = target_head(&read, &req.target)?;
        let head = stored(&read, req.head)?;
        let base = match req.base {
            Some(base) if read.is_ancestor(base, req.head)? => base,
            Some(base) => {
                return Err(RepoError::BaseNotAncestor {
                    base,
                    head: req.head,
                });
            }
            None => read
                .merge_base(req.head, theirs)?
                .ok_or(RepoError::NoMergeBase {
                    head: req.head,
                    theirs,
                })?,
        };
        let base = stored(&read, base)?;

        // The change committed on the head, staged once for every attempt: its changeset object
        // held until an attempt writes `L`.
        let (made, c_object) = match req.commit.take() {
            Some(commit) => {
                let (id, changeset, object) = self.write_made(&read, req.head, commit)?;
                (Some((id, changeset)), Some(object))
            }
            None => (None, None),
        };
        let ours = made.as_ref().map_or(head.changeset.root, |(_, c)| c.root);
        let resolving = (req.resolutions.take())
            .map(|resolutions| Resolving::new(self, &read, resolutions, ours))
            .transpose()?;
        let landing = Landing {
            repo: self,
            walk: TargetWalk::new(base.generation),
            req,
            head,
            made,
            held: c_object,
            base,
            squashed: None,
            prior: None,
            auto_merged: BTreeSet::new(),
            resolving,
        };
        Ok(Started {
            landing,
            read,
            theirs,
        })
    }

    /// `C`, the change `commit` of a land of `head`, its blobs and trees written and flushed
    /// outside the lock, not recorded, and its changeset object returned unwritten; its parents
    /// are looked up in `read`. [`RepoError::LandCommit`] unless its parents are `[head]` and it
    /// moves no ref.
    fn write_made(
        &self,
        read: &RepoRead<'_, O>,
        head: ChangesetId,
        commit: CommitRequest,
    ) -> Result<(ChangesetId, Changeset, Hashed), RepoError> {
        if commit.parents != [head] || commit.advance.is_some() {
            return Err(RepoError::LandCommit { head });
        }
        let (staged, _) = self.stage_commit(Some(read), commit)?;
        let (written, object) = staged.put_held(&self.objects)?;
        Ok((written.id, written.changeset, object))
    }

    /// What ref `target` names under the store's lock, after the write's tail check, which makes
    /// the frames a snapshot showed durable, or takes back those a failed sync left: a turn at
    /// the store's write queue taken for that alone, which records nothing of its own
    /// ([`super::batch`]). Leading, it serves the requests waiting there and removes what dead
    /// writers left in `meta/queue/`; waiting, it is answered the head its leader read.
    /// [`RepoError::NotFound`] if the ref does not exist.
    fn target_under_lock(&self, target: &str) -> Result<ChangesetId, RepoError> {
        let body = batch::encode_head(target)?;
        match self.meta.take_turn(&body, Serve::Queue)? {
            Turn::Answered(answer) => batch::answered_head(&answer),
            Turn::Lead(lead) => self.lead_head(lead, target),
            _ => Err(RepoError::unknown_variant("Turn")),
        }
    }
}

/// The changeset ref `target` names in `read`; [`RepoError::NotFound`] if it does not exist.
fn target_head<O: ObjectStore>(
    read: &RepoRead<'_, O>,
    target: &str,
) -> Result<ChangesetId, RepoError> {
    let state = read.get_ref(target)?;
    state
        .map(|state| state.target)
        .ok_or_else(|| RepoError::NotFound(target.to_owned()))
}

/// Changeset `id` as `read` holds it; [`RepoError::NotFound`] if it does not.
pub(super) fn stored<O: ObjectStore>(
    read: &RepoRead<'_, O>,
    id: ChangesetId,
) -> Result<StoredChangeset, RepoError> {
    read.changeset(id)?
        .ok_or_else(|| RepoError::NotFound(id.to_string()))
}

/// What one attempt of a land came to.
enum Attempt {
    /// The land is done: landed now, or found landed before.
    Done(LandOutcome),
    /// The target names `actual`, not the head the attempt read: try again from it.
    Moved {
        /// What the target names.
        actual: ChangesetId,
        /// What the publish's write transaction repaired first, if the publish found it moved.
        recovered: Recovered,
    },
}

/// A land started ([`Repo::start`]): its request checked, the snapshot it was checked in, and
/// the target's head there.
pub(crate) struct Started<'r, O: ObjectStore> {
    /// The land, before its first attempt.
    landing: Landing<'r, O>,
    /// The snapshot the request was checked in.
    read: RepoRead<'r, O>,
    /// What the target names there.
    theirs: ChangesetId,
}

impl<'r, O: ObjectStore> Started<'r, O> {
    /// The base the change is taken from.
    pub(crate) fn base(&self) -> ChangesetId {
        self.landing.base.id
    }

    /// What the target names in the snapshot.
    pub(crate) fn theirs(&self) -> ChangesetId {
        self.theirs
    }

    /// The snapshot the request was checked in.
    pub(crate) fn read(&self) -> &RepoRead<'r, O> {
        &self.read
    }

    /// One attempt's preparation onto the target's head in the snapshot (steps 2 to 4 of [the
    /// module documentation](super)), with the snapshot, for a caller that records the merge.
    pub(crate) fn prepare(mut self) -> Result<(RepoRead<'r, O>, Prep), RepoError> {
        let prep = self.landing.prepare(&self.read, self.theirs)?;
        Ok((self.read, prep))
    }
}

/// What an attempt's preparation came to (steps 2 to 4 of [the module documentation](super)).
pub(crate) enum Prep {
    /// The key's walk found the land made before, on the target's head `.0`: a replay, its
    /// `attempts` not yet counted.
    Replay(ChangesetId, LandOutcome),
    /// Nothing to land onto the target's head `.0`, for this reason.
    Nothing(ChangesetId, NothingToLandReason),
    /// The change merged onto the target's head. Boxed, as the merge would otherwise make every
    /// preparation this large.
    Merged(Box<Prepared>),
}

/// A change merged three-way onto the target's head, without conflicts: what a land writes and
/// publishes as `L`, and a rebase commits as `H'`.
pub(crate) struct Prepared {
    /// The merge: what turns the target's head's tree into the merged one (never empty), the
    /// contents it merged, and the paths it merged into new content.
    pub(crate) draft: MergeOutcome,
    /// The target's head it was merged onto.
    pub(crate) theirs: StoredChangeset,
    /// The base the change was taken from.
    pub(crate) base: ChangesetId,
    /// The chain the change squashes, oldest first: after the base, ending at the head.
    pub(crate) chain: Vec<ChangesetId>,
}

/// What a lost attempt made, for the next to merge again: the incremental re-merge.
struct Prior {
    /// The root of the target's head the attempt merged onto.
    onto: TreeId,
    /// The root of the changeset it made.
    root: TreeId,
    /// The paths that changeset's delta changes.
    paths: Vec<RepoPath>,
}

/// One land, across its attempts.
struct Landing<'r, O: ObjectStore> {
    repo: &'r Repo<O>,
    req: LandRequest,
    /// The change's head.
    head: StoredChangeset,
    /// `C`, the change committed on the head, its blobs and trees written: what the land
    /// squashes last and records before `L`. `None` for a land without changes.
    made: Option<(ChangesetId, Changeset)>,
    /// `C`'s changeset object, not yet put: the first attempt that writes `L` puts it. `None`
    /// once put, and for a land without changes.
    held: Option<Hashed>,
    /// The base the change was taken from.
    base: StoredChangeset,
    /// The chain the land squashes, oldest first, once an attempt has walked it.
    squashed: Option<Vec<ChangesetId>>,
    /// The walk down the target's first parents, which each attempt continues.
    walk: TargetWalk,
    /// What the last attempt made, when it lost its race.
    prior: Option<Prior>,
    /// The paths the attempts merged into new content.
    auto_merged: BTreeSet<RepoPath>,
    /// The request's resolutions, read before the first attempt; `None` without any.
    resolving: Option<Resolving>,
}

impl<O: ObjectStore> Landing<'_, O> {
    /// One attempt (steps 2 to 6 of [the module documentation](super)), in `read`, whose target
    /// names `theirs`: its preparation, then the write and the publish of what it merged.
    fn attempt(
        &mut self,
        read: RepoRead<'_, O>,
        theirs: ChangesetId,
        attempt: u32,
        seal: Option<&mut SealFn<'_>>,
    ) -> Result<Attempt, RepoError> {
        // 1. Steps 2 to 4; a finding without a merge is settled under the lock.
        let prepared = match self.prepare(&read, theirs)? {
            Prep::Replay(seen, replay) => {
                let replay = LandOutcome {
                    attempts: attempt,
                    ..replay
                };
                return self.settled(seen, Ok(replay));
            }
            Prep::Nothing(seen, reason) => {
                return self.settled(seen, Err(RepoError::NothingToLand(reason)));
            }
            Prep::Merged(prepared) => *prepared,
        };

        // 2. Steps 5 and 6. The snapshot is not read past the land's own write; the publish
        //    reads the frames it does not hold, for the key.
        let next_seq = read.next_seq();
        drop(read);
        self.publish(prepared, attempt, next_seq, seal)
    }

    /// Steps 2 to 4 of [the module documentation](super), in `read`, whose target names
    /// `theirs`: what the land has to do there, or the merge to record.
    fn prepare(&mut self, read: &RepoRead<'_, O>, theirs: ChangesetId) -> Result<Prep, RepoError> {
        // 1. A head on the target's chain, unless the land commits a change on it.
        if self.made.is_none() && read.is_ancestor(self.req.head, theirs)? {
            return Ok(Prep::Nothing(theirs, NothingToLandReason::OnTarget));
        }
        let chain = self.squashed()?;
        let theirs = stored(read, theirs)?;

        // 2. The key's walk: a replay, or a key reused, on the target or on another ref.
        if let Some(key) = &self.req.key {
            match self.walk.find_key(read, &theirs, key, self.ours())? {
                Some(KeyFound::Replay(found)) => {
                    let replay = LandOutcome {
                        status: LandStatus::Replayed,
                        landed: found.id,
                        rebased_onto: found.parent,
                        base: self.base.id,
                        attempts: 0,
                        relocated: false,
                        squashed_from: found.squashed_from,
                        files_changed: found.files_changed,
                        auto_merged: Vec::new(),
                        warnings: Vec::new(),
                    };
                    return Ok(Prep::Replay(theirs.id, replay));
                }
                Some(KeyFound::Reused(landed)) => {
                    return Err(RepoError::KeyReused {
                        key: key.clone(),
                        landed,
                        target: self.req.target.clone(),
                    });
                }
                None => {
                    // The target holds no land of the key: another ref may.
                    let target = &self.req.target;
                    let elsewhere = self.walk.find_elsewhere(read, target, key, &theirs)?;
                    if let Some((ref_name, landed)) = elsewhere {
                        return Err(RepoError::KeyReused {
                            key: key.clone(),
                            landed,
                            target: ref_name,
                        });
                    }
                }
            }
        }

        // 3. An exact land onto another head than the one it expects: nothing to merge.
        if let Some(expected) = self.req.expect_target
            && theirs.id != expected
        {
            return Err(RepoError::CasMismatch {
                target: self.req.target.clone(),
                actual: theirs.id,
                expected,
                recovered: Box::default(),
            });
        }

        // 4. The merge, its resolutions, and its conflicts.
        let mut merged = self.merge(&theirs)?;
        let stale = match &self.resolving {
            Some(resolving) => resolving.apply(read, theirs.changeset.root, &mut merged)?,
            None => Vec::new(),
        };
        if !merged.conflicts.is_empty() || !stale.is_empty() {
            return Err(self.conflict(read, &theirs, merged, stale)?);
        }
        if merged.delta.is_empty() {
            return Ok(Prep::Nothing(theirs.id, NothingToLandReason::NoChanges));
        }
        Ok(Prep::Merged(Box::new(Prepared {
            draft: merged,
            theirs,
            base: self.base.id,
            chain,
        })))
    }

    /// Steps 5 and 6 of [the module documentation](super): writes `L` from `prepared`, then
    /// publishes it, checking the key against the frames from `next_seq` on, which the snapshot
    /// `prepared` was prepared in does not hold; sealed by `seal` when it is given.
    fn publish(
        &mut self,
        prepared: Prepared,
        attempt: u32,
        next_seq: u64,
        seal: Option<&mut SealFn<'_>>,
    ) -> Result<Attempt, RepoError> {
        let Prepared {
            draft,
            theirs,
            chain,
            ..
        } = prepared;
        self.auto_merged.extend(draft.auto_merged);
        let (delta, blobs) = (draft.delta, draft.new_blobs);
        let publication = self.write(&theirs, delta, blobs, &chain, next_seq, seal)?;
        match self.repo.publish(&publication)? {
            Published::Landed {
                id,
                onto,
                relocated,
                merged_in_lock,
                files_changed,
                warnings,
            } => {
                self.auto_merged.extend(merged_in_lock);
                Ok(Attempt::Done(LandOutcome {
                    status: LandStatus::Landed,
                    landed: id,
                    rebased_onto: onto,
                    base: self.base.id,
                    attempts: attempt,
                    relocated,
                    squashed_from: chain,
                    files_changed,
                    auto_merged: std::mem::take(&mut self.auto_merged).into_iter().collect(),
                    warnings,
                }))
            }
            Published::Replayed {
                id,
                onto,
                squashed_from,
                files_changed,
            } => Ok(Attempt::Done(LandOutcome {
                status: LandStatus::Replayed,
                landed: id,
                rebased_onto: onto,
                base: self.base.id,
                attempts: attempt,
                relocated: false,
                squashed_from,
                files_changed,
                auto_merged: Vec::new(),
                warnings: Vec::new(),
            })),
            Published::Moved { actual, recovered } => {
                self.prior = Some(Prior {
                    onto: theirs.changeset.root,
                    root: publication.changeset.root,
                    paths: (publication.changeset.delta.iter())
                        .map(|entry| entry.path.clone())
                        .collect(),
                });
                Ok(Attempt::Moved { actual, recovered })
            }
        }
    }

    /// The chain the land squashes ([`chain`]), walked the first time an attempt needs it.
    fn squashed(&mut self) -> Result<Vec<ChangesetId>, RepoError> {
        if let Some(squashed) = &self.squashed {
            return Ok(squashed.clone());
        }
        let mut chain = chain(self.repo, self.base.id, self.head.id)?;
        chain.extend(self.made.as_ref().map(|(id, _)| *id));
        self.squashed = Some(chain.clone());
        Ok(chain)
    }

    /// The merge of the change onto `theirs`: the incremental re-merge of what the last attempt
    /// made, when one lost its race, unless it conflicts; else the whole merge, from the base.
    fn merge(&self, theirs: &StoredChangeset) -> Result<MergeOutcome, RepoError> {
        if let Some(prior) = &self.prior {
            let again = (self.repo).merge_trees(
                prior.onto,
                prior.root,
                theirs.changeset.root,
                &prior.paths,
            )?;
            if again.conflicts.is_empty() {
                return Ok(again);
            }
        }
        merge_tip(self.repo, &self.base, self.tip(), theirs)
    }

    /// The change's last changeset: `C` for a land with changes, else the head.
    fn tip(&self) -> &Changeset {
        self.made
            .as_ref()
            .map_or(&self.head.changeset, |(_, made)| made)
    }

    /// What a changeset carrying the land's key must have squashed to be this land's
    /// ([`Ours`]).
    fn ours(&self) -> Ours {
        match &self.made {
            Some((_, made)) => Ours::Commit {
                head: self.head.id,
                root: made.root,
            },
            None => Ours::Chain(self.head.id),
        }
    }

    /// The error of a merge onto `theirs` that conflicts, or whose resolutions of `stale` did not
    /// apply: its conflicts, with who last touched each path on the target since the base, from
    /// the walk, and the stale paths.
    fn conflict(
        &mut self,
        read: &RepoRead<'_, O>,
        theirs: &StoredChangeset,
        merged: MergeOutcome,
        stale: Vec<RepoPath>,
    ) -> Result<RepoError, RepoError> {
        let sides = Sides {
            base: self.base.id,
            ours: self.head.id,
            theirs,
        };
        conflict_report(&mut self.walk, read, sides, merged, stale)
    }

    /// Writes the changeset the land publishes, `L`, and flushes it (step 5): `delta` applied to
    /// `theirs`' tree, the merged contents `new_blobs` among its blobs; its publication checks the
    /// key against the frames from `next_seq` on. With `seal`, `L` is the changeset the seal makes
    /// of the one it would be, and is published as it is or not at all ([`Repo::land_sealed`]).
    fn write(
        &mut self,
        theirs: &StoredChangeset,
        delta: Vec<DeltaEntry>,
        new_blobs: BTreeMap<BlobId, Vec<u8>>,
        squashed: &[ChangesetId],
        next_seq: u64,
        seal: Option<&mut SealFn<'_>>,
    ) -> Result<Publication, RepoError> {
        // 1. `L` on theirs, `C`'s object in its batch once `L` is staged: one flush makes both
        //    durable before the publish names them (I1), and a land whose `L` cannot be written
        //    writes neither.
        let c_object: Vec<Hashed> = self.held.take().into_iter().collect();
        let head = self.tip();
        let recorded = Recorded {
            key: self.req.key.as_deref(),
            lander: &self.req.lander,
            extra: &self.req.lander_metadata,
            squashed,
        };
        let squash = Squash {
            theirs,
            head,
            delta,
            new_blobs,
            lander: self.req.lander.clone(),
            message: self.req.message.clone(),
            metadata: metadata(head, recorded),
        };
        let sealed = seal.is_some();
        let written = write_squash_with(self.repo, squash, c_object, seal)?;

        // 2. An exact land publishes the tree it was checked with, or nothing (M5); a sealed
        //    land the changeset that was signed, or nothing.
        let relocate = match self.req.expect_target {
            Some(_) => Relocate::Never,
            None if sealed => Relocate::Never,
            None => Relocate::Allow,
        };
        Ok(Publication {
            target: self.req.target.clone(),
            onto: theirs.id,
            id: written.id,
            changeset: written.changeset,
            actor: String::from_utf8_lossy(&self.req.lander.name).into_owned(),
            relocate,
            first: self.made.clone(),
            key: self.req.key.clone(),
            next_seq,
            head: self.head.id,
        })
    }

    /// `found`, an attempt's finding that the land is done, landed now or before, or has nothing to
    /// land, decided under the lock: so if the target still names `seen`, the head the attempt
    /// read; else another attempt from what it names.
    fn settled(
        &self,
        seen: ChangesetId,
        found: Result<LandOutcome, RepoError>,
    ) -> Result<Attempt, RepoError> {
        let now = self.repo.target_under_lock(&self.req.target)?;
        if now != seen {
            return Ok(Attempt::Moved {
                actual: now,
                recovered: Recovered::default(),
            });
        }
        found.map(Attempt::Done)
    }
}

/// What a land records of itself in the changeset it makes, beside what it copies from the head.
#[derive(Clone, Copy)]
pub(super) struct Recorded<'a> {
    /// The land's key, recorded as `land_key`.
    pub(super) key: Option<&'a str>,
    /// Who lands, whose name is recorded as `lander`.
    pub(super) lander: &'a Signature,
    /// The lander's own metadata.
    pub(super) extra: &'a [(String, Vec<u8>)],
    /// The chain recorded as `squashed_from`, oldest first.
    pub(super) squashed: &'a [ChangesetId],
}

/// The metadata of the changeset a land makes of the change whose head is `head`, sorted by key:
/// the head's `agent` and `run_id`, the land's key, the lander, the lander's own metadata and the
/// chain, as `recorded` gives them.
pub(super) fn metadata(head: &Changeset, recorded: Recorded<'_>) -> Vec<(String, Vec<u8>)> {
    let mut metadata: Vec<(String, Vec<u8>)> = (head.metadata.iter())
        .filter(|(key, _)| COPIED.contains(&key.as_str()))
        .cloned()
        .collect();
    if let Some(key) = recorded.key {
        metadata.push((LAND_KEY.to_owned(), key.as_bytes().to_vec()));
    }
    metadata.push((LANDER.to_owned(), recorded.lander.name.clone()));
    metadata.extend(recorded.extra.iter().cloned());
    let chain: Vec<String> = (recorded.squashed.iter())
        .map(ToString::to_string)
        .collect();
    metadata.push((SQUASHED_FROM.to_owned(), chain.join(" ").into_bytes()));
    metadata.sort_by(|a, b| a.0.cmp(&b.0));
    metadata
}

/// The chain a land squashes, from `base` (exclusive) to `head`, oldest first, walked by the
/// changesets' objects, which name their parents by their hashes (an index record's parents are
/// what a damaged index says: a first-parent walk never takes them, [`RepoRead::walk_step`]):
/// [`RepoError::MergeChangeset`] for a changeset of it with two parents or more. The land's step
/// 2 and the detached land's.
pub(super) fn chain<O: ObjectStore>(
    repo: &Repo<O>,
    base: ChangesetId,
    head: ChangesetId,
) -> Result<Vec<ChangesetId>, RepoError> {
    let mut chain = Vec::new();
    let mut at = head;
    while at != base {
        let parents = repo.changeset_object(at)?.parents;
        if parents.len() > 1 {
            return Err(RepoError::MergeChangeset(at));
        }
        chain.push(at);
        // The base is a first-parent ancestor of the head: a root comes after it, if at all.
        at = *parents
            .first()
            .ok_or(RepoError::BaseNotAncestor { base, head })?;
    }
    chain.reverse();
    Ok(chain)
}

/// The whole merge of a change, `base` to `head`, onto `theirs` (step 4's first attempt): the
/// one merge the land and the detached land make.
pub(super) fn merge_chain<O: ObjectStore>(
    repo: &Repo<O>,
    base: &StoredChangeset,
    head: &StoredChangeset,
    theirs: &StoredChangeset,
) -> Result<MergeOutcome, RepoError> {
    merge_tip(repo, base, &head.changeset, theirs)
}

/// [`merge_chain`] of a change whose last changeset is `tip`: the head, or a land's `C`.
fn merge_tip<O: ObjectStore>(
    repo: &Repo<O>,
    base: &StoredChangeset,
    tip: &Changeset,
    theirs: &StoredChangeset,
) -> Result<MergeOutcome, RepoError> {
    let roots = [base.changeset.root, tip.root, theirs.changeset.root];
    repo.merge_roots(roots, &diff3::merge_content)
}

/// The three sides of a merge a conflict report names.
#[derive(Clone, Copy)]
pub(super) struct Sides<'a> {
    /// The base the change was taken from.
    pub(super) base: ChangesetId,
    /// The change's head.
    pub(super) ours: ChangesetId,
    /// The changeset the change was merged onto.
    pub(super) theirs: &'a StoredChangeset,
}

/// The error of a merge onto `sides.theirs` that conflicts, or whose resolutions of `stale` did
/// not apply: its conflicts, with who touched each path on `theirs`' first-parent chain since the
/// base, newest first, from `walk`, and the stale paths.
pub(super) fn conflict_report<O: ObjectStore>(
    walk: &mut TargetWalk,
    read: &RepoRead<'_, O>,
    sides: Sides<'_>,
    merged: MergeOutcome,
    stale: Vec<RepoPath>,
) -> Result<RepoError, RepoError> {
    let paths: Vec<RepoPath> = (merged.conflicts.iter())
        .map(|conflict| conflict.path.clone())
        .collect();
    // 1. Every touch of each path, to its bound; the newest is the one that last touched it.
    let touches = walk.touches(read, sides.theirs, &paths, MAX_TOUCHES_PER_FILE)?;
    let last_touched = (touches.iter())
        .filter_map(|(path, touched)| Some((path.clone(), touched.list.first()?.clone())))
        .collect();

    // 2. The conflicts, with both.
    let conflicts = MergeConflicts::new(
        sides.base,
        sides.ours,
        sides.theirs.id,
        merged.conflicts,
        merged.auto_merged,
        last_touched,
        stale,
    );
    Ok(RepoError::Conflict(Box::new(
        conflicts.with_touches(touches),
    )))
}

/// The changeset a land makes, `L`, to write (step 5).
pub(super) struct Squash<'a> {
    /// The changeset `L` is made on, its one parent.
    pub(super) theirs: &'a StoredChangeset,
    /// The change's head, whose author and message `L` takes.
    pub(super) head: &'a Changeset,
    /// The merge's delta, applied to `theirs`' tree.
    pub(super) delta: Vec<DeltaEntry>,
    /// The merged contents among `L`'s blobs.
    pub(super) new_blobs: BTreeMap<BlobId, Vec<u8>>,
    /// Who lands: `L`'s committer.
    pub(super) lander: Signature,
    /// `L`'s message; `None`: the head's.
    pub(super) message: Option<Vec<u8>>,
    /// `L`'s metadata, sorted ([`metadata`]).
    pub(super) metadata: Vec<(String, Vec<u8>)>,
}

/// Writes `L` and flushes it (step 5): its blobs, trees and object are durable on return, before
/// anything names them (I1). A delta that changes nothing is [`NothingToLandReason::NoChanges`].
/// The one writer of `L`, the land's and the detached land's. With `seal`, `L` is the changeset
/// the seal makes of the one staged, whose own object is never written
/// ([`Repo::land_detached_sealed`]).
pub(super) fn write_squash<O: ObjectStore>(
    repo: &Repo<O>,
    squash: Squash<'_>,
    seal: Option<&mut SealFn<'_>>,
) -> Result<WrittenChangeset, RepoError> {
    write_squash_with(repo, squash, Vec::new(), seal)
}

/// [`write_squash`] with `beside`, objects nothing names yet, written in `L`'s batch once `L` is
/// staged: a land's `C`. With `seal`, `L` is the changeset the seal makes of the one staged,
/// whose own object is never written ([`Repo::land_sealed`]).
fn write_squash_with<O: ObjectStore>(
    repo: &Repo<O>,
    squash: Squash<'_>,
    beside: Vec<Hashed>,
    seal: Option<&mut SealFn<'_>>,
) -> Result<WrittenChangeset, RepoError> {
    let Squash {
        theirs,
        head,
        delta,
        new_blobs,
        lander,
        message,
        metadata,
    } = squash;

    // 1. The merged contents, as blob objects hashed once.
    let contents: BTreeMap<ObjectId, Hashed> = (new_blobs.into_values())
        .map(|bytes| {
            let blob = Hashed::new(ObjectKind::Blob, bytes);
            (blob.id(), blob)
        })
        .collect();

    // 2. L on theirs, the head's author, the lander its committer.
    let draft = Draft {
        onto: Some(theirs.changeset.root),
        changes: delta,
        contents,
        parents: vec![theirs.id],
        author: head.author.clone(),
        committer: lander,
        message: message.unwrap_or_else(|| head.message.clone()),
        metadata,
        allow_empty: false,
    };

    // 3. The merge puts only what theirs lacks, and deletes only what it holds: a delta that
    // changes nothing is the change theirs holds already.
    let written = match seal {
        Some(seal) => repo.write_sealed_changeset(draft, beside, seal),
        None => repo.write_changeset(draft, beside),
    };
    written.map_err(|e| match e {
        RepoError::EmptyChanges => RepoError::NothingToLand(NothingToLandReason::NoChanges),
        other => other,
    })
}
