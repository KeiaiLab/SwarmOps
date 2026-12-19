//! The git export (storage spec §7, umbrella §12): the history behind a store ref written into a
//! branch of a git repository through [`GitSink`], every commit the branch's last export does not
//! reach, parents first; then the branch moved to the export of the ref's head by
//! compare-and-swap, once everything it reaches is durable. Run again, it writes only what is
//! new; it stops on a branch that diverged ([`ExportError::Diverged`]) rather than merge.
//!
//! [`export()`] goes in nine steps, each done before anything of the next is written.
//!
//! 1. The source ref's name is checked, a branch that a work tree has checked out is refused
//!    ([`ExportError::CheckedOut`]), and the source ref's head is read in a committed snapshot
//!    ([`Repo::snapshot_committed`]: taken under the writer lock after the journal's tail check,
//!    so that nothing the export sends off the host can be taken back by a power loss or by a
//!    failed sync's cut).
//! 2. The branch is read, and the head's export oid derived from the store's own objects
//!    ([`ExportOid`](crate::ExportOid)'s value), with every export oid below it, each once: never
//!    read from a memo of the derived store, whose memos are checked against what the objects give
//!    instead (one that disagrees is [`RepoError::DerivedCorrupt`], and nothing is written). With
//!    a memo key ([`ExportRequest::memo_key`]), a memo whose MAC under the key checks is taken,
//!    and the history below it is not read (one whose MAC does not check is refused the same
//!    way). Every export oid the steps after it compare a branch with, name as a commit's parent
//!    or move the branch to is one of these. An object git's collision detection flags has no
//!    oid: [`ExportError::Flagged`] names the first changeset to hold it and its path.
//! 3. A branch at the head's export is up to date: nothing is written, and it does not move.
//! 4. A branch that exists must name the export of the head or of an ancestor of it, over every
//!    parent: the base, found through the external id index (the changeset it names for the
//!    branch's commit, whose export oid is that commit), else along the head's first parents
//!    compared by export oid. Anything else is a divergence, which [`DivergedReason`] says
//!    (found through the index, or along the branch's first 1,000 first parents in the
//!    repository), and nothing is written; a request that forces the move goes on from the base
//!    the divergence found, if any.
//! 5. The commits to write: from the head over every parent, highest generation first, the base
//!    and its ancestors marked out (their exports are what the branch reaches), and so are the
//!    changesets whose exports the request says the repository holds with their history
//!    ([`ExportRequest::held`]: a branch new there stops at its fork, not at the first packed
//!    commit); a commit the repository holds in a pack is trusted, as git trusts it, with
//!    everything it reaches. They come out parents first.
//! 6. For each, parents first: the trees and blobs its root reaches that its first parent's root
//!    does not hold at the same path (a root changeset's all of them), each once, then the commit
//!    itself. An object the repository lacks is written (a commit rendered over its parents'
//!    export oids, its rendering checked against its own: [`ExportError::Bug`] otherwise); a
//!    loose one is read back, and written again if it is damaged (an export cut short leaves
//!    loose objects, and a power loss can empty them); a packed one is trusted, and a tree there
//!    not descended.
//! 7. Every object written or read back loose is made durable ([`GitSink::sync`]).
//! 8. The native commits' oids are recorded in the external id index, each naming its changeset
//!    (W8 holds: the snapshot's changesets are committed); an imported changeset keeps its
//!    import's entry, and one rendered anew under a lossy lineage gets none. An imported
//!    changeset that exports to its own commit and has no entry gets one too: a signed land
//!    ([`crate::sign`]), which no import made, or a changeset that came from another store
//!    without its entry. An entry the index holds for such a commit already is left as it is,
//!    whatever it names: two changesets may hold one commit (the land, and the commit's import
//!    in a store that fetched it through git), and both export to it.
//! 9. The branch moves from what step 2 read to the head's export, by compare-and-swap
//!    ([`GitSink::cas_branch`]): one that another export moved there meanwhile is up to date
//!    too, and any other move is [`DivergedReason::MovedDuringExport`], which leaves the
//!    objects and the entries written: loose objects the branch does not reach, and entries that
//!    are true.
//!
//! A request whose [`target`](ExportRequest::target) is [`GitTarget::Tag`] writes the lightweight
//! tag `refs/tags/<name>` the same way, by [`GitSink::cas_tag`]: step 1 looks for no work tree,
//! and in step 4 a tag at any other commit is [`DivergedReason::TagExists`] unless the request
//! forces it, as `git push` moves no tag.
//!
//! A store tag that carries git's tag object (FORMAT 3, the annotated tags design §2.4) exports
//! as that object: read from the same snapshot as the head, its `object` line checked against
//! the head's export oid (a mismatch is [`RepoError::DerivedCorrupt`] for derivation
//! `tag_object`, and nothing is written), the object written with the commits, and the tag moved
//! to its id. Run again, a tag that names that object is up to date; any other object under the
//! name is [`DivergedReason::TagExists`] unless forced.
//!
//! The export writes no journal frame. Its store-side writes are the derived store's values
//! (export oids, and the memoized git oids of trees and blobs) and the external id entries. Its
//! reads go by the committed snapshot: the head, the changesets' records and objects, the trees
//! and blobs; the ancestry check of step 4 reads the records of the head's ancestors by id
//! (`ancestry.rs`), which no snapshot changes.
//!
//! [`Repo::snapshot_committed`]: swarmops_repo::Repo::snapshot_committed

use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt;
#[cfg(feature = "test-hooks")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "test-hooks")]
use std::time::{Duration, Instant};

use swarmops_core::bytes;
use swarmops_core::{BlobId, Changeset, ChangesetId, EntryTarget, Tree, TreeEntry, TreeId};
use swarmops_repo::{LocalRepo, RepoError, RepoRead, StoreError, StoreFormat, TagKind};
use swarmops_store::{ExternalEntry, FsObjectStore, RefKind, SYSTEM_GIT, TailRepair};

use crate::export_oid::{ExportOids, OnMemo};
use crate::{
    BranchUpdate, ExportReader, ExportedOid, GIT_OID, GitOid, GitSink, MemoKey, ObjectFormat,
    OidCache, RawCommit, RawKind, RawTag, SinkError, Stored, Unsupported,
};
use crate::{ancestry, export_oid, native, oid, render};

/// The nanoseconds each of the nine steps took in this process, by any export (test hooks).
#[cfg(feature = "test-hooks")]
static STEP_NANOS: [AtomicU64; STEPS] = [const { AtomicU64::new(0) }; STEPS];

/// How many steps [`export()`] goes in: the module documentation's nine.
#[cfg(feature = "test-hooks")]
const STEPS: usize = 9;

/// How long each of [`export()`]'s nine steps took in this process, by any export, in the
/// module documentation's order: a test compares two readings around the export it times. Step 1
/// is [`export_in`]'s checks alone, as the caller took its snapshot. A step an export ended in
/// with an error is not counted. The test hooks alone keep the clock.
#[cfg(feature = "test-hooks")]
pub fn step_times() -> [Duration; STEPS] {
    std::array::from_fn(|i| Duration::from_nanos(STEP_NANOS[i].load(Ordering::Relaxed)))
}

/// How many kinds of work [`work_counts`] counts.
#[cfg(feature = "test-hooks")]
const WORKS: usize = 3;

/// The work every export did in this process (test hooks), in [`work_counts`]'s order.
#[cfg(feature = "test-hooks")]
static WORK: [AtomicU64; WORKS] = [const { AtomicU64::new(0) }; WORKS];

/// What the export counts of its own work (test hooks).
#[derive(Clone, Copy)]
enum Work {
    /// An export run: [`export()`] or [`export_in`] past its checks.
    Export,
    /// A changeset's export oid asked for ([`Run::export_of`]).
    ExportOf,
    /// A changeset's record and object read into a run ([`Run::load`]).
    Node,
}

/// Adds one to `work` (test hooks); nothing without them.
fn count(work: Work) {
    #[cfg(feature = "test-hooks")]
    WORK[work as usize].fetch_add(1, Ordering::Relaxed);
    #[cfg(not(feature = "test-hooks"))]
    let _ = work;
}

/// The work every export did in this process, by any export: runs, export oids asked for, and
/// changesets loaded, in that order. A test compares two readings around the work it counts:
/// counts, not times. The test hooks alone keep them.
#[cfg(feature = "test-hooks")]
pub fn work_counts() -> [u64; WORKS] {
    std::array::from_fn(|i| WORK[i].load(Ordering::Relaxed))
}

/// The steps of the module documentation, as the step clock counts them.
#[derive(Clone, Copy)]
enum Step {
    Check,
    Derive,
    UpToDate,
    Base,
    Commits,
    Write,
    Sync,
    Record,
    Move,
}

/// The step clock: each lap adds the time since the last to its step (test hooks); nothing
/// without them.
struct Clock {
    #[cfg(feature = "test-hooks")]
    last: Instant,
}

impl Clock {
    fn start() -> Clock {
        Clock {
            #[cfg(feature = "test-hooks")]
            last: Instant::now(),
        }
    }

    /// Ends `step`: its time since the last lap is counted.
    fn lap(&mut self, step: Step) {
        #[cfg(feature = "test-hooks")]
        {
            let now = Instant::now();
            let nanos = u64::try_from((now - self.last).as_nanos()).unwrap_or(u64::MAX);
            STEP_NANOS[step as usize].fetch_add(nanos, Ordering::Relaxed);
            self.last = now;
        }
        #[cfg(not(feature = "test-hooks"))]
        let _ = (self, step);
    }
}

/// How many first parents of the branch's commit step 4 reads in the repository, looking for the
/// export of the head or of an ancestor of it, before it says the branch moved.
const BRANCH_WALK: usize = 1_000;

/// What to export, and into which branch or tag ([`export()`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportRequest {
    /// The store ref whose history is exported, any name the store's format takes but a
    /// remote-tracking one (`main`, `release/<x>`, and in FORMAT 2 a branch `<path>` or a tag
    /// `tags/<path>`): its head is the commit the branch or tag ends at.
    pub source_ref: String,
    /// The git branch or tag written, by its short name (`refs/heads/<branch>`,
    /// `refs/tags/<branch>` as [`target`](ExportRequest::target) says), created if it does not
    /// exist.
    pub branch: String,
    /// Whether [`branch`](ExportRequest::branch) names a branch or a lightweight tag.
    pub target: GitTarget,
    /// Whether a branch that diverged moves all the same, by compare-and-swap against the commit
    /// the export read, so that a branch another writer moves meanwhile still stops it. It never
    /// moves a branch a work tree has checked out.
    pub force: bool,
    /// The key that authenticates the export oid memos ([`MemoKey`]): with one, a memo whose MAC
    /// checks stops the export's walk of the history below it, and every value derived is
    /// memoized under it; without, every export oid is derived from the history below it.
    pub memo_key: Option<MemoKey>,
    /// Commits the repository holds with their whole history, each named by a ref of it (its
    /// `main`, say): step 5 leaves out the changeset each is the export of, with its ancestors,
    /// as it leaves out the base's, so that a branch new to the repository writes what its
    /// history adds, and never walks every commit the repository holds loose. One the external id
    /// index names as the export of no changeset the snapshot holds is passed over.
    pub held: Vec<GitOid>,
}

impl ExportRequest {
    /// A request to export `source_ref` into the branch `branch`, without `force`, with no memo
    /// key.
    pub fn new(source_ref: &str, branch: &str) -> ExportRequest {
        ExportRequest {
            source_ref: source_ref.to_owned(),
            branch: branch.to_owned(),
            target: GitTarget::Branch,
            force: false,
            memo_key: None,
            held: Vec::new(),
        }
    }

    /// A request to export `source_ref` into the lightweight tag `refs/tags/<tag>`, without
    /// `force`, with no memo key: `ExportRequest::tag("tags/v1", "v1")`.
    pub fn tag(source_ref: &str, tag: &str) -> ExportRequest {
        ExportRequest {
            target: GitTarget::Tag,
            ..ExportRequest::new(source_ref, tag)
        }
    }
}

/// What an [`ExportRequest`] writes in git.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GitTarget {
    /// A branch, `refs/heads/<name>`: moved forward by later exports.
    #[default]
    Branch,
    /// A lightweight tag, `refs/tags/<name>`, naming the commit: created, and moved only by a
    /// forced export ([`DivergedReason::TagExists`] otherwise).
    Tag,
}

/// What an export did ([`export()`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportReport {
    /// The changeset the source ref named in the committed snapshot the export read: the head.
    pub head: ChangesetId,
    /// The commit the head exports to ([`ExportOid`](crate::ExportOid)), which the branch names
    /// now.
    pub head_oid: GitOid,
    /// The tag object the tag names now, when the source is a store tag that carries one (the
    /// annotated tags design §2.4): git's own bytes, under their own id. `None` for a branch and
    /// a lightweight tag, which name [`ExportReport::head_oid`].
    pub tag_oid: Option<GitOid>,
    /// The branch, by its short name.
    pub branch: String,
    /// The commit the branch named when the export read it; `None` when there was no such
    /// branch, and the export created it.
    pub old: Option<GitOid>,
    /// The changeset whose export the branch named, which the export went on from: the head or
    /// an ancestor of it, whose history the branch reaches already. With `force`, the changeset a
    /// divergence found the branch at the export of, if any. `None` for a branch the export
    /// created, and for one forced from a commit that is no export of the store's.
    pub base: Option<ChangesetId>,
    /// Whether this export moved the branch, or created it; `false` when the branch named the
    /// head's export already, after an earlier export or a concurrent one.
    pub branch_moved: bool,
    /// How many commits it wrote.
    pub commits_written: u64,
    /// How many objects it wrote, commits, trees and blobs, damaged loose ones written again
    /// among them.
    pub objects_written: u64,
    /// How many loose objects the repository held already that it read back before it trusted
    /// them: what an export cut short left, and what a power loss may have emptied. A damaged one
    /// among them is written again, and counted in [`ExportReport::objects_written`] too.
    pub objects_checked: u64,
    /// How many of the commits it wrote or read back were imported from git and export to
    /// another commit than their own: a commit imported with a loss (`git.lossy`), and every
    /// commit above it, whose parent has another oid now. Their signature headers no longer
    /// verify, and a warning says how many they are.
    pub rewritten: u64,
    /// What the journal's tail check under the writer lock repaired before the snapshot was
    /// taken ([`swarmops_repo::Repo::snapshot_committed`]).
    pub recovered: TailRepair,
    /// What did not stop the export, one line each: commits rewritten, a damaged loose object
    /// written again, an external id entry that was no use, a forced divergence.
    pub warnings: Vec<String>,
}

impl ExportReport {
    /// A report of every field, in their order.
    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per field: a report has no field to default"
    )]
    pub fn new(
        head: ChangesetId,
        head_oid: GitOid,
        branch: String,
        old: Option<GitOid>,
        base: Option<ChangesetId>,
        branch_moved: bool,
        commits_written: u64,
        objects_written: u64,
        objects_checked: u64,
        rewritten: u64,
        recovered: TailRepair,
        warnings: Vec<String>,
    ) -> ExportReport {
        ExportReport {
            head,
            head_oid,
            tag_oid: None,
            branch,
            old,
            base,
            branch_moved,
            commits_written,
            objects_written,
            objects_checked,
            rewritten,
            recovered,
            warnings,
        }
    }
}

/// Why an export failed. Nothing is written but where a variant says otherwise.
#[derive(Debug)]
#[non_exhaustive]
pub enum ExportError {
    /// The source ref does not exist. Nothing was read but the ref.
    SourceRef(String),
    /// The source ref's name is no ref name the store takes, or a remote-tracking one, which is
    /// no history of the store's own. A name only a later format takes is
    /// [`ExportError::Repo`] ([`StoreError::FormatRequired`]). Nothing was read.
    RefName(String),
    /// The branch is checked out in the repository's work tree: moving it would leave the work
    /// tree behind its `HEAD`, which `git push` refuses by default (`receive.denyCurrentBranch`).
    /// Refused before the store or the branch is read, `force` or not.
    CheckedOut {
        /// The branch.
        branch: String,
    },
    /// The branch names no export of the source's head or of an ancestor of it: [`reason`]
    /// says what happened. Nothing was written, unless the branch moved during the export
    /// ([`DivergedReason::MovedDuringExport`]).
    ///
    /// [`reason`]: ExportError::Diverged::reason
    Diverged {
        /// The branch.
        branch: String,
        /// The commit the branch names: the one the export read, or for
        /// [`DivergedReason::MovedDuringExport`] the one the compare-and-swap found
        /// ([`GitOid::NULL`] if it found no branch).
        git_head: GitOid,
        /// The source ref's head.
        head: ChangesetId,
        /// Why the branch is no export the source's head goes on from.
        reason: DivergedReason,
    },
    /// The repository could not be read or written: its objects, its branch, its lock. Objects
    /// written before the failure stay, loose, and the branch is as it was.
    Sink(SinkError),
    /// The store failed: its snapshot, an object, a derived value, the external id index.
    /// Objects written before the failure stay, loose, and the branch is as it was.
    Repo(RepoError),
    /// An object of the source's history whose bytes git's collision detection flags as a SHA-1
    /// collision attack: git refuses to read such an object, so no history that holds it can be
    /// exported. Found in step 2, before anything is written.
    Flagged {
        /// The changeset whose tree or commit is the first, parents first, to hold it.
        changeset: ChangesetId,
        /// The object's kind: a blob, a tree, or the changeset's commit itself.
        kind: RawKind,
        /// Its path in the changeset's tree, a file's or a directory's (empty for the root);
        /// `None` for the commit.
        path: Option<Vec<u8>>,
    },
    /// What can only be a bug: a commit whose rendering does not hash to its export oid, an
    /// object the repository wrote under another oid, an external id entry naming another
    /// changeset for a commit the export wrote, a variant of another crate's enum newer than this
    /// build. Nothing more is written, and the branch is not moved.
    Bug {
        /// What was found.
        reason: String,
    },
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceRef(field0) => write!(f, "the store has no ref {field0}"),
            Self::RefName(field0) => write!(
                f,
                "invalid source ref name {field0:?}: not a ref of the store's own"
            ),
            Self::CheckedOut { branch } => write!(
                f,
                "the branch {branch} is checked out in the repository's work tree, which an export does \
                 not move"
            ),
            Self::Diverged {
                branch,
                git_head,
                head,
                reason,
            } => write!(
                f,
                "the branch {branch} has diverged from {head} ({}): it names {git_head}",
                reason.as_str()
            ),
            Self::Sink(field0) => fmt::Display::fmt(field0, f),
            Self::Repo(field0) => fmt::Display::fmt(field0, f),
            Self::Flagged {
                changeset,
                kind,
                path,
            } => write!(
                f,
                "git's collision detection flags the {kind}{} of changeset {changeset} as a SHA-1 \
                 collision attack, an object git refuses to read",
                place(path.as_deref())
            ),
            Self::Bug { reason } => write!(f, "an export bug: {reason}; the branch was not moved"),
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sink(source) => std::error::Error::source(source),
            Self::Repo(source) => std::error::Error::source(source),
            _ => None,
        }
    }
}

impl From<SinkError> for ExportError {
    fn from(source: SinkError) -> Self {
        Self::Sink(source)
    }
}

impl From<RepoError> for ExportError {
    fn from(source: RepoError) -> Self {
        Self::Repo(source)
    }
}

/// Where [`ExportError::Flagged`]'s object is, for its message: `" at <path>"`, `" at the root"`,
/// or nothing for a commit.
fn place(path: Option<&[u8]>) -> String {
    match path {
        None => String::new(),
        Some([]) => " at the root".to_owned(),
        Some(path) => format!(" at {}", String::from_utf8_lossy(path)),
    }
}

/// The [`ExportError::Bug`] of a `match` on enum `ty` of another crate that found a variant
/// newer than this build.
fn unknown_variant(ty: &str) -> ExportError {
    ExportError::Bug {
        reason: format!("{ty}: {}", crate::UNKNOWN_VARIANT),
    }
}

/// Why a branch is no export the source's head goes on from ([`ExportError::Diverged`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DivergedReason {
    /// Commits were made in git on top of the export of the head itself: `git import` brings them
    /// into the store, and the export after it goes on.
    BranchAhead {
        /// The changeset the branch's history holds the export of: the head.
        exported: ChangesetId,
    },
    /// Commits were made in git on top of the export of an older ancestor of the head, which the
    /// store moved past meanwhile: two writers, and the export merges nothing.
    BothMoved {
        /// The changeset the branch's history holds the export of.
        exported: ChangesetId,
    },
    /// The branch names a commit that is no export of the head's history, and that has none
    /// among its first 1,000 first parents.
    BranchMoved,
    /// The branch names the export of a changeset that is neither the head nor an ancestor of
    /// it: the source ref moved back (an `undo`, a `ref set` backwards) or elsewhere.
    SourceMovedBack {
        /// The changeset the branch names the export of.
        exported: ChangesetId,
    },
    /// The branch names the commit a changeset was imported from, which that changeset no longer
    /// exports to: it was imported with a loss (`git.lossy`), or above one, and exports as a new
    /// commit, which no branch built on the original can take.
    LossyHistory {
        /// The changeset imported from the branch's commit.
        changeset: ChangesetId,
    },
    /// The branch moved while the export ran: the compare-and-swap found it elsewhere. The
    /// objects and the external id entries written stay: loose objects the branch does not reach,
    /// and entries that are true.
    MovedDuringExport {
        /// What the branch names: `None` when it no longer exists.
        actual: Option<GitOid>,
    },
    /// The tag ([`GitTarget::Tag`]) names another commit: a tag is not moved, as `git push`
    /// does not move one, unless the request forces it.
    TagExists,
}

impl DivergedReason {
    /// The reason's name, as `E_GIT_EXPORT_DIVERGED`'s `details.reason` gives it: `branch_ahead`,
    /// `both_moved`, `branch_moved`, `source_moved_back`, `lossy_history`,
    /// `moved_during_export` or `tag_exists`.
    pub fn as_str(&self) -> &'static str {
        match self {
            DivergedReason::BranchAhead { .. } => "branch_ahead",
            DivergedReason::BothMoved { .. } => "both_moved",
            DivergedReason::BranchMoved => "branch_moved",
            DivergedReason::SourceMovedBack { .. } => "source_moved_back",
            DivergedReason::LossyHistory { .. } => "lossy_history",
            DivergedReason::MovedDuringExport { .. } => "moved_during_export",
            DivergedReason::TagExists => "tag_exists",
        }
    }
}

/// Exports the history behind `req.source_ref` in `repo` into the branch `req.branch` of the
/// repository `sink` writes, and moves the branch to the export of the ref's head: see [the
/// module documentation](self) for the steps and their errors. The export derives the export oids
/// it needs itself, from the store's objects ([`ExportOid`](crate::ExportOid)'s values), whether
/// or not `repo` has [`ExportOid`](crate::ExportOid) registered ([`crate::register`]).
pub fn export(
    repo: &LocalRepo,
    sink: &mut dyn GitSink,
    req: &ExportRequest,
) -> Result<ExportReport, ExportError> {
    let mut clock = Clock::start();
    check_request(repo, sink, req)?;
    let (read, recovered) = repo.snapshot_committed()?;
    clock.lap(Step::Check);
    export_on(repo, &read, recovered, sink, req, clock)
}

/// [`export()`]'s steps 2 to 9 on `read`, a committed snapshot the caller took
/// ([`Repo::snapshot_committed`]), whose tail repair is `recovered`: step 1's checks run as in
/// [`export()`], and the head is read in `read`. A caller exporting several refs of one snapshot
/// (`serve`'s refresh, the M17 design §4.2) waits for the writer lock once, not once a ref.
///
/// [`Repo::snapshot_committed`]: swarmops_repo::Repo::snapshot_committed
pub fn export_in(
    repo: &LocalRepo,
    read: &RepoRead<'_, FsObjectStore>,
    recovered: TailRepair,
    sink: &mut dyn GitSink,
    req: &ExportRequest,
) -> Result<ExportReport, ExportError> {
    let mut clock = Clock::start();
    check_request(repo, sink, req)?;
    clock.lap(Step::Check);
    export_on(repo, read, recovered, sink, req, clock)
}

/// Step 1's checks: the source ref's name, the sink's object format, and a branch a work tree
/// has checked out.
fn check_request(
    repo: &LocalRepo,
    sink: &dyn GitSink,
    req: &ExportRequest,
) -> Result<(), ExportError> {
    match check_store_ref(repo, &req.source_ref) {
        Err(RepoError::RefName(name)) => return Err(ExportError::RefName(name)),
        checked => checked?,
    }
    let format = sink.object_format();
    if format != ObjectFormat::Sha1 {
        let format = Unsupported::ObjectFormat(format.as_str().to_owned());
        return Err(SinkError::Unsupported(format).into());
    }
    let is_branch = req.target == GitTarget::Branch;
    if is_branch && sink.checked_out()?.as_deref() == Some(req.branch.as_str()) {
        return Err(ExportError::CheckedOut {
            branch: req.branch.clone(),
        });
    }
    Ok(())
}

/// Steps 2 to 9 on `read`, checked by [`check_request`]: the one body of [`export()`] and
/// [`export_in`], timed by `clock`.
fn export_on(
    repo: &LocalRepo,
    read: &RepoRead<'_, FsObjectStore>,
    recovered: TailRepair,
    sink: &mut dyn GitSink,
    req: &ExportRequest,
    mut clock: Clock,
) -> Result<ExportReport, ExportError> {
    let Some(state) = read.get_ref(&req.source_ref)? else {
        return Err(ExportError::SourceRef(req.source_ref.clone()));
    };
    let head = state.target;
    let old = target_at(sink, req)?;
    count(Work::Export);
    let mut run = Run::new(repo, read, sink, (head, req.memo_key.as_ref()));
    let head_oid = run.head_oid(head)?;
    let object = tag_object(repo, read, req, (head, head_oid))?;
    let tag_oid = object.as_ref().map(|object| object.oid);
    // What the branch or tag names once exported: the tag object, else the head's commit.
    let wanted = tag_oid.unwrap_or(head_oid);
    clock.lap(Step::Derive);
    let mut report = ExportReport {
        head,
        head_oid,
        tag_oid,
        branch: req.branch.clone(),
        old,
        base: None,
        branch_moved: false,
        commits_written: 0,
        objects_written: 0,
        objects_checked: 0,
        rewritten: 0,
        recovered,
        warnings: Vec::new(),
    };
    let up_to_date = old == Some(wanted);
    clock.lap(Step::UpToDate);
    if up_to_date {
        report.base = Some(head);
        return Ok(report);
    }

    if let Some(branch) = old {
        report.base = match run.base(branch)?.for_target(req.target) {
            Found::Base(base) => Some(base),
            Found::Diverged { reason, base } if req.force => {
                run.warnings.push(format!(
                    "the {} {} had diverged ({}), and the export moved it all the same",
                    target_word(req.target),
                    req.branch,
                    reason.as_str()
                ));
                base
            }
            Found::Diverged { reason, .. } => {
                return Err(ExportError::Diverged {
                    branch: req.branch.clone(),
                    git_head: branch,
                    head,
                    reason,
                });
            }
        };
    }
    clock.lap(Step::Base);
    let kept_out = run.held(&req.held)?;
    let commits = run.commits(report.base, &kept_out)?;
    clock.lap(Step::Commits);
    run.write(&commits)?;
    run.tag(object.as_ref())?;
    clock.lap(Step::Write);
    if !run.pending.is_empty() {
        let pending = std::mem::take(&mut run.pending);
        run.sink.sync(&pending)?;
    }
    clock.lap(Step::Sync);
    run.record(&commits)?;
    let rewritten = (commits.iter())
        .filter(|commit| run.nodes[&commit.id].imported && !commit.exported.kept)
        .count();
    report.rewritten = bytes::to_u64(rewritten);
    if report.rewritten > 0 {
        run.warnings.push(format!(
            "{} of the commits exported were imported from git and export to new commits: a \
             history imported with a loss renders anew, with every commit above it, and their \
             signature headers no longer verify",
            report.rewritten
        ));
    }
    clock.lap(Step::Record);
    report.branch_moved = match move_target(run.sink, req, old, wanted)? {
        BranchUpdate::Applied => true,
        // Another export of the same head moved it first.
        BranchUpdate::Mismatch { actual } if actual == Some(wanted) => false,
        BranchUpdate::Mismatch { actual } => {
            return Err(ExportError::Diverged {
                branch: req.branch.clone(),
                git_head: actual.unwrap_or(GitOid::NULL),
                head,
                reason: DivergedReason::MovedDuringExport { actual },
            });
        }
    };
    clock.lap(Step::Move);
    report.commits_written = run.commits_written;
    report.objects_written = run.objects_written;
    report.objects_checked = run.objects_checked;
    report.warnings = run.warnings;
    Ok(report)
}

/// git's tag object a store tag carries, as the export writes it: its bytes and its id.
struct TagObject {
    oid: GitOid,
    bytes: Vec<u8>,
}

/// The tag object the source tag of `req` carries in `read`, when `req` writes a tag of a
/// FORMAT 3 store; `None` for a lightweight tag and every other request. Its `object` line must
/// name `head_oid`, the commit the tag's target `head` exports to, and its `type` a commit:
/// otherwise [`RepoError::DerivedCorrupt`] for derivation `tag_object`, which `verify --deep`
/// names, before anything is written.
fn tag_object(
    repo: &LocalRepo,
    read: &RepoRead<'_, FsObjectStore>,
    req: &ExportRequest,
    (head, head_oid): (ChangesetId, GitOid),
) -> Result<Option<TagObject>, ExportError> {
    // 1. Only a tag of a store that holds tag objects carries one.
    let is_tag = swarmops_store::ref_kind(&req.source_ref) == Some(RefKind::Tag);
    if req.target != GitTarget::Tag || !is_tag || repo.format() != StoreFormat::V3 {
        return Ok(None);
    }
    let Some(tag) = read.tag(&req.source_ref)? else {
        return Ok(None);
    };
    let blob = match tag.kind {
        TagKind::Annotated { blob } => blob,
        TagKind::Lightweight => return Ok(None),
        _ => return Err(unknown_variant("TagKind")),
    };

    // 2. Its head must name the commit the target exports to: no other could be written back.
    let bytes = read.blob(blob)?;
    let why = match RawTag::parse(&bytes) {
        Err(error) => Some(format!("the tag object is malformed: {error}")),
        Ok(parsed) if parsed.kind() != RawKind::Commit => {
            Some(format!("the tag object names a {}", parsed.kind()))
        }
        Ok(parsed) if parsed.object() != head_oid => Some(format!(
            "the tag object names commit {}, and its target exports to {head_oid}",
            parsed.object()
        )),
        Ok(_) => None,
    };
    if let Some(why) = why {
        return Err(RepoError::DerivedCorrupt {
            name: TAG_DERIVATION.to_owned(),
            changeset: head,
            why,
        }
        .into());
    }
    let oid = oid::git_hash(RawKind::Tag, &bytes);
    Ok(Some(TagObject { oid, bytes }))
}

/// The derivation a tag object that names another commit than its target's export is reported
/// against (`details.derivation`).
const TAG_DERIVATION: &str = "tag_object";

/// The commit changeset `id` exports to, derived from `read`'s objects as [`export()`] derives
/// its head's (the memos under `key` taken, every other memo checked): the one derivation the
/// export and the tag intake compare a tag's `object` line with.
pub(crate) fn derived_oid(
    repo: &LocalRepo,
    read: &RepoRead<'_, FsObjectStore>,
    key: Option<&MemoKey>,
    id: ChangesetId,
) -> Result<GitOid, RepoError> {
    let on_memo = key.map_or(OnMemo::Check, |key| OnMemo::Trusted(key.clone()));
    let reader = ExportReader {
        read,
        store: repo.derived_store(),
    };
    let exported = ExportOids::new(on_memo).of(read, &reader, &OidCache::new(), id)?;
    Ok(exported.git_oid())
}

/// Refuses `name` as a store ref an export reads or an import moves: [`RepoError::RefName`] for a
/// name no format takes, and for a remote-tracking one (`remote/<r>/<path>`, what a fetch last saw
/// of a remote, no history of the store's own); [`StoreError::FormatRequired`] for one only a
/// later format than `repo`'s takes (`feature/x` in a FORMAT 1 store).
pub(crate) fn check_store_ref(repo: &LocalRepo, name: &str) -> Result<(), RepoError> {
    if swarmops_store::ref_kind(name) == Some(RefKind::RemoteTracking) {
        return Err(RepoError::RefName(name.to_owned()));
    }
    repo.check_ref_name(name)
}

/// What the branch or the tag `req` writes names now; `None` when there is none.
fn target_at(sink: &dyn GitSink, req: &ExportRequest) -> Result<Option<GitOid>, SinkError> {
    match req.target {
        GitTarget::Tag => sink.tag(&req.branch),
        _ => sink.branch(&req.branch),
    }
}

/// Moves the branch or the tag `req` writes from `old` to `new` ([`GitSink::cas_branch`],
/// [`GitSink::cas_tag`]).
fn move_target(
    sink: &mut dyn GitSink,
    req: &ExportRequest,
    old: Option<GitOid>,
    new: GitOid,
) -> Result<BranchUpdate, SinkError> {
    match req.target {
        GitTarget::Tag => sink.cas_tag(&req.branch, old, new),
        _ => sink.cas_branch(&req.branch, old, new),
    }
}

/// `target`, as a warning names it: `branch` or `tag`.
fn target_word(target: GitTarget) -> &'static str {
    match target {
        GitTarget::Tag => "tag",
        _ => "branch",
    }
}

/// What step 4 of [the module documentation](self) found.
enum Found {
    /// The changeset whose export the branch names: the head or an ancestor of it.
    Base(ChangesetId),
    /// A divergence, and the base a forced export goes on from: the changeset it found the
    /// branch's history at the export of, if any.
    Diverged {
        reason: DivergedReason,
        base: Option<ChangesetId>,
    },
}

/// What the export keeps of a changeset its walks meet: its record and the fields of its object
/// that the steps read.
struct Node {
    /// 1 + the largest parent generation; 1 for a root.
    generation: u64,
    /// Its parents, in their order.
    parents: Vec<ChangesetId>,
    /// Its root.
    root: TreeId,
    /// Whether it was imported from git: it has [`GIT_OID`] metadata.
    imported: bool,
}

/// A commit of step 5: one the repository does not hold in a pack.
struct Commit {
    /// Its changeset.
    id: ChangesetId,
    /// Its export oid.
    exported: ExportedOid,
    /// How the repository held it when the walk met it: [`Stored::Absent`] or [`Stored::Loose`].
    stored: Stored,
}

/// Whether the walk of step 5 writes a changeset's commit (in), or leaves it out, with every
/// ancestor of it: the base's history.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    In,
    Out,
}

impl Found {
    /// What step 4 found for a `target`: a tag at another commit, an ancestor's export or not, is
    /// [`DivergedReason::TagExists`], since a tag is not moved unless forced.
    fn for_target(self, target: GitTarget) -> Found {
        match (target, self) {
            (GitTarget::Tag, Found::Base(base)) => Found::Diverged {
                reason: DivergedReason::TagExists,
                base: Some(base),
            },
            (GitTarget::Tag, Found::Diverged { base, .. }) => Found::Diverged {
                reason: DivergedReason::TagExists,
                base,
            },
            (_, found) => found,
        }
    }
}

/// An export as it runs, from step 4 on.
struct Run<'a, 'r> {
    repo: &'a LocalRepo,
    read: &'a RepoRead<'r, FsObjectStore>,
    sink: &'a mut dyn GitSink,
    head: ChangesetId,
    /// The changesets the walks met, by id.
    nodes: HashMap<ChangesetId, Node>,
    /// The objects this run wrote, read back or found packed: each is handled once.
    seen: HashSet<GitOid>,
    /// The objects written or read back loose, in that order: what step 7 makes durable.
    pending: Vec<GitOid>,
    /// The real git oid of every object this run has read, each computed from the store's own
    /// bytes once ([`OidCache`]): what the export binds its reuse, its writes and the trees it
    /// renders to, never a memo of the derived store a store file could have placed.
    cache: OidCache,
    /// The changeset the export is writing, for the error a wrong memo raises.
    current: ChangesetId,
    /// The key the memos the export trusts are made under, if any.
    key: Option<&'a MemoKey>,
    /// The export oid of every changeset the run has needed, re-derived from the store's own
    /// objects with the history below it, its memo checked ([`Run::export_of`]).
    exports: ExportOids,
    commits_written: u64,
    objects_written: u64,
    objects_checked: u64,
    warnings: Vec<String>,
}

impl<'a, 'r> Run<'a, 'r> {
    fn new(
        repo: &'a LocalRepo,
        read: &'a RepoRead<'r, FsObjectStore>,
        sink: &'a mut dyn GitSink,
        (head, key): (ChangesetId, Option<&'a MemoKey>),
    ) -> Run<'a, 'r> {
        let on_memo = key.map_or(OnMemo::Check, |key| OnMemo::Trusted(key.clone()));
        Run {
            repo,
            read,
            sink,
            head,
            nodes: HashMap::new(),
            seen: HashSet::new(),
            pending: Vec::new(),
            cache: OidCache::new(),
            current: head,
            key,
            exports: ExportOids::new(on_memo),
            commits_written: 0,
            objects_written: 0,
            objects_checked: 0,
            warnings: Vec::new(),
        }
    }

    /// The snapshot's trees and blobs, with the derived store their git oids are memoized in.
    fn reader(&self) -> ExportReader<'_, FsObjectStore> {
        ExportReader {
            read: self.read,
            store: self.repo.derived_store(),
        }
    }

    /// The real git oid of tree `tree`, from the store's own bytes, the memo checked against it
    /// ([`real_tree_oid`]): what the export reuses, writes or renders for the tree, never a memo
    /// alone, but for one the run's memo key authenticates. Cached for the run.
    ///
    /// [`real_tree_oid`]: export_oid::real_tree_oid
    fn tree_git_oid(&self, tree: TreeId) -> Result<GitOid, ExportError> {
        Ok(export_oid::keyed_tree_oid(
            &self.reader(),
            &self.cache,
            (self.current, self.key),
            tree,
        )?)
    }

    /// The real git oid of blob `blob`, from the store's own bytes, the memo checked against it
    /// ([`real_blob_oid`]), or one the run's memo key authenticates. Cached for the run.
    ///
    /// [`real_blob_oid`]: export_oid::real_blob_oid
    fn blob_git_oid(&self, blob: BlobId) -> Result<GitOid, ExportError> {
        Ok(export_oid::keyed_blob_oid(
            &self.reader(),
            &self.cache,
            (self.current, self.key),
            blob,
        )?)
    }

    /// Changeset `id`'s export oid, derived from the store's own objects over the export oids of
    /// its parents, derived the same way down to the roots, each once for the run
    /// ([`ExportOids`]): never a memo, so that no store file someone placed decides a commit's
    /// parent, the base the branch is found at, or where the branch moves. The memos met on the
    /// way, `git_oid` and the trees' and blobs', are checked against what the objects give: one
    /// that disagrees is [`RepoError::DerivedCorrupt`], which `verify --deep` names, and one that
    /// is not there is written.
    fn export_of(&mut self, id: ChangesetId) -> Result<ExportedOid, ExportError> {
        count(Work::ExportOf);
        let reader = ExportReader {
            read: self.read,
            store: self.repo.derived_store(),
        };
        Ok(self.exports.of(self.read, &reader, &self.cache, id)?)
    }

    /// Step 2: `head`'s export oid; a failure from content git flags is [`ExportError::Flagged`].
    fn head_oid(&mut self, head: ChangesetId) -> Result<GitOid, ExportError> {
        match self.export_of(head) {
            Ok(exported) => Ok(exported.git_oid()),
            Err(e) => Err(self.flagged_or(head, e)),
        }
    }

    /// Step 2's failure `e` as [`ExportError::Flagged`] when it is an object of `head`'s history
    /// that git's collision detection flags; `e` as it is otherwise, or when the search fails.
    fn flagged_or(&mut self, head: ChangesetId, e: ExportError) -> ExportError {
        if !matches!(e, ExportError::Repo(RepoError::Derived { .. })) {
            return e;
        }
        match self.find_flagged(head) {
            Ok(Some(flagged)) => flagged,
            Ok(None) | Err(_) => e,
        }
    }

    /// The first changeset of `head`'s history, parents first, whose export oid fails, and the
    /// object of it git's collision detection flags, if that is why ([`Run::flagged_in`]).
    fn find_flagged(&mut self, head: ChangesetId) -> Result<Option<ExportError>, ExportError> {
        // 1. Every changeset of the history, oldest generation first: parents before children.
        let mut history = Vec::new();
        let mut met = HashSet::from([head]);
        let mut pending = vec![head];
        while let Some(id) = pending.pop() {
            let node = self.node(id)?;
            history.push((node.generation, id));
            for &parent in &node.parents.clone() {
                if met.insert(parent) {
                    pending.push(parent);
                }
            }
        }
        history.sort_unstable();

        // 2. The first whose export oid fails: its parents' do not, so the cause is its own.
        for (_, id) in history {
            if self.export_of(id).is_err() {
                return self.flagged_in(id);
            }
        }
        Ok(None)
    }

    /// The object of changeset `id`, whose parents' export oids hold, that git's collision
    /// detection flags: a file or a directory of its tree, by path, else its commit.
    fn flagged_in(&mut self, id: ChangesetId) -> Result<Option<ExportError>, ExportError> {
        self.current = id;
        let node = self.node(id)?;
        let (root, parents) = (node.root, node.parents.clone());
        let flagged = |kind, path| ExportError::Flagged {
            changeset: id,
            kind,
            path,
        };
        if self.tree_git_oid(root).is_err() {
            let found = self.flagged_below(root)?;
            return Ok(found.map(|(kind, path)| flagged(kind, Some(path))));
        }

        // The tree holds: the commit, rendered as the export oid's derivation renders it.
        let mut oids = Vec::with_capacity(parents.len());
        for parent in parents {
            oids.push(self.export_of(parent)?.git_oid());
        }
        let tree = self.tree_git_oid(root)?;
        let stored =
            (self.read.changeset(id)?).ok_or_else(|| RepoError::NotFound(id.to_string()))?;
        let bytes = native::render_commit(id, &stored.changeset, &oids, tree);
        let commit = oid::checked_hash(RawKind::Commit, &bytes);
        Ok(commit.is_none().then(|| flagged(RawKind::Commit, None)))
    }

    /// The object below tree `root`, whose oid fails, that git's collision detection flags, and
    /// its path: a file whose oid fails, else the first directory whose oid fails, descended,
    /// else the tree itself. `None` when what failed is not flagged.
    fn flagged_below(&self, root: TreeId) -> Result<Option<(RawKind, Vec<u8>)>, ExportError> {
        let (mut tree_id, mut path) = (root, Vec::new());
        loop {
            let tree = self.read.tree(tree_id)?;
            let mut failing = None;
            for entry in tree.entries() {
                let mut at = path.clone();
                if !at.is_empty() {
                    at.push(b'/');
                }
                at.extend_from_slice(entry.name.as_bytes());
                match entry.target {
                    EntryTarget::Leaf(_, blob) => {
                        if self.blob_git_oid(blob).is_ok() {
                            continue;
                        }
                        let bytes = self.read.blob(blob)?;
                        if oid::checked_hash(RawKind::Blob, &bytes).is_none() {
                            return Ok(Some((RawKind::Blob, at)));
                        }
                    }
                    EntryTarget::Dir(dir) => {
                        if failing.is_none() && self.tree_git_oid(dir).is_err() {
                            failing = Some((dir, at));
                        }
                    }
                    _ => return Err(unknown_variant("EntryTarget")),
                }
            }

            // No file is flagged here: down the failing directory, else this tree's own bytes.
            if let Some((dir, at)) = failing {
                (tree_id, path) = (dir, at);
                continue;
            }
            let bytes = self.rendered_tree(&tree)?;
            let flagged = oid::checked_hash(RawKind::Tree, &bytes).is_none();
            return Ok(flagged.then_some((RawKind::Tree, path)));
        }
    }

    /// Reads changeset `id`'s record and object into [`Run::nodes`], once; `false` when the
    /// snapshot does not hold it.
    fn load(&mut self, id: ChangesetId) -> Result<bool, ExportError> {
        if self.nodes.contains_key(&id) {
            return Ok(true);
        }
        let Some(stored) = self.read.changeset(id)? else {
            return Ok(false);
        };
        count(Work::Node);
        let imported = native::metadata(&stored.changeset, GIT_OID).is_some();
        let Changeset { parents, root, .. } = stored.changeset;
        let node = Node {
            generation: stored.generation,
            parents,
            root,
            imported,
        };
        self.nodes.insert(id, node);
        Ok(true)
    }

    /// Changeset `id`'s node, which the snapshot holds: the head, a parent of a changeset it
    /// holds, or one the external id index names that [`Run::load`] found.
    fn node(&mut self, id: ChangesetId) -> Result<&Node, ExportError> {
        if !self.load(id)? {
            return Err(RepoError::NotFound(id.to_string()).into());
        }
        Ok(&self.nodes[&id])
    }

    /// Step 4: the base the branch's commit `branch` (not the head's export) gives, or the
    /// divergence it is.
    fn base(&mut self, branch: GitOid) -> Result<Found, ExportError> {
        if let Some((changeset, exported)) = self.indexed(branch)? {
            if exported.git_oid() != branch {
                let reason = DivergedReason::LossyHistory { changeset };
                return Ok(Found::Diverged { reason, base: None });
            }
            if self.reaches_head(changeset)? {
                return Ok(Found::Base(changeset));
            }
            let reason = DivergedReason::SourceMovedBack {
                exported: changeset,
            };
            return Ok(Found::Diverged {
                reason,
                base: Some(changeset),
            });
        }
        // No entry: the head's first parents, compared by export oid.
        let mut chain = HashMap::new();
        let read = self.read;
        for at in read.first_parents(self.head) {
            let at = at?;
            let exported = self.export_of(at)?.git_oid();
            if exported == branch {
                return Ok(Found::Base(at));
            }
            chain.entry(exported).or_insert(at);
        }
        // The branch's first parents in the repository: is one the export of the head, or of an
        // ancestor of it?
        let mut at = branch;
        for _ in 0..BRANCH_WALK {
            let Some(parent) = self.first_parent_in_repository(at)? else {
                break;
            };
            at = parent;
            let exported = match chain.get(&at) {
                Some(&changeset) => Some(changeset),
                None => self.indexed_ancestor(at)?,
            };
            if let Some(exported) = exported {
                let reason = if exported == self.head {
                    DivergedReason::BranchAhead { exported }
                } else {
                    DivergedReason::BothMoved { exported }
                };
                return Ok(Found::Diverged {
                    reason,
                    base: Some(exported),
                });
            }
        }
        let reason = DivergedReason::BranchMoved;
        Ok(Found::Diverged { reason, base: None })
    }

    /// The changeset the external id index names for commit `oid`, with its export oid, if the
    /// snapshot holds it. An entry that is damaged, or names a changeset the snapshot lacks, is
    /// passed over, with a warning.
    fn indexed(&mut self, oid: GitOid) -> Result<Option<(ChangesetId, ExportedOid)>, ExportError> {
        let entry = match self.repo.external_id(SYSTEM_GIT, &oid.0) {
            Ok(entry) => entry,
            Err(RepoError::Store(damaged @ StoreError::ExternalIdCorrupt { .. })) => {
                self.warnings.push(format!(
                    "the external id entry of git commit {oid} is passed over: {damaged}"
                ));
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let Some(entry) = entry else {
            return Ok(None);
        };
        if !self.load(entry.changeset)? {
            self.warnings.push(format!(
                "the external id entry of git commit {oid} is passed over: it names changeset {}, \
                 which the store does not hold",
                entry.changeset
            ));
            return Ok(None);
        }
        let exported = self.export_of(entry.changeset)?;
        Ok(Some((entry.changeset, exported)))
    }

    /// The changeset commit `oid` is the export of, through the external id index, when it is
    /// the head or an ancestor of it.
    fn indexed_ancestor(&mut self, oid: GitOid) -> Result<Option<ChangesetId>, ExportError> {
        match self.indexed(oid)? {
            Some((changeset, exported))
                if exported.git_oid() == oid && self.reaches_head(changeset)? =>
            {
                Ok(Some(changeset))
            }
            _ => Ok(None),
        }
    }

    /// Whether `changeset`, which the snapshot holds, is the head or an ancestor of it, over
    /// every parent ([`ancestry::reaches`]).
    fn reaches_head(&mut self, changeset: ChangesetId) -> Result<bool, ExportError> {
        if changeset == self.head {
            return Ok(true);
        }
        let generation = self.node(changeset)?.generation;
        Ok(ancestry::reaches(
            self.repo,
            [self.head],
            changeset,
            generation,
        )?)
    }

    /// The first parent of commit `commit` in the repository; `None` for a root commit, and for
    /// an object the repository lacks or that is no commit.
    fn first_parent_in_repository(&self, commit: GitOid) -> Result<Option<GitOid>, ExportError> {
        let (kind, bytes) = match self.sink.read(commit) {
            Ok(object) => object,
            Err(SinkError::Missing { .. }) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if kind != RawKind::Commit {
            return Ok(None);
        }
        let parsed = RawCommit::parse(&bytes).ok();
        Ok(parsed.and_then(|parsed| parsed.parents.first().copied()))
    }

    /// The changesets the commits `oids` are the exports of, which the repository holds with
    /// their history ([`ExportRequest::held`]): one the index names no such changeset for is
    /// passed over.
    fn held(&mut self, oids: &[GitOid]) -> Result<Vec<ChangesetId>, ExportError> {
        let mut held = Vec::new();
        for &oid in oids {
            if let Some((changeset, exported)) = self.indexed(oid)?
                && exported.git_oid() == oid
            {
                held.push(changeset);
            }
        }
        Ok(held)
    }

    /// Step 5: the commits to write, parents first: from the head over every parent, highest
    /// generation first, `base` and `held` with their ancestors left out; a commit the
    /// repository holds in a pack is trusted with everything it reaches, and its parents are not
    /// walked from it.
    fn commits(
        &mut self,
        base: Option<ChangesetId>,
        held: &[ChangesetId],
    ) -> Result<Vec<Commit>, ExportError> {
        let mut walk = Walk::default();
        self.mark(&mut walk, self.head, Mark::In)?;
        for out in base.iter().chain(held) {
            self.mark(&mut walk, *out, Mark::Out)?;
        }
        let mut commits = Vec::new();
        // Every changeset is taken after its children, as a parent's generation is lower than
        // any child's: a mark is final when it is taken.
        while walk.wanted > 0 {
            let (_, id) = walk.heap.pop().expect("a changeset marked in is waiting");
            let mark = walk.marks[&id];
            let parents = self.nodes[&id].parents.clone();
            if mark == Mark::Out {
                for parent in parents {
                    self.mark(&mut walk, parent, Mark::Out)?;
                }
                continue;
            }
            walk.wanted -= 1;
            self.current = id;
            let exported = self.export_of(id)?;
            let stored = self.sink.stored(exported.git_oid())?;
            if stored == Stored::Packed {
                // Trust the pack for this commit and its whole history only once the commit is the
                // one the changeset renders to over its parents' derived export oids and its real
                // tree ([`Run::rendered_commit`]): an unchanged import's export oid, its own
                // `git.oid`, is taken without a tree read, and the rendering binds it to the
                // changeset's content before the branch can move onto a packed commit.
                let commit = Commit {
                    id,
                    exported,
                    stored,
                };
                self.rendered_commit(&commit)?;
                self.seen.insert(exported.git_oid());
                continue;
            }
            commits.push(Commit {
                id,
                exported,
                stored,
            });
            for parent in parents {
                self.mark(&mut walk, parent, Mark::In)?;
            }
        }
        commits.reverse();
        Ok(commits)
    }

    /// Marks changeset `id` `mark` in `walk`: a changeset met for the first time waits for its
    /// turn, and one marked in already is marked out if `mark` is.
    fn mark(&mut self, walk: &mut Walk, id: ChangesetId, mark: Mark) -> Result<(), ExportError> {
        match walk.marks.get(&id) {
            None => {
                let generation = self.node(id)?.generation;
                walk.marks.insert(id, mark);
                walk.heap.push((generation, id));
                if mark == Mark::In {
                    walk.wanted += 1;
                }
            }
            Some(Mark::In) if mark == Mark::Out => {
                walk.marks.insert(id, Mark::Out);
                walk.wanted -= 1;
            }
            Some(_) => {}
        }
        Ok(())
    }

    /// Step 6: each commit of `commits`, parents first, with the trees and blobs its root holds
    /// that its first parent's root does not.
    fn write(&mut self, commits: &[Commit]) -> Result<(), ExportError> {
        for commit in commits {
            self.current = commit.id;
            let node = &self.nodes[&commit.id];
            let (root, first) = (node.root, node.parents.first().copied());
            let against = match first {
                Some(parent) => Some(self.node(parent)?.root),
                None => None,
            };
            self.trees(root, against)?;
            self.commit(commit)?;
        }
        Ok(())
    }

    /// The trees and blobs tree `root` reaches that tree `against` does not hold at the same path
    /// (an entry the same in both is not descended; `None`: all of them), each once: a packed tree
    /// is not descended, an absent one written, a loose one read back.
    fn trees(&mut self, root: TreeId, against: Option<TreeId>) -> Result<(), ExportError> {
        if against == Some(root) {
            return Ok(());
        }
        let mut stack = vec![(root, against)];
        while let Some((tree, against)) = stack.pop() {
            let oid = self.tree_git_oid(tree)?;
            if !self.seen.insert(oid) {
                continue;
            }
            let stored = self.sink.stored(oid)?;
            if stored == Stored::Packed {
                continue;
            }
            let held = self.read.tree(tree)?;
            if stored == Stored::Loose {
                self.check(RawKind::Tree, oid, |run| run.rendered_tree(&held))?;
            } else {
                let bytes = self.rendered_tree(&held)?;
                self.put(RawKind::Tree, &bytes, oid)?;
            }
            let theirs = match against {
                Some(against) => Some(self.read.tree(against)?),
                None => None,
            };
            for entry in held.entries() {
                let other = (theirs.as_ref())
                    .and_then(|theirs| entry_named(theirs, entry.name.as_bytes()))
                    .map(|other| other.target);
                if other == Some(entry.target) {
                    continue;
                }
                match entry.target {
                    EntryTarget::Dir(sub) => {
                        let sub_against = match other {
                            Some(EntryTarget::Dir(theirs)) => Some(theirs),
                            _ => None,
                        };
                        stack.push((sub, sub_against));
                    }
                    EntryTarget::Leaf(_, blob) => self.blob(blob)?,
                    _ => return Err(unknown_variant("EntryTarget")),
                }
            }
        }
        Ok(())
    }

    /// Blob `blob`, once: packed, trusted; absent, written; loose, read back. Its oid is the hash
    /// of the store's own bytes ([`Run::blob_git_oid`]), so what the destination holds at that oid
    /// is the store's content, and a packed one is trusted as git trusts it.
    fn blob(&mut self, blob: BlobId) -> Result<(), ExportError> {
        let oid = self.blob_git_oid(blob)?;
        if !self.seen.insert(oid) {
            return Ok(());
        }
        match self.sink.stored(oid)? {
            Stored::Packed => {}
            Stored::Loose => {
                self.check(RawKind::Blob, oid, |run| Ok(run.read.blob(blob)?))?;
            }
            Stored::Absent => {
                let bytes = self.read.blob(blob)?;
                self.put(RawKind::Blob, &bytes, oid)?;
            }
        }
        Ok(())
    }

    /// The tag object `object`, once its commits are written: packed, trusted; absent, written;
    /// loose, read back. No object (a lightweight tag or a branch): nothing.
    fn tag(&mut self, object: Option<&TagObject>) -> Result<(), ExportError> {
        let Some(object) = object else {
            return Ok(());
        };
        if !self.seen.insert(object.oid) {
            return Ok(());
        }
        match self.sink.stored(object.oid)? {
            Stored::Packed => {}
            Stored::Loose => {
                let bytes = object.bytes.clone();
                self.check(RawKind::Tag, object.oid, |_| Ok(bytes))?;
            }
            Stored::Absent => self.put(RawKind::Tag, &object.bytes, object.oid)?,
        }
        Ok(())
    }

    /// `commit`'s own object, rendered and checked against its export oid
    /// ([`Run::rendered_commit`]): absent, written; loose, read back.
    fn commit(&mut self, commit: &Commit) -> Result<(), ExportError> {
        let bytes = self.rendered_commit(commit)?;
        let oid = commit.exported.git_oid();
        self.seen.insert(oid);
        let written = if commit.stored == Stored::Loose {
            self.check(RawKind::Commit, oid, |_| Ok(bytes.clone()))?
        } else {
            self.put(RawKind::Commit, &bytes, oid)?;
            true
        };
        if written {
            self.commits_written += 1;
        }
        Ok(())
    }

    /// The bytes of `tree` as git holds it ([`tree_bytes`]), each entry's oid the real git oid of
    /// its object, from the store's own bytes ([`Run::tree_git_oid`], [`Run::blob_git_oid`]), so a
    /// tree the export writes never names a memo a store file could have placed.
    ///
    /// [`tree_bytes`]: render::tree_bytes
    fn rendered_tree(&self, tree: &Tree) -> Result<Vec<u8>, ExportError> {
        let mut oids = Vec::with_capacity(tree.entries().len());
        for entry in tree.entries() {
            oids.push(match entry.target {
                EntryTarget::Leaf(_, blob) => self.blob_git_oid(blob)?,
                EntryTarget::Dir(dir) => self.tree_git_oid(dir)?,
                _ => return Err(unknown_variant("EntryTarget")),
            });
        }
        let bytes = render::tree_bytes(tree, |entry| {
            let at = (tree.entries())
                .binary_search_by(|other| other.name.as_bytes().cmp(entry.name.as_bytes()))
                .expect("tree_bytes gives the tree's own entries");
            oids[at]
        });
        bytes.ok_or_else(|| unknown_variant("EntryTarget"))
    }

    /// The bytes of `commit`'s git commit ([`render_commit`]) over its parents' export oids,
    /// derived from the store's own objects ([`Run::export_of`], never a memo), and its root's
    /// real tree oid ([`Run::tree_git_oid`]), which must hash to its export oid: storage spec §7
    /// (5)'s check. A native changeset's export oid is that rendering's hash already; an unchanged
    /// import's is its `git.oid`, taken without a tree read, which a changeset that does not
    /// render to it fails: [`ExportError::Bug`], before anything of it is written.
    ///
    /// [`render_commit`]: native::render_commit
    fn rendered_commit(&mut self, commit: &Commit) -> Result<Vec<u8>, ExportError> {
        let stored = (self.read.changeset(commit.id)?)
            .ok_or_else(|| RepoError::NotFound(commit.id.to_string()))?;
        let cs = stored.changeset;
        let mut parents = Vec::with_capacity(cs.parents.len());
        for &parent in &cs.parents {
            parents.push(self.export_of(parent)?.git_oid());
        }
        let tree = self.tree_git_oid(cs.root)?;
        let bytes = native::render_commit(commit.id, &cs, &parents, tree);
        let rendered = oid::git_hash(RawKind::Commit, &bytes);
        let expected = commit.exported.git_oid();
        if rendered != expected {
            return Err(ExportError::Bug {
                reason: format!(
                    "changeset {} renders to commit {rendered}, not to its export oid {expected}",
                    commit.id
                ),
            });
        }
        Ok(bytes)
    }

    /// The loose object `oid` of `kind`, read back: whole, it is made durable as it is; damaged
    /// (or gone since), it is written again from `bytes`, with a warning. Whether it was written.
    fn check(
        &mut self,
        kind: RawKind,
        oid: GitOid,
        bytes: impl FnOnce(&Self) -> Result<Vec<u8>, ExportError>,
    ) -> Result<bool, ExportError> {
        self.objects_checked += 1;
        match self.sink.read(oid) {
            Ok(_) => {
                self.pending.push(oid);
                Ok(false)
            }
            Err(SinkError::Corrupt { reason, .. }) => {
                self.warnings.push(format!(
                    "the loose {kind} {oid} was damaged ({reason}), and is written again"
                ));
                let bytes = bytes(self)?;
                self.put(kind, &bytes, oid)?;
                Ok(true)
            }
            Err(SinkError::Missing { .. }) => {
                let bytes = bytes(self)?;
                self.put(kind, &bytes, oid)?;
                Ok(true)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Writes `bytes` as an object of `kind`, which must be the object `oid`.
    fn put(&mut self, kind: RawKind, bytes: &[u8], oid: GitOid) -> Result<(), ExportError> {
        let written = self.sink.write_object(kind, bytes)?;
        if written != oid {
            return Err(ExportError::Bug {
                reason: format!("the {kind} {oid} was written as {written}"),
            });
        }
        self.objects_written += 1;
        self.pending.push(oid);
        Ok(())
    }

    /// Step 8: the oid of each native commit of `commits` recorded in the external id index,
    /// faithful, naming its changeset. An entry there already for the same commit naming another
    /// changeset is [`ExportError::Bug`]. An imported changeset's commit is recorded the same way
    /// when the changeset exports to it and the index has no entry for it ([`Run::lacks_entry`]);
    /// an entry another writer placed for it meanwhile is passed over, whatever it names.
    fn record(&mut self, commits: &[Commit]) -> Result<(), ExportError> {
        let mut entries: Vec<(Vec<u8>, ExternalEntry)> = Vec::new();
        for commit in commits {
            let key = commit.exported.oid.to_vec();
            let imported = self.nodes[&commit.id].imported;
            if imported && !(commit.exported.kept && self.lacks_entry(&key)?) {
                continue;
            }
            entries.push((key, ExternalEntry::new(commit.id, true)));
        }
        if entries.is_empty() {
            return Ok(());
        }
        let put = self.repo.record_external_ids(SYSTEM_GIT, &entries)?;
        for key in put.conflicts {
            let Some((_, ours)) = entries.iter().find(|(ours, _)| *ours == key) else {
                continue;
            };
            // Two changesets may hold one commit: an entry for an imported changeset's commit
            // that names the other one is no bug, and stays.
            if self.nodes[&ours.changeset].imported {
                continue;
            }
            let commit = <[u8; 20]>::try_from(key.as_slice()).map_or(GitOid::NULL, GitOid);
            match self.repo.external_id(SYSTEM_GIT, &key) {
                Ok(Some(there)) if there.changeset != ours.changeset => {
                    return Err(ExportError::Bug {
                        reason: format!(
                            "the external id index names changeset {} for git commit {commit}, \
                             which changeset {} exports to",
                            there.changeset, ours.changeset
                        ),
                    });
                }
                Ok(_) | Err(RepoError::Store(StoreError::ExternalIdCorrupt { .. })) => {
                    self.warnings.push(format!(
                        "the external id index holds another entry for git commit {commit} than \
                         its changeset {}: the entry is left as it is",
                        ours.changeset
                    ));
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Whether the external id index has no entry for the commit `key`. One it holds, naming any
    /// changeset, or damaged, is an entry: step 8 leaves it as it is.
    fn lacks_entry(&self, key: &[u8]) -> Result<bool, ExportError> {
        match self.repo.external_id(SYSTEM_GIT, key) {
            Ok(entry) => Ok(entry.is_none()),
            Err(RepoError::Store(StoreError::ExternalIdCorrupt { .. })) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

/// The walk of step 5 ([`Run::commits`]): each changeset met and its mark, the changesets waiting
/// for their turn by generation, and how many of those are marked in.
#[derive(Default)]
struct Walk {
    marks: HashMap<ChangesetId, Mark>,
    heap: BinaryHeap<(u64, ChangesetId)>,
    wanted: usize,
}

/// The entry named `name` of `tree`, whose entries are sorted by their names' bytes.
fn entry_named<'t>(tree: &'t Tree, name: &[u8]) -> Option<&'t TreeEntry> {
    let entries = tree.entries();
    let at = entries.binary_search_by(|entry| entry.name.as_bytes().cmp(name));
    at.ok().map(|at| &entries[at])
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use swarmops_repo::{CasResult, Change};
    use swarmops_testkit::git::empty_repository;
    use swarmops_testkit::repo::{new_repo, put, request};
    use tempfile::TempDir;

    use super::*;
    use crate::oid::flagged;
    use crate::{ExportOid, GixSink, register};

    /// Who moves `main` in these tests.
    const ACTOR: &str = "test/exporter";
    /// The content of the file the tests have git's collision detection flag.
    const FLAGGED: &[u8] = b"flagged\n";

    /// Commits `changes` on `main`'s head and moves `main` there: the new changeset.
    fn on_main(repo: &LocalRepo, changes: Vec<Change>, message: &str) -> ChangesetId {
        let head = repo.get_ref("main").unwrap().map(|state| state.target);
        let id = repo
            .commit(request(head.as_slice(), changes, message))
            .unwrap()
            .id;
        let moved = repo.cas_ref("main", head, Some(id), ACTOR).unwrap();
        assert!(
            matches!(moved.result, CasResult::Applied { .. }),
            "{moved:?}"
        );
        id
    }

    /// A store whose `main` holds a root changeset with `a`, then one that adds [`FLAGGED`] at
    /// `dir/sub/f`: the store and the two changesets.
    fn flagged_history() -> (TempDir, LocalRepo, [ChangesetId; 2]) {
        let (dir, _, mut repo) = new_repo();
        register(&mut repo).unwrap();
        let root = on_main(&repo, vec![put("a", b"a\n")], "a\n");
        let child = on_main(&repo, vec![put("dir/sub/f", FLAGGED)], "f\n");
        (dir, repo, [root, child])
    }

    /// How many loose objects the repository at `dir` holds.
    fn loose_objects(dir: &Path) -> usize {
        let fanouts = fs::read_dir(dir.join("objects")).unwrap();
        let fanouts = fanouts
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name().len() == 2);
        fanouts
            .map(|fanout| fs::read_dir(fanout.path()).unwrap().count())
            .sum()
    }

    /// Exports `main` into a new empty repository, which must refuse as
    /// [`ExportError::Flagged`]: its changeset, kind and path. Nothing is written, and no branch
    /// made.
    #[track_caller]
    fn refused(repo: &LocalRepo) -> (ChangesetId, RawKind, Option<Vec<u8>>) {
        let destination = empty_repository();
        let mut sink = GixSink::open(&destination.dir).unwrap();
        let error = export(repo, &mut sink, &ExportRequest::new("main", "main")).unwrap_err();
        assert_eq!(loose_objects(&destination.dir), 0, "{error}");
        assert_eq!(sink.branch("main"), Ok(None), "{error}");
        let ExportError::Flagged {
            changeset,
            kind,
            path,
        } = error
        else {
            panic!("a flagged object's refusal, not {error:?}");
        };
        (changeset, kind, path)
    }

    /// A flagged blob is refused as the file it is: the changeset that adds it, and its path.
    #[test]
    fn a_flagged_file_is_refused_by_its_path() {
        let (_dir, repo, [_, child]) = flagged_history();
        flagged::flag(RawKind::Blob, FLAGGED);
        let found = refused(&repo);
        assert_eq!(found, (child, RawKind::Blob, Some(b"dir/sub/f".to_vec())));
        let shown = ExportError::Flagged {
            changeset: found.0,
            kind: found.1,
            path: found.2,
        };
        assert!(shown.to_string().contains("blob at dir/sub/f"), "{shown}");
    }

    /// A flagged tree is refused as the directory it is.
    #[test]
    fn a_flagged_directory_is_refused_by_its_path() {
        let (_dir, repo, [_, child]) = flagged_history();
        // The directory `dir/sub`, which holds `f` alone, as git writes it.
        let sub = [
            b"100644 f\0".as_slice(),
            &oid::git_hash(RawKind::Blob, FLAGGED).0,
        ];
        flagged::flag(RawKind::Tree, &sub.concat());
        let found = refused(&repo);
        assert_eq!(found, (child, RawKind::Tree, Some(b"dir/sub".to_vec())));
    }

    /// A flagged commit is refused as its changeset's, with no path.
    #[test]
    fn a_flagged_commit_is_refused_as_its_changeset() {
        let (_dir, repo, [root, child]) = flagged_history();
        let read = repo.snapshot().unwrap();
        let cs = read.changeset(child).unwrap().unwrap().changeset;
        let parent = repo.derived::<ExportOid>(root, &()).unwrap().git_oid();
        let reader = ExportReader::new(&read, repo.derived_store());
        let tree = export_oid::tree_oid(&reader, cs.root).unwrap();
        flagged::flag(
            RawKind::Commit,
            &native::render_commit(child, &cs, &[parent], tree),
        );
        assert_eq!(refused(&repo), (child, RawKind::Commit, None));
    }
}
