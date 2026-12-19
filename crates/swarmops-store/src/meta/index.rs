//! The columnar changeset index (storage spec §3, §3.1): one record per changeset, in the
//! order the journal recorded them, kept as struct-of-arrays files of fixed-width entries.
//!
//! ```text
//! meta/idx/ids.col   id[32] per record              record `rec` at byte rec × 32
//! meta/idx/gen.col   generation u64le per record
//! meta/idx/dh.col    delta_hash[32] per record
//! meta/idx/par.col   u64le per record: parents_offset << 8 | parents_count
//! meta/parents.log   the parents' ids, 32 bytes each, in record order
//! meta/sorted/       the sorted views by id and by delta hash ([`SortedView`])
//! ```
//!
//! [`Index::create`] lays the files out, empty, when the store is created, and nothing else
//! creates or removes one, so a missing file is [`StoreError::IndexCorrupt`]. A record's
//! number, its rec, is its position in the columns and its `seq`. The files grow by
//! [`Index::append_batch`], which writes `parents.log`, `par.col`, `gen.col`, `dh.col` and
//! `ids.col`, in that order, with one plain append each for however many records
//! ([`Index::append`] is a batch of one); [`Index::sync`] then makes them durable,
//! once for many appends. They shrink only at the end, when a writer cuts what a crash left
//! of a record ([`Index::repair_tail`]) or, after a failed sync, the records past the
//! checkpoint, never below what the sorted views cover ([`Index::truncate_to`]). Lookups
//! search a sorted view's key column, then scan the records past the view, the unsorted
//! tail, read from `ids.col` (or `dh.col`) with one `read_at`; [`Index::compact`] merges the
//! tail into the views.
//!
//! # Crashes and concurrency
//!
//! Writers hold [`crate::MetaLock`]; readers take no lock and may open the index while a
//! writer appends or compacts. A crash in the middle of an append leaves the records in the
//! first files and not in the rest, perhaps only some of them in the file it was writing.
//! Every handle counts only the records that all five files hold whole (`ids.col`, written
//! last, is the one that lags behind), and, past `journal.ckpt` and the sorted views, only
//! those the journal vouches for: appended without a sync, they are what a power loss may
//! leave with their bytes lost, zeros in their place. [`Index::repair_tail`] cuts the rest off.
//! A crash in the middle of a compaction's renames leaves the sorted views out of step; each
//! view still covers the records it covers, or is read as empty, so lookups stay right, and
//! [`Index::repair_tail`] runs the compaction again. The one cut of whole records, after a
//! failed sync, can take records from under a handle opened before it, a reader's snapshot's
//! included: [`Index::truncate_to`] says which lookups then fail.
//!
//! # FORMAT 3
//!
//! A FORMAT 3 index has no `meta/sorted/`: its sorted views are the changeset runs of
//! `meta/sorted3/MANIFEST` (the FORMAT 3 design §2.4, §2.5), which `MetaStore::step_views`
//! builds outside the writer lock. Lookups search each run, then scan the records past the
//! last; the index never compacts, and never cuts below what `journal3.ckpt` has passed.
//! `meta/idx/facts.col` is its sixth file (the fact index): synced with the five, cut with
//! them after a failed sync, and repaired with them by a writer.

use std::num::NonZero;
use std::ops::{ControlFlow, Range};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::{fmt, io};

use swarmops_core::{ChangesetId, ObjectId, bytes};

use super::MAX_LOOKUP_HITS;
use super::column::AppendOnlyColumn;
use super::facts::{FactRows, Side};
use super::frame::{Fact, Frame, Record};
use super::journal::Journal;
use super::parents::{self, MAX_PARENTS, MAX_PARENTS_LEN, PARENT_LEN, ParentsAt};
use super::replay::{self, ChangesetRecord};
use super::runs::{self, Manifest};
use super::sorted::{self, Rebuild, SortedView, VIEW_FILES, ViewName, Views};
use super::store::MetaStore;
use crate::error::{FileOp, IoFailure, LimitKind, StoreError};
use crate::format::StoreFormat;
use crate::fs_ops::{FsMethod, FsOps, RealFs, StoreFs};
use crate::layout::Layout;

/// One changeset as the index holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChangesetMeta {
    /// The changeset's id.
    pub id: ChangesetId,
    /// Its record number in the index: its place among the journal's changesets, so parents
    /// come before their children. [`Index::append_batch`] assigns it and ignores the value
    /// given.
    pub seq: u64,
    /// 1 + the largest parent generation; 1 for a root.
    pub generation: u64,
    /// The hash of the changeset's delta section (storage spec §1).
    pub delta_hash: [u8; 32],
    /// The parents in order, the mainline parent first; at most 255.
    pub parents: Vec<ChangesetId>,
}

impl ChangesetMeta {
    /// The changeset `id` at record `seq`, of `generation`, with `delta_hash` and `parents`.
    ///
    /// Invariant: at most 255 parents, and `seq` is the index's to give. Nothing checks either
    /// here: [`Index::append_batch`] (and [`MetaWrite::insert_changeset`]) refuse more parents
    /// as [`StoreError::Limit`] and assign `seq` themselves.
    ///
    /// [`MetaWrite::insert_changeset`]: crate::MetaWrite::insert_changeset
    pub fn new(
        id: ChangesetId,
        seq: u64,
        generation: u64,
        delta_hash: [u8; 32],
        parents: Vec<ChangesetId>,
    ) -> ChangesetMeta {
        ChangesetMeta {
            id,
            seq,
            generation,
            delta_hash,
            parents,
        }
    }
}

/// What a lookup by id prefix or by delta hash found ([`Index::find_prefix_hits`],
/// [`Index::find_delta_hash_hits`]): the recs, ascending, of at most 4,096 matching records
/// (`MAX_LOOKUP_HITS`), and whether more matched than that.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LookupHits {
    /// The recs found, ascending.
    pub recs: Vec<u64>,
    /// Whether records past those in `recs` match too: the answer was cut at the cap.
    pub truncated: bool,
}

impl LookupHits {
    /// The hits `recs`, `truncated` saying whether more matched.
    pub fn new(recs: Vec<u64>, truncated: bool) -> LookupHits {
        LookupHits { recs, truncated }
    }
}

/// How many tail checks (`Index::ends_where_counted`, five `fstat`s each) the index handles of
/// this thread made: for a test that pins what a path costs.
#[cfg(test)]
pub(crate) mod tail_checks {
    use std::cell::Cell;

    thread_local! {
        static MADE: Cell<u64> = const { Cell::new(0) };
    }

    /// Counts one.
    pub(crate) fn count() {
        MADE.with(|made| made.set(made.get() + 1));
    }

    /// The count so far.
    pub(crate) fn made() -> u64 {
        MADE.with(Cell::get)
    }
}

/// What [`Index::repair_tail_with`] repaired.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct IndexRepair {
    /// The record slots it cut, counted in the longest column: records a crash left torn, and
    /// records past the checkpoint that the journal does not vouch for.
    pub(crate) dropped: u64,
    /// Whether it finished a compaction a crash interrupted, the sorted views out of step.
    pub(crate) views_rebuilt: bool,
}

// The five files, as paths in `meta/`, in the order a fresh index creates them.
pub(crate) const IDS: &str = "idx/ids.col";
const GENS: &str = "idx/gen.col";
pub(crate) const DHS: &str = "idx/dh.col";
const PARS: &str = "idx/par.col";
const PARENTS: &str = "parents.log";

/// A handle on one store's changeset index.
///
/// A handle counts the records that every file held whole when it opened, plus those it
/// appended since. [`Index::append_batch`] (and so [`Index::append`]), [`Index::compact`] and
/// [`Index::repair_tail`] first catch up with what other handles wrote; lookups answer from
/// what this handle counts.
/// Lookups take `&self` and read with `read_at` on read-only handles; changes take
/// `&mut self`, go through [`FsOps`], and need [`crate::MetaLock`].
#[non_exhaustive]
pub struct Index {
    /// What changes go through, and what locates a failure in the store.
    fs: StoreFs,
    sorted_dir: PathBuf,
    ids: AppendOnlyColumn<32>,
    gens: AppendOnlyColumn<8>,
    dhs: AppendOnlyColumn<32>,
    pars: AppendOnlyColumn<8>,
    /// Addressed by byte offset, as `par.col` entries hold them.
    parents: AppendOnlyColumn<1>,
    /// The records this handle counts.
    len: u64,
    /// The bytes of `parents.log` those records' parents take.
    parents_len: u64,
    views: Views,
    /// How many threads [`Index::sync`] syncs the five files from: see
    /// [`Index::set_parallelism`].
    sync_threads: usize,
    /// The store's paths: the journal past its checkpoint vouches for the records past it
    /// ([`Index::open`]).
    layout: Layout,
    /// FORMAT 3's sixth index file, `facts.col`, and its runs (the FORMAT 3 design §2.8); none
    /// in the other formats, and none before the records are counted.
    facts: Option<FactRows>,
}

impl Index {
    /// How many records the unsorted tail may hold before a writer should compact. The
    /// writer decides; [`Index::compact`] itself always compacts.
    pub const COMPACT_THRESHOLD: u64 = 1024;

    /// Creates the files of an empty index in `layout` where they are missing, changes going
    /// through `fs`: `meta/idx/` with the four columns, `meta/parents.log`, and
    /// `meta/sorted/` with the four view files; makes their directory entries durable; and
    /// opens the index. Existing files are kept as they are. [`crate::MetaStore::create`]
    /// calls it in its staging directory: a store gets its index files there, and nowhere
    /// else.
    pub fn create(layout: &Layout, fs: Arc<dyn FsOps>) -> Result<Index, StoreError> {
        Self::create_in(layout, &StoreFs::new(fs, layout.root()))
    }

    /// [`Index::create`], through `fs`, whose root may be another than `layout`'s: a staged
    /// create's files are named where they are, under `meta.tmp/`.
    ///
    /// In FORMAT 3 the views are `meta/sorted3/`, its `tmp/` and the manifest of no run
    /// (generation 0) in place of `meta/sorted/`'s four files (the FORMAT 3 design §2.5), and
    /// `meta/idx/facts.col` is made empty too (§2.8).
    pub(crate) fn create_in(layout: &Layout, fs: &StoreFs) -> Result<Index, StoreError> {
        let idx = layout.meta_path("idx");
        let sorted = sorted_dir(layout);
        fs.create_dir_all(&idx)?;
        fs.create_dir_all(&sorted)?;

        // 1. The columns, and FORMAT 1's and 2's view files: empty appends, which create a
        //    missing file and never truncate an existing one.
        let columns = [IDS, GENS, DHS, PARS, PARENTS].map(|rel| layout.meta_path(rel));
        let views = match layout.format() {
            StoreFormat::V1 | StoreFormat::V2 => VIEW_FILES.map(|name| sorted.join(name)).to_vec(),
            StoreFormat::V3 => vec![layout.facts_col()],
        };
        for path in columns.iter().chain(&views) {
            fs.append(path, &[])?;
        }

        // 2. FORMAT 3's tmp/ and manifest, unless one is there.
        if layout.format() == StoreFormat::V3 {
            fs.create_dir_all(sorted.join(runs::TMP))?;
            let manifest = sorted.join(runs::MANIFEST);
            if !fs.exists(&manifest)? {
                fs.append(&manifest, &Manifest::empty().encode())?;
                fs.sync_data(manifest)?;
            }
        }
        fs.fsync_dir(idx)?;
        fs.fsync_dir(sorted)?;
        fs.fsync_dir(layout.meta_dir())?;
        Self::open_in(layout, fs)
    }

    /// Opens the index of `layout`, changes going through `fs`.
    ///
    /// Creates nothing, since lock-free readers open it: a store has every index file from
    /// [`Index::create`], so a missing one is [`StoreError::IndexCorrupt`]. Otherwise it only
    /// reads, without a lock: the files' lengths, the last record's `par.col` entry, and the
    /// sorted views' lengths; and when the files hold records past what the views cover, the
    /// journal's frames past its checkpoint (and, only if the index holds none of their
    /// changesets, the frames before it back to its last changeset), and the records past the
    /// checkpoint and the views, which the journal must vouch for to be counted (the journal's
    /// changesets past the checkpoint, in order, field by field). With no journal, a damaged
    /// one, or an index that lacks the last changeset before the checkpoint, it counts the
    /// records by their lengths, and reads the `par.col` entries of those
    /// past the views instead: [`StoreError::IndexCorrupt`] if they are out of their layout,
    /// which a power loss that zeroed some of them leaves. It repairs nothing, since a
    /// writer may be appending or compacting meanwhile: records that some files lack, or that
    /// the journal does not vouch for, are not counted, and a view that a compaction is
    /// renaming (or crashed renaming) counts as covering what it covers, or nothing. A writer
    /// repairs with [`Index::repair_tail`].
    pub fn open(layout: &Layout, fs: Arc<dyn FsOps>) -> Result<Index, StoreError> {
        Self::open_in(layout, &StoreFs::new(fs, layout.root()))
    }

    /// [`Index::open`], through `fs`, whose root may be another than `layout`'s (see
    /// [`Index::create_in`]).
    pub(crate) fn open_in(layout: &Layout, fs: &StoreFs) -> Result<Index, StoreError> {
        let (index, _) = Self::open_counted(layout, fs, 0, || Ok::<_, StoreError>(None))?;
        Ok(index)
    }

    /// [`Index::open`], with the frames past the checkpoint that `read_past` reads vouching
    /// for the records past it, in place of a read of the journal of its own: a snapshot reads
    /// those frames for its overlay and a write transaction for its replay, so vouching costs
    /// them no read they did not make already. `read_past` runs once a round
    /// ([`Index::open_counted`]: one round, unless a writer stepped the views meanwhile), after
    /// the files' lengths are measured, so that every record they hold has its frame among what
    /// it reads (a writer appends a frame before it materializes it); the frames of the last
    /// round come back with the handle. Its
    /// error is the caller's own type, which the index's errors convert into, so that the
    /// caller can tell its own reasons for stopping from the index's ([`crate::MetaStore::read`]
    /// takes another round when `journal.off` shrank as the frames were read).
    ///
    /// In FORMAT 3 the frames vouch for the rows of `facts.col` past `fact_rows`, the rows the
    /// checkpoint the caller read them from passed (`journal3.ckpt`, read with its offset).
    pub(crate) fn open_with_past<E: From<StoreError>>(
        layout: &Layout,
        fs: &StoreFs,
        fact_rows: u64,
        mut read_past: impl FnMut() -> Result<Vec<Frame>, E>,
    ) -> Result<(Index, Vec<Frame>), E> {
        let past = || read_past().map(Some);
        let (index, past) = Self::open_counted(layout, fs, fact_rows, past)?;
        Ok((index, past.unwrap_or_default()))
    }

    /// An open's rounds: the columns measured, the frames `read_past` gives read (`None`: the
    /// index reads the journal itself), the records counted, then FORMAT 3's manifest read and
    /// its runs opened.
    ///
    /// ```text
    /// reader   measure columns . read frames ............. read MANIFEST -> covers > counted
    /// writer                   .             append, step                    (no damage)
    /// ```
    ///
    /// A writer that appends and steps the views in between leaves a manifest that covers
    /// records, or fact rows, the round did not count. Whole records stay, so the next round,
    /// which measures after that manifest was read, counts all it covers: runs that cover as much
    /// as the round before's and still more than is counted are [`StoreError::IndexCorrupt`], and
    /// a manifest that outran every one of [`MetaStore::SNAPSHOT_ROUNDS`] rounds
    /// [`StoreError::SnapshotContended`] (retryable), as [`runs::open_views`] reads it. FORMAT 1's
    /// and 2's views are read before the columns ([`Index::handle`]): past them, they are damage
    /// at once.
    fn open_counted<E: From<StoreError>>(
        layout: &Layout,
        fs: &StoreFs,
        fact_rows: u64,
        mut read_past: impl FnMut() -> Result<Option<Vec<Frame>>, E>,
    ) -> Result<(Index, Option<Vec<Frame>>), E> {
        let mut outran = None;
        for _ in 0..MetaStore::SNAPSHOT_ROUNDS {
            // 1. The round: what an open has always read, in its order, so that a damaged
            //    journal shows before a damaged view.
            let mut index = Self::handle(layout, fs.clone())?;
            let lens = index.lens()?;
            let past = read_past()?;
            let whole = index.whole_of(lens, past.as_deref())?;
            let fact_views = index.open_runs()?;
            (index.len, index.parents_len) = (whole.records, whole.parents_len);
            if let Some(views) = fact_views {
                let (layout, fs) = (&index.layout, &index.fs);
                index.facts = Some(match &past {
                    Some(past) => FactRows::open(layout, fs, fact_rows, past, views)?,
                    None => FactRows::open_alone(layout, fs, views)?,
                });
            }

            // 2. Runs within what it counts: the handle.
            let Err(past_count) = index.check_views() else {
                return Ok((index, past));
            };

            // 3. Runs past it: damage, unless a newer manifest than the round before's.
            let covered = index.covered();
            if layout.format() != StoreFormat::V3 || outran == Some(covered) {
                return Err(past_count.into());
            }
            outran = Some(covered);
        }
        let rounds = MetaStore::SNAPSHOT_ROUNDS;
        Err(StoreError::SnapshotContended { rounds }.into())
    }

    /// A handle on the files of `layout`, counting no record yet.
    fn handle(layout: &Layout, fs: StoreFs) -> Result<Index, StoreError> {
        let sorted_dir = sorted_dir(layout);
        // The views before the columns: a compaction covers records that were whole when it
        // ran, and whole records stay, so the columns read afterwards hold all that the
        // views cover. FORMAT 3's runs cover only records the checkpoint passed, synced and
        // never cut: they are opened once the records are counted ([`Index::open_runs`]), so
        // that a damaged journal shows before a damaged view.
        let views = match layout.format() {
            StoreFormat::V1 | StoreFormat::V2 => Views::open(&fs, &sorted_dir)?,
            StoreFormat::V3 => Views::of_runs(Vec::new(), 0),
        };
        let path = |rel| layout.meta_path(rel);
        Ok(Index {
            ids: AppendOnlyColumn::open(&fs, path(IDS), "meta/idx/ids.col is missing")?,
            gens: AppendOnlyColumn::open(&fs, path(GENS), "meta/idx/gen.col is missing")?,
            dhs: AppendOnlyColumn::open(&fs, path(DHS), "meta/idx/dh.col is missing")?,
            pars: AppendOnlyColumn::open(&fs, path(PARS), "meta/idx/par.col is missing")?,
            parents: AppendOnlyColumn::open(&fs, path(PARENTS), "meta/parents.log is missing")?,
            fs,
            sorted_dir,
            len: 0,
            parents_len: 0,
            views,
            sync_threads: 1,
            layout: layout.clone(),
            facts: None,
        })
    }

    /// Opens a FORMAT 3 index's runs ([`runs::open_all`]) and returns its fact runs' views,
    /// which `facts.col`'s handle takes; nothing in the other formats, whose views
    /// [`Index::handle`] opened.
    fn open_runs(&mut self) -> Result<Option<Views>, StoreError> {
        if self.layout.format() != StoreFormat::V3 {
            return Ok(None);
        }
        let (changesets, facts) = runs::open_all(&self.layout, &self.fs)?;
        self.views = changesets;
        Ok(Some(facts))
    }

    /// Refuses views that cover more records than this handle counts, and fact runs that cover
    /// more rows than its `facts.col` handle does.
    fn check_views(&self) -> Result<(), StoreError> {
        self.views.check_within(self.len)?;
        self.facts.as_ref().map_or(Ok(()), FactRows::check_views)
    }

    /// How many records the views cover, and how many rows the fact runs do.
    fn covered(&self) -> (u64, u64) {
        let fact_rows = self.facts.as_ref().map_or(0, FactRows::covered);
        (self.views.covered(), fact_rows)
    }

    /// How many records this handle counts.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether this handle counts no records.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many records the four columns hold whole by their lengths, measured now (one
    /// `fstat` each, `ids.col` first, as an open measures them), whether or not this handle,
    /// or any, counts them: past the checkpoint and the sorted views a handle counts only the
    /// records the journal vouches for, so a record that no frame holds, past the journal's last
    /// changeset, is counted by none. What verify compares with the journal's changeset count:
    /// a writer appends a record only once its frame is durable and listed, so measured before
    /// the journal is read, the files hold no more records than the journal read then has
    /// changesets.
    pub fn held(&self) -> Result<u64, StoreError> {
        let ids = AppendOnlyColumn::<32>::whole(self.ids.len()?);
        let dhs = AppendOnlyColumn::<32>::whole(self.dhs.len()?);
        let gens = AppendOnlyColumn::<8>::whole(self.gens.len()?);
        let pars = AppendOnlyColumn::<8>::whole(self.pars.len()?);
        Ok(ids.min(dhs).min(gens).min(pars))
    }

    /// How many records both sorted views cover: the first `sorted_count()` records.
    pub fn sorted_count(&self) -> u64 {
        self.views.sorted_count()
    }

    /// How many records the sorted views do not both cover: the ones lookups scan.
    pub fn tail_len(&self) -> u64 {
        // The views never cover more than `len`: the two change only together, after the
        // checks. Saturating all the same, so that no state can make this panic.
        self.len.saturating_sub(self.sorted_count())
    }

    /// The sorted view by changeset id: in FORMAT 3 the first run's (an empty one with none).
    pub fn ids_view(&self) -> &SortedView<32> {
        &self.views.first().ids
    }

    /// The sorted view by delta hash: in FORMAT 3 the first run's (an empty one with none).
    pub fn dh_view(&self) -> &SortedView<32> {
        &self.views.first().dh
    }

    /// The most entries one read of an index file has taken through this handle: of a column,
    /// of a sorted view this handle holds ([`SortedView::widest_read`]), or parent ids of
    /// `parents.log`. A diagnostic, as [`SortedView::probes`] is: no open, lookup or compaction
    /// reads more than 4,096 entries (`READ_WINDOW`) at once, whatever the files' lengths, but
    /// the parents of one record (at most 255) in one read.
    pub fn widest_read(&self) -> u64 {
        let views = (self.views.pairs().iter())
            .flat_map(|pair| [pair.ids.widest_read(), pair.dh.widest_read()]);
        [
            self.ids.widest(),
            self.gens.widest(),
            self.dhs.widest(),
            self.pars.widest(),
            self.parents.widest() / PARENT_LEN,
        ]
        .into_iter()
        .chain(views)
        .max()
        .unwrap_or(0)
    }

    /// How many `read_at` calls the five column and parent files have made through this handle.
    pub(crate) fn column_reads(&self) -> u64 {
        self.ids.reads()
            + self.gens.reads()
            + self.dhs.reads()
            + self.pars.reads()
            + self.parents.reads()
    }

    /// Appends `meta` as the next record and returns its rec (`meta.seq` is ignored):
    /// [`Index::append_batch`] of the one record, so one plain append (no fsync) to each of
    /// `parents.log`, `par.col`, `gen.col`, `dh.col` and `ids.col`, in that order, after the
    /// same catch-up and with the same refusals: more than 255 parents is [`StoreError::Limit`],
    /// and nothing is written then. [`Index::sync`] makes the record durable.
    pub fn append(&mut self, meta: &ChangesetMeta) -> Result<u64, StoreError> {
        self.append_batch(std::slice::from_ref(meta))
    }

    /// Appends `metas` as the next records, in order, and returns the rec of the first (their
    /// `seq`s are ignored): one plain append (no fsync) to each of `parents.log`, `par.col`,
    /// `gen.col`, `dh.col` and `ids.col`, in that order, each with the file's part of every
    /// record, however many. The files then hold, byte for byte, what as many [`Index::append`]s
    /// write. [`Index::sync`] makes the records durable.
    ///
    /// The caller must hold [`crate::MetaLock`]. If the files do not end where this handle's
    /// records do (another handle appended, or a crash left part of a record), this handle
    /// catches up first, cutting off what is not whole, as [`Index::repair_tail`] does; files
    /// that hold fewer whole records than this handle counts, or than the sorted views cover,
    /// are damaged, [`StoreError::IndexCorrupt`], and nothing is cut or written then. A record
    /// of more than 255 parents anywhere in `metas` is [`StoreError::Limit`], before the
    /// catch-up; a record whose parents would start past the offsets a `par.col` entry holds,
    /// an I/O error (`FileTooLarge`): nothing is written then either, since every record is
    /// encoded before the first append. An empty `metas` appends nothing and returns the rec
    /// the next record takes. After any other error, what was written is cut off by the next
    /// append or repair: as a crash in the middle does, it may leave the records in some files
    /// and not in others, and only some of them in the file it was writing, and every handle
    /// counts only the records that all five files hold whole.
    pub fn append_batch(&mut self, metas: &[ChangesetMeta]) -> Result<u64, StoreError> {
        let counts = (metas.iter())
            .map(|meta| {
                u8::try_from(meta.parents.len()).map_err(|_| StoreError::Limit {
                    what: LimitKind::Parents,
                    max: bytes::to_u64(MAX_PARENTS),
                    got: bytes::to_u64(meta.parents.len()),
                })
            })
            .collect::<Result<Vec<u8>, StoreError>>()?;
        if !self.ends_where_counted()? {
            self.catch_up()?;
        }
        let first = self.len;
        if metas.is_empty() {
            return Ok(first);
        }
        // One pass encodes each file's part of every record, the parents back to back from
        // where this handle's records leave off, their offsets accumulating.
        let parent_count: usize = metas.iter().map(|meta| meta.parents.len()).sum();
        let mut parents_log = Vec::with_capacity(32 * parent_count);
        let mut par_col = Vec::with_capacity(8 * metas.len());
        let mut gen_col = Vec::with_capacity(8 * metas.len());
        let mut dh_col = Vec::with_capacity(32 * metas.len());
        let mut ids_col = Vec::with_capacity(32 * metas.len());
        let mut buf = [0; MAX_PARENTS_LEN];
        let mut offset = self.parents_len;
        for (meta, count) in metas.iter().zip(counts) {
            if offset > ParentsAt::MAX_OFFSET {
                let full = io::Error::new(io::ErrorKind::FileTooLarge, "the file is full");
                return Err(self
                    .parents
                    .failed(FileOp::Fs(FsMethod::Append), full)
                    .into());
            }
            let at = ParentsAt { offset, count };
            parents_log.extend_from_slice(parents::encode(&meta.parents, &mut buf));
            par_col.extend_from_slice(&at.entry().to_le_bytes());
            gen_col.extend_from_slice(&meta.generation.to_le_bytes());
            dh_col.extend_from_slice(&meta.delta_hash);
            ids_col.extend_from_slice(&meta.id.0.0);
            offset = at.end();
        }
        self.parents.append(&parents_log, self.parents_len)?;
        self.pars.append(&par_col, first)?;
        self.gens.append(&gen_col, first)?;
        self.dhs.append(&dh_col, first)?;
        self.ids.append(&ids_col, first)?;
        self.len = first + bytes::to_u64(metas.len());
        self.parents_len = offset;
        Ok(first)
    }

    /// Makes [`Index::sync`] (also the sync a compaction starts with) flush the five files
    /// from up to `threads` threads at once (0: one per available core), at most one per file.
    /// A handle opens with 1: one file after another, in write order. [`crate::MetaStore`]
    /// gives the index of every write transaction its own parallelism, 5 unless set.
    pub fn set_parallelism(&mut self, threads: usize) {
        self.sync_threads = match threads {
            0 => thread::available_parallelism().map_or(1, NonZero::get),
            threads => threads,
        };
    }

    /// Flushes the five files to stable storage, one `sync_data` each. The writer calls it
    /// before it moves `journal.ckpt` past the records, which it does in batches, not per
    /// transaction (see [`crate::meta`]).
    ///
    /// With parallelism 1 ([`Index::set_parallelism`]) the syncs go one after another, in the
    /// order [`Index::append`] writes the files, and the first error stops them. With more,
    /// up to that many threads make them at once, each taking its share of the files in write
    /// order and stopping at its first error (one file each at 5); once every thread is done,
    /// the error of the first file in write order that failed comes back. A share whose thread
    /// cannot be spawned (the process is out of threads) is synced on the calling thread
    /// instead, so that this step never fails, or panics, for want of a thread. ext4 commits
    /// concurrent fsyncs together: five at once cost about two (docs/perf.md).
    ///
    /// In FORMAT 3 `facts.col` is the sixth file, synced with the five (W3).
    pub fn sync(&self) -> Result<(), StoreError> {
        let files = self.write_order();
        let fs = &self.fs;
        let sync_all = |share: &[&Path]| -> Result<(), IoFailure> {
            share.iter().try_for_each(|path| fs.sync_data(path))
        };
        let threads = self.sync_threads.min(files.len());
        if threads <= 1 {
            return Ok(sync_all(&files)?);
        }
        let results: Vec<Result<(), IoFailure>> = thread::scope(|scope| {
            let syncs: Vec<_> = files
                .chunks(files.len().div_ceil(threads))
                .map(|share| {
                    thread::Builder::new()
                        .spawn_scoped(scope, move || sync_all(share))
                        .map_err(|_| share)
                })
                .collect();
            syncs
                .into_iter()
                .map(|sync| match sync {
                    Ok(sync) => sync.join().unwrap_or_else(|panic| pass_on(panic)),
                    // No thread for this share: sync it here, in its place in write order.
                    Err(share) => sync_all(share),
                })
                .collect()
        });
        Ok(results.into_iter().collect::<Result<(), IoFailure>>()?)
    }

    /// Record `rec` as the files hold it: four `read_at`s of the columns, and one of
    /// `parents.log` if it has parents. A rec this handle does not count is
    /// [`StoreError::BadCall`] (the lookups never give one: they check the recs they read from a
    /// sorted view); parents off `parents.log` are [`StoreError::IndexCorrupt`]. Its parents are
    /// read where its `par.col` entry says, unchecked against the record before it: what verify
    /// compares, field by field, with the journal, so as to name the record that disagrees. A
    /// lookup by id reads the entry before it too, and checks the two agree
    /// ([`crate::MetaRead::changeset`]). [`Index::id`], [`Index::generation`] and
    /// [`Index::first_parent`] read one field of it.
    pub fn get(&self, rec: u64) -> Result<ChangesetMeta, StoreError> {
        self.check_counted(rec)?;
        let id = ChangesetId::new(ObjectId::new(self.ids.entry(rec)?));
        let at = ParentsAt::from_entry(u64::from_le_bytes(self.pars.entry(rec)?));
        self.record(rec, id, at)
    }

    /// Records `range` as [`Index::get`] reads each one, read in blocks: one `read_at` per
    /// [`super::READ_WINDOW`] entries of each column, and one of `parents.log` for each block
    /// whose records' parents fit in a window of [`super::READ_WINDOW`] parent ids (else one
    /// per record). A record past [`Index::len`] is [`StoreError::BadCall`]; a record whose
    /// `par.col` entry points off `parents.log` is [`StoreError::IndexCorrupt`] in that record's
    /// slot, while the others read on.
    pub(crate) fn get_range(
        &self,
        range: Range<u64>,
    ) -> Result<Vec<Result<ChangesetMeta, StoreError>>, StoreError> {
        if range.is_empty() {
            return Ok(Vec::new());
        }
        if range.start > range.end {
            return Err(StoreError::BadCall(format!(
                "range {}..{} starts past its end",
                range.start, range.end
            )));
        }
        self.check_counted(range.end - 1)?;
        let ids = self.ids.entries(range.start, range.end)?;
        let gens = self.gens.entries(range.start, range.end)?;
        let dhs = self.dhs.entries(range.start, range.end)?;
        let pars = self.pars.entries(range.start, range.end)?;
        let ids = ids.as_chunks::<32>().0;
        let gens = gens.as_chunks::<8>().0;
        let dhs = dhs.as_chunks::<32>().0;
        let pars = pars.as_chunks::<8>().0;
        let ats: Vec<ParentsAt> = pars
            .iter()
            .map(|entry| ParentsAt::from_entry(u64::from_le_bytes(*entry)))
            .collect();

        // When every valid record's parents in the range span at most READ_WINDOW parent ids,
        // one read of parents.log covers them all.
        let mut span: Option<(u64, u64)> = None;
        for &at in &ats {
            if at.count > 0 && at.lies_within(self.parents_len) {
                span = Some(match span {
                    Some((low, high)) => (low.min(at.offset), high.max(at.end())),
                    None => (at.offset, at.end()),
                });
            }
        }
        let window_bytes = super::READ_WINDOW * PARENT_LEN;
        let logged = match span.filter(|&(low, high)| high - low <= window_bytes) {
            Some((low, high)) => {
                let len = usize::try_from(high - low).expect("a window fits in usize");
                let mut buf = vec![0; len];
                self.parents.read_at(low, &mut buf).map_err(|e| {
                    if e.kind() == io::ErrorKind::UnexpectedEof {
                        StoreError::IndexCorrupt {
                            what: "a record's parents lie past the end of parents.log",
                        }
                    } else {
                        e.into()
                    }
                })?;
                Some((low, buf))
            }
            None => None,
        };

        let mut out = Vec::with_capacity(ids.len());
        for (i, &at) in ats.iter().enumerate() {
            let rec = range.start + bytes::to_u64(i);
            let id = ChangesetId::new(ObjectId::new(ids[i]));
            let generation = u64::from_le_bytes(gens[i]);
            let delta_hash = dhs[i];
            let parents = if !at.lies_within(self.parents_len) {
                out.push(Err(StoreError::IndexCorrupt {
                    what: "a record's parents lie off parents.log's parent boundaries or past its end",
                }));
                continue;
            } else if at.count == 0 {
                Vec::new()
            } else if let Some((low, ref buf)) = logged {
                let from = usize::try_from(at.offset - low).expect("within window");
                let to = usize::try_from(at.end() - low).expect("within window");
                buf[from..to]
                    .as_chunks::<32>()
                    .0
                    .iter()
                    .map(|p| ChangesetId::new(ObjectId::new(*p)))
                    .collect()
            } else {
                match parents::read(&self.parents, at, self.parents_len) {
                    Ok(parents) => parents,
                    Err(e @ StoreError::IndexCorrupt { .. }) => {
                        out.push(Err(e));
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            };
            out.push(Ok(ChangesetMeta {
                id,
                seq: rec,
                generation,
                delta_hash,
                parents,
            }));
        }
        Ok(out)
    }

    /// The record of changeset `id`, if this handle counts one: the rec [`Index::find`] gives,
    /// which holds `id`, with the record's other fields as [`Index::get`] reads them, but for its
    /// `par.col` entry, read with the one before it and checked against it, as
    /// [`Index::first_parent`] reads it: parents that do not start where the record before leaves
    /// off in `parents.log` are another record's, [`StoreError::IndexCorrupt`]. `ids.col` is not
    /// read again: the search compared `id` with it, or found `id` in it. What a snapshot's and a
    /// write transaction's lookups by id return.
    pub(crate) fn lookup(&self, id: ChangesetId) -> Result<Option<ChangesetMeta>, StoreError> {
        let Some(rec) = self.find(id)? else {
            return Ok(None);
        };
        let at = self.placed(rec)?;
        self.record(rec, id, at).map(Some)
    }

    /// Record `rec`, of changeset `id`, its parents at `at`: one `read_at` each of `gen.col` and
    /// `dh.col`, and one of `parents.log` if it has parents.
    fn record(
        &self,
        rec: u64,
        id: ChangesetId,
        at: ParentsAt,
    ) -> Result<ChangesetMeta, StoreError> {
        Ok(ChangesetMeta {
            id,
            seq: rec,
            generation: u64::from_le_bytes(self.gens.entry(rec)?),
            delta_hash: self.dhs.entry(rec)?,
            parents: parents::read(&self.parents, at, self.parents_len)?,
        })
    }

    /// The id of record `rec`: one `read_at` of `ids.col`, and nothing else. A rec this handle
    /// does not count is [`StoreError::BadCall`], as for [`Index::get`].
    pub fn id(&self, rec: u64) -> Result<ChangesetId, StoreError> {
        self.check_counted(rec)?;
        Ok(ChangesetId::new(ObjectId::new(self.ids.entry(rec)?)))
    }

    /// The generation of record `rec`: one `read_at` of `gen.col`, and nothing else. A rec this
    /// handle does not count is [`StoreError::BadCall`], as for [`Index::get`].
    pub fn generation(&self, rec: u64) -> Result<u64, StoreError> {
        self.check_counted(rec)?;
        Ok(u64::from_le_bytes(self.gens.entry(rec)?))
    }

    /// The first parent of record `rec`, `None` for a root: one `read_at` of its `par.col`
    /// entry and the one before it, then, if it has parents, one of the first 32 bytes of them
    /// in `parents.log`, and nothing else. A rec this handle does not count is
    /// [`StoreError::BadCall`], and parents off `parents.log` [`StoreError::IndexCorrupt`], as for
    /// [`Index::get`]: the entry is checked whole, though only its first parent is read. So are
    /// parents that do not start where the record before leaves off in `parents.log` (record 0's
    /// at 0): an entry out of that place points at another record's parents, as one flipped bit
    /// makes it do, and the entry after it no longer starts where it ends. Which of the two is
    /// wrong only the journal tells, so both records' lookups fail ([`Index::get`] reads them as
    /// they are, for verify).
    pub fn first_parent(&self, rec: u64) -> Result<Option<ChangesetId>, StoreError> {
        let at = self.placed(rec)?;
        // `parents::read` refuses parents that lie off `parents.log` before it reads any: an
        // entry that does is passed whole, for that refusal; any other, cut to its first parent.
        let first = if at.lies_within(self.parents_len) {
            ParentsAt {
                count: at.count.min(1),
                ..at
            }
        } else {
            at
        };
        Ok(parents::read(&self.parents, first, self.parents_len)?
            .first()
            .copied())
    }

    /// Where record `rec`'s parents lie, from its `par.col` entry, read with the entry before
    /// it (one `read_at` of both): they must start where that record's leave off in
    /// `parents.log`, as appends lay them out, record 0's at 0; else
    /// [`StoreError::IndexCorrupt`]. A rec this handle does not count is
    /// [`StoreError::BadCall`].
    fn placed(&self, rec: u64) -> Result<ParentsAt, StoreError> {
        self.check_counted(rec)?;
        // Before record 0 there is no entry: a zero one stands for it, its parents ending at 0.
        let mut bytes = [0; 16];
        match rec.checked_sub(1) {
            Some(before) => self.pars.read_at(before, &mut bytes)?,
            None => self.pars.read_at(rec, &mut bytes[8..])?,
        }
        let entries = bytes.as_chunks::<8>().0;
        let [before, at] =
            [entries[0], entries[1]].map(|entry| ParentsAt::from_entry(u64::from_le_bytes(entry)));
        if at.offset == before.end() {
            Ok(at)
        } else {
            Err(StoreError::IndexCorrupt {
                what: "a record's parents do not start where the record before it leaves off \
                       in parents.log",
            })
        }
    }

    /// The rec of changeset `id`, if the index holds it: a search of the id view's key
    /// column (one `read_at` per probe), which keeps the key it read at the bound it
    /// returns, so that no key is read twice ([`SortedView::lower_bound`]); then, if the view
    /// lacks it, a scan of the tail of `ids.col`, one `read_at` per 4,096 ids, up to the first
    /// that is `id`. The rec the view names is checked before it is returned, with one more
    /// `read_at`: the view must cover it (a view of m entries holds the recs `[0, m)`), and
    /// `ids.col` must hold `id` there, or the view's entry names another changeset's record, as a
    /// damaged or crafted `.rec` file makes it do; [`StoreError::IndexCorrupt`] either way, never
    /// another changeset's rec.
    ///
    /// In FORMAT 3 each run's id view is searched in turn, then the records past the last.
    pub fn find(&self, id: ChangesetId) -> Result<Option<u64>, StoreError> {
        let key = id.0.0;
        for pair in self.views.pairs() {
            let view = &pair.ids;
            if let (at, Some(found)) = view.lower_bound_with_key(&key)?
                && found == key
            {
                let rec = covered_by(view, view.rec_at(at)?)?;
                return holding(&self.ids, rec, |held| *held == key).map(Some);
            }
        }
        // The tail, a window at a time: no read takes more than READ_WINDOW ids.
        let tail = self.views.end(ViewName::Ids);
        self.ids.scan(tail, self.len, |first, probes| {
            match probes.iter().position(|probe| *probe == key) {
                Some(i) => ControlFlow::Break(first + bytes::to_u64(i)),
                None => ControlFlow::Continue(()),
            }
        })
    }

    /// The recs, ascending, of the changesets whose ids start with `prefix_nibbles`, 1 to 64
    /// hex digits of either case; an odd count compares the last digit with the high half of
    /// its byte. Anything else is [`StoreError::BadPrefix`]. At most 4,096 of them
    /// (`MAX_LOOKUP_HITS`): [`Index::find_prefix_hits`] says whether more matched.
    pub fn find_prefix(&self, prefix_nibbles: &str) -> Result<Vec<u64>, StoreError> {
        self.find_prefix_hits(prefix_nibbles).map(|hits| hits.recs)
    }

    /// [`Index::find_prefix`], saying whether the answer was cut at 4,096 recs. A lower-bound
    /// search of the id view, a forward scan of its keys while they match, one read of their
    /// recs, and a scan of the tail of `ids.col`, each read of at most 4,096 entries.
    pub fn find_prefix_hits(&self, prefix_nibbles: &str) -> Result<LookupHits, StoreError> {
        let prefix = Prefix::parse(prefix_nibbles)?;
        self.find_all(ViewName::Ids, &self.ids, &prefix.low, |key| {
            prefix.matches(key)
        })
    }

    /// The recs, ascending, of the changesets whose delta hash is `dh`: changesets that make
    /// the same change on different bases, as a rebase does onto an upstream that left the files
    /// the change touches alone (a delta's put names the file's blob after the change, so an
    /// upstream edit elsewhere in that file changes the hash). At most 4,096 of them, as for
    /// [`Index::find_prefix`]: [`Index::find_delta_hash_hits`] says whether more matched.
    pub fn find_delta_hash(&self, dh: &[u8; 32]) -> Result<Vec<u64>, StoreError> {
        self.find_delta_hash_hits(dh).map(|hits| hits.recs)
    }

    /// [`Index::find_delta_hash`], saying whether the answer was cut at 4,096 recs. Searched like
    /// [`Index::find_prefix_hits`], in the delta-hash view and the tail of `dh.col`.
    pub fn find_delta_hash_hits(&self, dh: &[u8; 32]) -> Result<LookupHits, StoreError> {
        self.find_all(ViewName::DeltaHash, &self.dhs, dh, |key| key == dh)
    }

    /// The recs, ascending, of up to [`MAX_LOOKUP_HITS`] records whose key `matches` accepts,
    /// the keys it accepts being a run in key order that starts at `low` or after it: that run of
    /// `view`, from a lower-bound search, one read of its recs, and a scan of the tail of
    /// `column`, a window at a time. Each rec of the run is checked against what the view covers
    /// ([`covered_by`]) and against `column`, one `read_at` each, which must hold a key `matches`
    /// accepts there ([`holding`]); and no rec may come twice, since a view names each record it
    /// covers once: [`StoreError::IndexCorrupt`] otherwise. More matches than the cap cut the
    /// answer, and it says so: the view's first in key order are kept, then the tail's in rec
    /// order, and the tail is not read once the view's run fills the cap. In FORMAT 3 the views
    /// `name` of the runs are read in record order, the cap counted across them.
    fn find_all(
        &self,
        name: ViewName,
        column: &AppendOnlyColumn<32>,
        low: &[u8; 32],
        matches: impl Fn(&[u8; 32]) -> bool,
    ) -> Result<LookupHits, StoreError> {
        // 1. Each view's run, read one key past what the cap leaves: a longer run is cut there.
        let cap = bytes::to_u64(MAX_LOOKUP_HITS);
        let mut recs = Vec::new();
        let mut cut = false;
        for pair in self.views.pairs() {
            let view = pair.view(name);
            let room = cap - bytes::to_u64(recs.len());
            let start = view.lower_bound(low)?;
            let end = view.run_end(start, room + 1, &matches)?;
            let kept = (end - start).min(room);
            let found = view.recs(start..start + kept)?;
            for &rec in &found {
                holding(column, covered_by(view, rec)?, &matches)?;
            }
            recs.extend(found);
            if end - start > kept {
                cut = true;
                break;
            }
        }
        recs.sort_unstable();
        if recs.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(StoreError::IndexCorrupt {
                what: "a sorted view names a record twice",
            });
        }
        if cut {
            return Ok(LookupHits::new(recs, true));
        }

        // 2. The tail's recs follow in order (the views' lie below their end, theirs at or past
        //    it), until a match finds the cap full.
        let cut = column.scan(self.views.end(name), self.len, |first, keys| {
            for (rec, key) in (first..).zip(keys) {
                if !matches(key) {
                    continue;
                }
                if recs.len() == MAX_LOOKUP_HITS {
                    return ControlFlow::Break(());
                }
                recs.push(rec);
            }
            ControlFlow::Continue(())
        })?;
        Ok(LookupHits::new(recs, cut.is_some()))
    }

    /// Merges the unsorted tail into both sorted views, so that they cover every record, and
    /// returns how many records they cover. The caller must hold [`crate::MetaLock`]; it
    /// decides when to compact ([`Index::COMPACT_THRESHOLD`]).
    ///
    /// Catches up first, as [`Index::repair_tail`] does. With nothing to merge it writes
    /// nothing. Otherwise it syncs the five files (a view must not cover records that a power
    /// loss could take back), then for each view whose records it does not all cover: sorts
    /// the tail's (key, rec) pairs, read from the column with one `read_at`, with
    /// `sort_unstable`; merges them with the old view, read a block at a time, into
    /// `sorted/<name>.tmp`, written with plain appends a block at a time; syncs the temp
    /// files; and renames them into place, `ids.key`, `ids.rec`, `dh.key`, `dh.rec`, each
    /// rename made durable before the next. A crash leaves each view old or new, which
    /// readers handle and which the next compaction finishes: compaction is idempotent.
    ///
    /// A FORMAT 3 index has no compaction ([`StoreError::BadCall`]): its runs are built outside
    /// the writer lock (`MetaStore::step_views`).
    pub fn compact(&mut self) -> Result<u64, StoreError> {
        if self.layout.format() == StoreFormat::V3 {
            return Err(StoreError::BadCall(
                "a FORMAT 3 index does not compact: MetaStore::step_views builds its runs".into(),
            ));
        }
        self.catch_up()?;
        self.rebuild_views()?;
        Ok(self.sorted_count())
    }

    /// Brings the files to a clean end after a crash, and this handle up to date with them;
    /// returns how many records were dropped. What a writer calls, holding
    /// [`crate::MetaLock`], before it replays the journal into the index.
    ///
    /// - A crash in the middle of an append leaves the records in some files and not in
    ///   others, perhaps only some of them in the file it was writing, as it leaves a single
    ///   record (`ids.col` is written last, `parents.log` first; with power lost before a
    ///   sync, any of them can lag). A power loss can also keep a file's length and lose the
    ///   bytes of records past `journal.ckpt` (zeros in their place, or in the first sector of
    ///   them only), which the journal then does not vouch for. Every column is cut to the
    ///   records that all five files hold whole and the journal vouches for, and `parents.log`
    ///   to the end of the last such record's parents (its `par.col` entry says where). The
    ///   records cut, counted as slots of the longest column, are returned: their journal
    ///   frames lie past `journal.ckpt`, since the checkpoint moves only after
    ///   [`Index::sync`], so replay appends them again.
    /// - A crash in the middle of a compaction's renames leaves the views out of step: the
    ///   compaction is run again.
    ///
    /// Files that hold fewer whole records than this handle counts, or than the sorted views
    /// cover, are damaged rather than torn: [`StoreError::IndexCorrupt`], and nothing is cut.
    /// (A handle opened after such damage counts only what is whole; the journal, not the
    /// index, can tell it records are missing.)
    ///
    /// Records it keeps may be ones a crashed writer appended and never synced: sync before
    /// moving `journal.ckpt` past them.
    pub fn repair_tail(&mut self) -> Result<u64, StoreError> {
        self.repair_tail_vouched_by(None)
            .map(|repair| repair.dropped)
    }

    /// [`Index::repair_tail`], with `past`, the frames past the checkpoint that this handle
    /// opened with ([`Index::open_with_past`]), vouching for the records it does not count, in
    /// place of a read of the journal of its own: what a write transaction calls right after it
    /// opened the index, holding [`crate::MetaLock`], so that the journal is as it read it.
    /// Returns what it repaired: the records it dropped, and whether it finished a compaction.
    pub(crate) fn repair_tail_with(&mut self, past: &[Frame]) -> Result<IndexRepair, StoreError> {
        self.repair_tail_vouched_by(Some(past))
    }

    fn repair_tail_vouched_by(
        &mut self,
        past: Option<&[Frame]>,
    ) -> Result<IndexRepair, StoreError> {
        let dropped = self.catch_up_vouched_by(past)?;
        if let Some(facts) = &mut self.facts {
            facts.repair()?;
        }
        let views_rebuilt = !self.views.in_step();
        if views_rebuilt {
            self.rebuild_views()?;
        }
        Ok(IndexRepair {
            dropped,
            views_rebuilt,
        })
    }

    /// Cuts the index back to its first `records` records, or to as many as the sorted views
    /// cover if that is more, and returns how many it keeps; a handle that counts no more
    /// than that cuts nothing. What a writer whose [`Index::sync`] failed calls, holding
    /// [`crate::MetaLock`] (see [`crate::meta`]): pages whose writeback failed may be lost
    /// even though a later sync succeeds, so the records past the checkpoint are cut, and
    /// replay appends them again from the journal. The views' records were synced before the
    /// views were written, and a view must not cover records the columns lack.
    ///
    /// The files are cut in the reverse of the write order, `ids.col` first, each cut synced
    /// ([`FsOps::truncate`]), so that a crash in the middle leaves a torn tail for
    /// [`Index::repair_tail`] to cut the rest of; this handle counts only the records kept
    /// from before the first cut.
    ///
    /// Another handle that counted records cut, opened before the cut (a reader's snapshot,
    /// verify), then fails with an I/O error (`UnexpectedEof`), never with wrong data: on
    /// [`Index::get`] of a record cut, on every [`Index::find`] that its sorted view misses and
    /// whose id the tail does not hold in a window of 4,096 before the cut (the scan of the tail
    /// reads past the new end), and on every [`Index::find_prefix`] and
    /// [`Index::find_delta_hash`] that the cap does not cut within the view. A
    /// [`crate::MetaStore::read`] whose handle opened before the cut fails the same way while it
    /// builds its snapshot. A handle opened after the cut, and
    /// so a new snapshot, reads the index as cut, the journal's frames over it. A handle that
    /// opens while the cut is made, its files measured before it and read after, counts every
    /// record the checkpoint passed or the sorted views cover, which the cut keeps, and of the
    /// others only those it still finds whole that the journal vouches for (where the journal
    /// cannot vouch, those the cut keeps, counted by their lengths), and fails as one opened
    /// before the cut does only if the files are cut again meanwhile: it never counts fewer.
    ///
    /// In FORMAT 3 the floor is what `journal3.ckpt` has passed rather than what the runs cover,
    /// which may be less: a step builds its runs from the records below the checkpoint without
    /// the lock, so no cut may reach them (the FORMAT 3 design §2.5 rule 4). `facts.col` is cut
    /// first, back to the rows the checkpoint passed, whatever `records` says.
    pub fn truncate_to(&mut self, records: u64) -> Result<u64, StoreError> {
        let (floor, fact_floor) = self.floor()?;
        if let Some(facts) = &mut self.facts {
            facts.truncate_to(fact_floor)?;
        }
        let keep = records.max(floor);
        if keep >= self.len {
            return Ok(self.len);
        }
        // The parents of the records kept end where the last one's par.col entry says.
        let parents_len = match keep.checked_sub(1) {
            Some(last) => ParentsAt::from_entry(u64::from_le_bytes(self.pars.entry(last)?)).end(),
            None => 0,
        };
        (self.len, self.parents_len) = (keep, parents_len);
        // Every length first, then the cuts.
        let [ids, dhs, gens, pars, parents] = [
            self.ids.len()?,
            self.dhs.len()?,
            self.gens.len()?,
            self.pars.len()?,
            self.parents.len()?,
        ];
        self.ids.truncate(ids, keep)?;
        self.dhs.truncate(dhs, keep)?;
        self.gens.truncate(gens, keep)?;
        self.pars.truncate(pars, keep)?;
        self.parents.truncate(parents, parents_len)?;
        Ok(keep)
    }

    /// Reopens the sorted views (another handle may have compacted since this one opened
    /// them) and repairs the columns; returns how many records were dropped. On an error the
    /// handle is left as it was.
    ///
    /// [`Index::append_batch`] and [`Index::compact`] drop the count: in a write transaction
    /// they run after [`Index::repair_tail_with`], under the same lock, and find nothing to cut,
    /// so what a write repaired is that call's to report ([`crate::Recovered`]).
    fn catch_up(&mut self) -> Result<u64, StoreError> {
        self.catch_up_vouched_by(None)
    }

    /// [`Index::catch_up`], `past` vouching for the records this handle does not count, if
    /// given (see [`Index::repair_tail_with`]); else a read of the journal of its own.
    fn catch_up_vouched_by(&mut self, past: Option<&[Frame]>) -> Result<u64, StoreError> {
        let views = open_views(&self.layout, &self.fs)?;
        let (whole, dropped) = self.repair_files(&views, past)?;
        (self.len, self.parents_len) = (whole.records, whole.parents_len);
        self.views = views;
        Ok(dropped)
    }

    /// Rebuilds each sorted view that does not cover every record (see [`Index::compact`]):
    /// FORMAT 1's and 2's, of `meta/sorted/`.
    fn rebuild_views(&mut self) -> Result<(), StoreError> {
        let first = self.views.first();
        let ids_stale = first.ids.len() < self.len;
        let dh_stale = first.dh.len() < self.len;
        if !ids_stale && !dh_stale {
            return Ok(());
        }
        self.sync()?;
        let mut rebuilds = Vec::with_capacity(2);
        if ids_stale {
            rebuilds.push(Rebuild {
                view: ViewName::Ids,
                old: &first.ids,
                tail: sorted_tail(&self.ids, first.ids.len(), self.len)?,
            });
        }
        if dh_stale {
            rebuilds.push(Rebuild {
                view: ViewName::DeltaHash,
                old: &first.dh,
                tail: sorted_tail(&self.dhs, first.dh.len(), self.len)?,
            });
        }
        sorted::rebuild(&self.fs, &self.sorted_dir, &rebuilds)?;
        let views = Views::open(&self.fs, &self.sorted_dir)?;
        views.check_within(self.len)?;
        self.views = views;
        Ok(())
    }

    /// Cuts the files back to the records that all five hold whole, and returns those, with
    /// how many record slots were cut from the longest column; the caller makes them this
    /// handle's count. Checks first, and cuts nothing if the files hold fewer whole records
    /// than this handle counts (no crash and no writer cuts a whole record, so the files are
    /// damaged) or than `views` cover: [`StoreError::IndexCorrupt`]. `past` is as
    /// [`Index::catch_up_vouched_by`] takes it.
    fn repair_files(
        &self,
        views: &Views,
        past: Option<&[Frame]>,
    ) -> Result<(Whole, u64), StoreError> {
        let whole = self.whole_of(self.lens()?, past)?;
        if whole.records < self.len {
            return Err(StoreError::IndexCorrupt {
                what: "records this handle counted are no longer whole in every index file",
            });
        }
        views.check_within(whole.records)?;
        let [parents, pars, gens, dhs, ids] = whole.lens;
        let records = whole.records;
        // Cut in the reverse of the write order, so that ids.col goes first.
        let dropped = [
            self.ids.truncate(ids, records)?,
            self.dhs.truncate(dhs, records)?,
            self.gens.truncate(gens, records)?,
            self.pars.truncate(pars, records)?,
        ];
        self.parents.truncate(parents, whole.parents_len)?;
        Ok((whole, dropped.into_iter().max().unwrap_or(0)))
    }

    /// The five files' lengths, one `fstat` each, in write order: `parents.log`, `par.col`,
    /// `gen.col`, `dh.col`, `ids.col`. Measured from `ids.col` on: append writes it last, so
    /// with no power lost a record it holds is whole in the files measured after it.
    fn lens(&self) -> Result<[u64; 5], StoreError> {
        let ids = self.ids.len()?;
        let dhs = self.dhs.len()?;
        let gens = self.gens.len()?;
        let pars = self.pars.len()?;
        let parents = self.parents.len()?;
        Ok([parents, pars, gens, dhs, ids])
    }

    /// What the files hold whole, judged from `lens`, their lengths as [`Index::lens`] measured
    /// them; from the journal past its checkpoint, for the records this handle does not count
    /// (those it counts were vouched for when it counted them, or it appended them itself, from
    /// the journal); and from the `par.col` entry of the last record left. `past`, if given, is
    /// the frames past the checkpoint, read after `lens` were measured, to vouch with
    /// ([`Index::vouched_with`]); `None` reads them ([`Index::vouched`]).
    fn whole_of(&self, lens: [u64; 5], past: Option<&[Frame]>) -> Result<Whole, StoreError> {
        let [parents, pars, gens, dhs, ids] = lens;
        // The minimum covers a power loss as well, as far as lengths go; the journal vouches
        // for the bytes.
        let records = AppendOnlyColumn::<32>::whole(ids)
            .min(AppendOnlyColumn::<32>::whole(dhs))
            .min(AppendOnlyColumn::<8>::whole(gens))
            .min(AppendOnlyColumn::<8>::whole(pars));
        let mut records = match past {
            _ if records <= self.len => records,
            Some(frames) => self.vouched_with(records, frames, parents, None)?,
            None => self.vouched(records, parents)?,
        };
        let parents_len = loop {
            let Some(last) = records.checked_sub(1) else {
                break 0;
            };
            let at = ParentsAt::from_entry(u64::from_le_bytes(self.pars.entry(last)?));
            if !at.offset.is_multiple_of(PARENT_LEN) {
                return Err(StoreError::IndexCorrupt {
                    what: "a record's parents lie off parents.log's parent boundaries",
                });
            }
            if at.end() <= parents {
                break at.end();
            }
            records = last; // parents.log lacks some of its parents
        };
        Ok(Whole {
            records,
            parents_len,
            lens,
        })
    }

    /// [`Index::vouched_with`] the frames past the journal's checkpoint, read on handles of
    /// its own, not through this index's [`FsOps`]; `parents_file_len` is the length of
    /// `parents.log`. Records the sorted views cover were synced before the views were
    /// written: with no record past them, nothing is read. With no journal to read (an index
    /// on its own), a checkpoint that does not read (or, FORMAT 2, that its entry disagrees
    /// with), or a journal that is damaged, the records are counted by their lengths ([`Index::by_length`]): that damage is the
    /// journal's, which verify reports. Any other error reading them is returned.
    fn vouched(&self, records: u64, parents_file_len: u64) -> Result<u64, StoreError> {
        if records <= self.views.covered() {
            return Ok(records);
        }
        let journal = match Journal::open(&self.layout, Arc::new(RealFs)) {
            Ok(journal) => journal,
            Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                return self.by_length(records);
            }
            Err(e) => return Err(e),
        };
        let ckpt = match journal.ckpt() {
            Ok(ckpt) => ckpt,
            Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::InvalidData => {
                return self.by_length(records);
            }
            // A FORMAT 2 checkpoint its entry disagrees with: the journal's damage too.
            Err(StoreError::JournalCorrupt { .. }) => return self.by_length(records),
            Err(e) => return Err(e),
        };
        let frames = match journal.tail_frames_from(ckpt) {
            Ok(frames) => frames,
            Err(StoreError::JournalCorrupt { .. }) => return self.by_length(records),
            Err(e) => return Err(e),
        };
        self.vouched_with(records, &frames, parents_file_len, Some(&journal))
    }

    /// How many of the first `records` records, those the five files hold by their lengths,
    /// `frames`, the journal's frames past its checkpoint, vouch for: every one before the
    /// checkpoint (synced before it moved past them) or that the sorted views cover (synced
    /// before the views were written), and of the others the run that are the changesets of
    /// `frames`, in order and field by field, each one's parents where the record before it
    /// leaves off in `parents.log` (`parents_file_len` long). The records past the checkpoint
    /// were appended without a sync: a power loss can keep a file's length and lose their bytes
    /// (zeros in their place), or lose the first sector they lie in and keep a later one. The
    /// first such record, and every one after it, holds nothing the journal vouches for: no
    /// handle counts them, a reader's snapshot reads their changesets from the journal, and
    /// [`Index::repair_tail`] cuts them for replay to append the journal's in their place.
    ///
    /// With no record past the sorted views, nothing is read. The records past the checkpoint
    /// start after the last changeset before it. Where the index holds one of the changesets
    /// past it among its last records, that record's place says where; only otherwise is the
    /// journal read back from the checkpoint to its last changeset, on `journal` or on a handle
    /// of its own (not through this index's [`FsOps`]), and a damaged frame there counts the
    /// records by their lengths ([`Index::by_length`]), as an index lacking the last changeset
    /// before the checkpoint does.
    ///
    /// A writer may cut records past the checkpoint after `records` were measured (a failed
    /// sync's [`Index::truncate_to`], or a repair after a power loss), but never one before it,
    /// nor one the sorted views cover: where those records start is looked for in what
    /// `ids.col` holds then ([`held_entries`]), so a cut never makes the count fall short of the
    /// records the checkpoint passed or the views cover, and records cut vouch for nothing.
    fn vouched_with(
        &self,
        records: u64,
        frames: &[Frame],
        parents_file_len: u64,
        journal: Option<&Journal>,
    ) -> Result<u64, StoreError> {
        if records <= self.views.covered() {
            return Ok(records);
        }
        let past = replay::changesets(frames);
        let Some(first_frame) = frames.first().filter(|_| !past.is_empty()) else {
            return Ok(records); // no changeset past the checkpoint: no record past it either
        };
        // The records the sorted views cover count, whatever a writer has cut past them since
        // `records` were measured: they may lie past the checkpoint (a compaction's checkpoint
        // failed after it, or moved after the checkpoint was read), and no cut takes them.
        let count_from = |first: u64| -> Result<u64, StoreError> {
            let vouched = self.vouched_from(first, records, &past, parents_file_len)?;
            Ok(vouched.max(self.views.covered()))
        };
        if let Some(first) = self.first_past_by_id(&past, records)? {
            return count_from(first);
        }
        // None of them among its last records: none is materialized yet, a power loss zeroed
        // their ids, or a writer has cut them since. The last changeset before the checkpoint
        // says where they start, which the index holds among its last `past + 1` records (it
        // holds no more than `past` past the checkpoint), and which no cut takes.
        let opened;
        let journal = match journal {
            Some(journal) => journal,
            None => match Journal::open(&self.layout, Arc::new(RealFs)) {
                Ok(journal) => {
                    opened = journal;
                    &opened
                }
                Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                    return self.by_length(records);
                }
                Err(e) => return Err(e),
            },
        };
        let last = match last_changeset_before(journal, first_frame.seq) {
            Ok(last) => last,
            Err(StoreError::JournalCorrupt { .. }) => return self.by_length(records),
            Err(e) => return Err(e),
        };
        let first = match last {
            None => 0,
            Some(last) => {
                let from = records.saturating_sub(bytes::to_u64(past.len()) + 1);
                let window = held_entries(&self.ids, from, records)?;
                let at = window
                    .as_chunks::<32>()
                    .0
                    .iter()
                    .position(|id| *id == last.0.0);
                match at {
                    Some(at) => from + bytes::to_u64(at) + 1,
                    // The index lacks records the checkpoint passed: damage, which verify
                    // reports against the journal.
                    None => return self.by_length(records),
                }
            }
        };
        count_from(first)
    }

    /// Where the records past the checkpoint start, if the index holds one of `past`, the
    /// changesets past it, among its last `past` records, as far as `ids.col` holds them now
    /// ([`held_entries`]): that record's rec less its place among them. `None` if it holds none
    /// of them there: none is materialized yet (a reader that came between a writer's frame and
    /// its materialization, or a writer that crashed there), a power loss zeroed their ids, or
    /// a writer has cut them since `records` were measured.
    fn first_past_by_id(
        &self,
        past: &[ChangesetRecord<'_>],
        records: u64,
    ) -> Result<Option<u64>, StoreError> {
        let from = records.saturating_sub(bytes::to_u64(past.len()));
        let window = held_entries(&self.ids, from, records)?;
        let window = window.as_chunks::<32>().0;
        for (place, changeset) in past.iter().enumerate() {
            if let Some(at) = window.iter().position(|probe| *probe == changeset.id.0.0) {
                return Ok((from + bytes::to_u64(at)).checked_sub(bytes::to_u64(place)));
            }
        }
        Ok(None)
    }

    /// `first` plus how many of the records from `first` up to `records` are `past`, the
    /// changesets past the checkpoint, in order: id, generation, delta hash, and parents, which
    /// start where the record before leaves off in `parents.log` (`parents_file_len` long). One
    /// read of each column, and one of `parents.log` for the parents of them all.
    fn vouched_from(
        &self,
        first: u64,
        records: u64,
        past: &[ChangesetRecord<'_>],
        parents_file_len: u64,
    ) -> Result<u64, StoreError> {
        let end = records.min(first + bytes::to_u64(past.len()));
        let columns = (
            read_or_cut(&self.ids, first, end)?,
            read_or_cut(&self.gens, first, end)?,
            read_or_cut(&self.dhs, first, end)?,
            read_or_cut(&self.pars, first, end)?,
        );
        let (Some(ids), Some(gens), Some(dhs), Some(pars)) = columns else {
            return Ok(first);
        };
        let start = match first.checked_sub(1) {
            Some(before) => {
                ParentsAt::from_entry(u64::from_le_bytes(self.pars.entry(before)?)).end()
            }
            None => 0,
        };
        let (ids, gens) = (ids.as_chunks::<32>().0, gens.as_chunks::<8>().0);
        let (dhs, pars) = (dhs.as_chunks::<32>().0, pars.as_chunks::<8>().0);
        let past = &past[..ids.len()];
        // The parents the journal gives them lie back to back from `start`: one read of as much
        // of them as parents.log holds.
        let wanted: u64 = past
            .iter()
            .map(|changeset| PARENT_LEN * bytes::to_u64(changeset.parents.len()))
            .sum();
        let held = parents_file_len.saturating_sub(start).min(wanted);
        let logged = read_or_cut(&self.parents, start, start + held)?.unwrap_or_default();
        let mut next = start;
        for (i, want) in past.iter().enumerate() {
            let at = ParentsAt::from_entry(u64::from_le_bytes(pars[i]));
            let from = usize::try_from(next - start).unwrap_or(usize::MAX);
            let len = usize::try_from(PARENT_LEN * bytes::to_u64(want.parents.len()))
                .unwrap_or(usize::MAX);
            let parents_there = logged.get(from..).and_then(|rest| rest.get(..len));
            let vouched = ids[i] == want.id.0.0
                && u64::from_le_bytes(gens[i]) == want.generation
                && dhs[i] == *want.delta_hash
                && at.offset == next
                && usize::from(at.count) == want.parents.len()
                && parents_there.is_some_and(|there| {
                    (there.as_chunks::<32>().0.iter())
                        .zip(want.parents)
                        .all(|(there, parent)| *there == parent.0.0)
                });
            if !vouched {
                return Ok(first + bytes::to_u64(i));
            }
            next = at.end();
        }
        Ok(end)
    }

    /// The first `records` records, counted by their lengths: what vouching falls back to when
    /// the journal cannot vouch for them (there is none to read, or it is damaged: that damage
    /// is the journal's, which verify reports). They must keep `par.col`'s layout all the same:
    /// each record's parents start in `parents.log` where the record before it leaves off (a
    /// record with no parents points where the next one's parents start), record 0's at 0. A
    /// power loss may have zeroed the records past the checkpoint, and a zeroed entry says "no
    /// parents, at 0": taken for the last record's, it would end `parents.log` before the
    /// parents of the records before it, which a writer's [`Index::repair_tail`] would then
    /// cut. So the records past those this handle counts and the sorted views cover (vouched
    /// for, or synced before the views were written) are checked, with one read of their
    /// `par.col` entries and the one before them: a record out of that layout is
    /// [`StoreError::IndexCorrupt`].
    ///
    /// A writer may cut the records past the checkpoint after `records` were measured (a failed
    /// sync's [`Index::truncate_to`], or a repair after a power loss), never one the checkpoint
    /// passed nor one the sorted views cover. So the entries are read as `par.col` holds them
    /// when they are read ([`held_entries`]: measured again after a short read), and the count
    /// is of the records the cut keeps: those `par.col` still holds, and of them no more than
    /// `ids.col`, which a cut takes first, holds once they are read. A count below the records
    /// this handle counts or the views cover is no cut but damage, which the callers report
    /// ([`StoreError::IndexCorrupt`]). As the vouched count does, it fails with an I/O error
    /// (`UnexpectedEof`) only if the files are cut again meanwhile.
    fn by_length(&self, records: u64) -> Result<u64, StoreError> {
        let trusted = self.len.max(self.views.covered());
        if trusted >= records {
            return Ok(records);
        }
        let from = trusted.saturating_sub(1);

        // 1. The entries, a window at a time, noting the first out of layout. Where the record
        //    before the first one checked leaves off: at 0 before record 0, else the first
        //    entry read says.
        let mut next = (trusted == 0).then_some(0);
        let mut bad = None;
        let end = held_scan(&self.pars, from, records, |first, entries| {
            for (rec, entry) in (first..).zip(entries) {
                let at = ParentsAt::from_entry(u64::from_le_bytes(*entry));
                if next.is_some_and(|next| at.offset != next) {
                    bad.get_or_insert(rec);
                }
                next = Some(at.end());
            }
        })?;

        // 2. What the cut keeps: the records par.col holds, bounded by ids.col measured after
        //    it. Only an entry out of layout among them is damage.
        let ids = AppendOnlyColumn::<32>::whole(self.ids.len()?);
        let held = end.min(ids);
        if bad.is_some_and(|bad| bad < held) {
            return Err(StoreError::IndexCorrupt {
                what: "a record's parents do not start where the record before it leaves off \
                       in parents.log",
            });
        }
        Ok(held)
    }

    /// The fewest records [`Index::truncate_to`] keeps: what the sorted views cover; in FORMAT 3
    /// what `journal3.ckpt` has passed (read on a journal handle of its own). With it, the fact
    /// rows the checkpoint passed (0 below FORMAT 3).
    fn floor(&self) -> Result<(u64, u64), StoreError> {
        match self.layout.format() {
            StoreFormat::V1 | StoreFormat::V2 => Ok((self.views.covered(), 0)),
            StoreFormat::V3 => {
                let journal = Journal::open(&self.layout, Arc::new(RealFs))?;
                let ckpt = journal.ckpt3()?;
                Ok((ckpt.records.max(self.views.covered()), ckpt.fact_rows))
            }
        }
    }

    /// Refuses a rec this handle does not count: [`StoreError::BadCall`], since the lookups
    /// never give one (they check the recs they read from a sorted view).
    fn check_counted(&self, rec: u64) -> Result<(), StoreError> {
        if rec < self.len {
            Ok(())
        } else {
            Err(StoreError::BadCall(format!(
                "rec {rec} is past the index's {} records",
                self.len
            )))
        }
    }

    /// Whether the files end exactly where this handle's records do: five `fstat`s.
    fn ends_where_counted(&self) -> Result<bool, IoFailure> {
        #[cfg(test)]
        tail_checks::count();

        Ok(self.parents.holds(self.parents_len)?
            && self.pars.holds(self.len)?
            && self.gens.holds(self.len)?
            && self.dhs.holds(self.len)?
            && self.ids.holds(self.len)?)
    }

    /// The five files in the order [`Index::append`] writes them, then FORMAT 3's `facts.col`,
    /// which replay appends after them.
    fn write_order(&self) -> Vec<&Path> {
        let mut files = vec![
            self.parents.path(),
            self.pars.path(),
            self.gens.path(),
            self.dhs.path(),
            self.ids.path(),
        ];
        files.extend(self.facts.as_ref().map(FactRows::path));
        files
    }

    /// Appends the rows of the facts of `frames` that `facts.col` lacks (FORMAT 3; nothing in
    /// the others): replay's, after the frames' changesets. The caller holds [`crate::MetaLock`].
    pub(crate) fn append_facts(&mut self, frames: &[Frame]) -> Result<(), StoreError> {
        match &mut self.facts {
            Some(facts) => facts.append(frames),
            None => Ok(()),
        }
    }

    /// How many fact rows it counts; 0 below FORMAT 3.
    pub(crate) fn fact_rows(&self) -> u64 {
        self.facts.as_ref().map_or(0, FactRows::len)
    }

    /// How many of them no fact run covers.
    pub(crate) fn fact_tail(&self) -> u64 {
        self.facts.as_ref().map_or(0, FactRows::tail_len)
    }

    /// Where the last fact row it counts ends in the journal (0 with none): the facts of the
    /// frames from there on are a snapshot's to add.
    pub(crate) fn facts_end(&self) -> u64 {
        self.facts.as_ref().map_or(0, FactRows::end)
    }

    /// How many facts its lookups have read from the journal.
    #[cfg(test)]
    pub(crate) fn fact_reads(&self) -> u64 {
        self.facts.as_ref().map_or(0, FactRows::reads)
    }

    /// The facts whose `side` is `key`, in row order ([`FactRows::find`]); none below FORMAT 3.
    pub(crate) fn find_facts(&self, side: Side, key: &[u8; 32]) -> Result<Vec<Fact>, StoreError> {
        let Some(facts) = &self.facts else {
            return Ok(Vec::new());
        };
        let found = facts.find(side, key)?;
        Ok(found.into_iter().map(|(_, fact)| fact).collect())
    }
}

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Index")
            .field("sorted_dir", &self.sorted_dir)
            .field("len", &self.len)
            .field("parents_len", &self.parents_len)
            .field("views", &self.views)
            .field("sync_threads", &self.sync_threads)
            .finish_non_exhaustive()
    }
}

/// `rec`, read from `view`, if the view covers it: a view of m entries holds the recs `[0, m)`
/// (a run's section the run's records), so a rec past them is damage (a bit flipped in a `.rec`
/// file), never a record to read. It would point into another view, the unsorted tail (another
/// changeset's record) or past the index's end. The same rule as a compaction's when it merges
/// the view; an in-memory comparison, no read. A wrong rec within them is [`holding`]'s to find.
fn covered_by<const K: usize>(view: &SortedView<K>, rec: u64) -> Result<u64, StoreError> {
    if view.covers(rec) {
        Ok(rec)
    } else {
        Err(StoreError::IndexCorrupt {
            what: "a sorted view points at a record it does not cover",
        })
    }
}

/// `rec`, which a sorted view names under a key that `matches` accepts, if `column`, the column
/// the view sorts, holds such a key at it: one `read_at` of its entry. Else the view's entry
/// names a record of another key, which no crash leaves (a compaction writes a view from the
/// columns, synced first, and renames it into place whole): damage, or a crafted `.rec` file,
/// [`StoreError::IndexCorrupt`], never a record to answer with.
fn holding(
    column: &AppendOnlyColumn<32>,
    rec: u64,
    matches: impl Fn(&[u8; 32]) -> bool,
) -> Result<u64, StoreError> {
    if matches(&column.entry(rec)?) {
        Ok(rec)
    } else {
        Err(StoreError::IndexCorrupt {
            what: "a sorted view's entry names a record that holds another key",
        })
    }
}

/// The entries `[from, to)` of `column`; `None` if the file is shorter now than when it was
/// measured (a writer cut what it found torn): records that are gone vouch for nothing.
fn read_or_cut<const W: usize>(
    column: &AppendOnlyColumn<W>,
    from: u64,
    to: u64,
) -> Result<Option<Vec<u8>>, StoreError> {
    match column.entries(from, to) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}

/// The entries `[from, to)` of `column` that it holds: all of them, or, if the file is shorter
/// now than when it was measured, those before its end, measured again (one more `fstat` and
/// `read_at`). A writer cuts only records past the checkpoint, at the end (a failed sync's
/// [`Index::truncate_to`], or a repair after a power loss), so the records the checkpoint passed
/// are all still there. A file cut again in between is an I/O error (`UnexpectedEof`).
fn held_entries<const W: usize>(
    column: &AppendOnlyColumn<W>,
    from: u64,
    to: u64,
) -> Result<Vec<u8>, StoreError> {
    match column.entries(from, to) {
        Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
            let held = AppendOnlyColumn::<W>::whole(column.len()?).min(to);
            column.entries(from.min(held), held)
        }
        read => read,
    }
}

/// [`held_entries`], a window at a time ([`AppendOnlyColumn::scan`]), for ranges too long to
/// hold: visits the entries `[from, to)` that `column` holds, and returns where they end. `to`,
/// or, if the file is shorter now than when it was measured, its end, measured again once a
/// window reads past it (one more `fstat`, and a `read_at` of what that window still holds).
fn held_scan<const W: usize>(
    column: &AppendOnlyColumn<W>,
    from: u64,
    to: u64,
    mut visit: impl FnMut(u64, &[[u8; W]]),
) -> Result<u64, StoreError> {
    let mut next = from;
    let scanned = column.scan(from, to, |first, entries| {
        visit(first, entries);
        next = first + bytes::to_u64(entries.len());
        ControlFlow::<()>::Continue(())
    });
    match scanned {
        Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
            let held = AppendOnlyColumn::<W>::whole(column.len()?).min(to);
            column.scan(next.min(held), held, |first, entries| {
                visit(first, entries);
                ControlFlow::<()>::Continue(())
            })?;
            Ok(held)
        }
        scanned => scanned.map(|_| to),
    }
}

/// The id of the last changeset in the frames before frame `seq`, read back from it a batch
/// at a time (one frame, then twice as many each time, up to 256); `None` if none holds one.
fn last_changeset_before(journal: &Journal, seq: u64) -> Result<Option<ChangesetId>, StoreError> {
    let (mut end, mut batch) = (seq, 1);
    while end > 0 {
        let start = end.saturating_sub(batch);
        let count = usize::try_from(end - start).expect("a batch fits in usize");
        let frames = journal.frames_from(start, count)?;
        let last = frames.iter().rev().find_map(|frame| {
            frame.records.iter().rev().find_map(|record| match record {
                Record::Changeset { id, .. } => Some(*id),
                Record::RefMove { .. } | Record::Compacted { .. } | Record::Fact(_) => None,
            })
        });
        if last.is_some() {
            return Ok(last);
        }
        (end, batch) = (start, (batch * 2).min(256));
    }
    Ok(None)
}

/// The directory of `layout`'s sorted views: `meta/sorted/`, or FORMAT 3's `meta/sorted3/`.
fn sorted_dir(layout: &Layout) -> PathBuf {
    match layout.format() {
        StoreFormat::V1 | StoreFormat::V2 => layout.meta_path("sorted"),
        StoreFormat::V3 => layout.views_dir(),
    }
}

/// The sorted views of `layout`: `meta/sorted/`'s ([`Views::open`]), or FORMAT 3's runs as the
/// manifest names them ([`runs::open_views`]).
fn open_views(layout: &Layout, fs: &StoreFs) -> Result<Views, StoreError> {
    match layout.format() {
        StoreFormat::V1 | StoreFormat::V2 => Views::open(fs, &sorted_dir(layout)),
        StoreFormat::V3 => runs::open_views(layout, fs),
    }
}

/// What the files hold whole.
struct Whole {
    /// The records all five files hold whole.
    records: u64,
    /// The bytes of `parents.log` those records' parents take.
    parents_len: u64,
    /// The files' lengths, in write order: `parents.log`, `par.col`, `gen.col`, `dh.col`,
    /// `ids.col`.
    lens: [u64; 5],
}

/// The (key, rec) pairs of records `[from, to)` of `column`, read with one `read_at`, sorted
/// by key, then rec.
fn sorted_tail(
    column: &AppendOnlyColumn<32>,
    from: u64,
    to: u64,
) -> Result<Vec<([u8; 32], u64)>, StoreError> {
    let bytes = column.entries(from, to)?;
    let mut tail: Vec<([u8; 32], u64)> = bytes
        .as_chunks::<32>()
        .0
        .iter()
        .zip(from..)
        .map(|(key, rec)| (*key, rec))
        .collect();
    tail.sort_unstable();
    Ok(tail)
}

/// A hex prefix of an id: its digits as bytes (an odd last digit in the high half of its
/// byte), zeros after, so that it is also the least id with the prefix.
struct Prefix {
    low: [u8; 32],
    nibbles: usize,
}

impl Prefix {
    /// The prefix `hex` spells: 1 to 64 hex digits of either case, else
    /// [`StoreError::BadPrefix`].
    fn parse(hex: &str) -> Result<Prefix, StoreError> {
        let bad = || StoreError::BadPrefix(hex.to_owned());
        if hex.is_empty() || hex.len() > 64 {
            return Err(bad());
        }
        let mut low = [0; 32];
        for (i, digit) in hex.bytes().enumerate() {
            let nibble = char::from(digit)
                .to_digit(16)
                .and_then(|nibble| u8::try_from(nibble).ok())
                .ok_or_else(bad)?;
            low[i / 2] |= if i.is_multiple_of(2) {
                nibble << 4
            } else {
                nibble
            };
        }
        Ok(Prefix {
            low,
            nibbles: hex.len(),
        })
    }

    fn matches(&self, key: &[u8; 32]) -> bool {
        let whole = self.nibbles / 2;
        key[..whole] == self.low[..whole]
            && (self.nibbles.is_multiple_of(2) || key[whole] >> 4 == self.low[whole] >> 4)
    }
}

/// Carries the panic of a thread that was joined on in this one.
#[cfg(panic = "unwind")]
fn pass_on(panic: Box<dyn std::any::Any + Send>) -> ! {
    std::panic::resume_unwind(panic)
}

/// Where a panic ends the process (the Rattle build), no thread that panicked is ever joined.
#[cfg(not(panic = "unwind"))]
fn pass_on<P>(_panic: P) -> ! {
    unreachable!("a panic ends the process before its thread is joined")
}

#[cfg(test)]
mod tests {
    use swarmops_core::{ObjectKind, hash_object};

    use super::*;
    use crate::{ChangesetMeta, Step};

    /// Records in a frame: past [`runs::RUN_MIN`], so that a step builds their run.
    const CHUNK: u64 = 1_100;

    /// A fresh FORMAT 3 store on the real filesystem, with its journal and what an index open
    /// goes through.
    fn new_store() -> (tempfile::TempDir, Layout, MetaStore, Journal, StoreFs) {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::utf8_path::from_path(dir.path()).unwrap();
        let layout = Layout::with_format(root, StoreFormat::V3);
        let store = MetaStore::create_in(layout.clone(), Arc::new(RealFs)).unwrap();
        let journal = Journal::open(&layout, Arc::new(RealFs)).unwrap();
        let fs = StoreFs::new(Arc::new(RealFs), root);
        (dir, layout, store, journal, fs)
    }

    /// Commits changesets `range`, roots, as one frame, and steps the views over them.
    fn insert_and_step(store: &MetaStore, range: Range<u64>) {
        let changeset = |n: u64| {
            let id = ChangesetId::new(hash_object(ObjectKind::Changeset, &n.to_le_bytes()));
            ChangesetMeta::new(id, 0, 0, [7; 32], Vec::new())
        };
        let mut write = store.write().unwrap();
        write
            .insert_changesets_batch(range.map(changeset).collect())
            .unwrap();
        write.commit().unwrap();
        assert_eq!(store.step_views().unwrap(), Step::Done);
    }

    /// A writer that appends records and steps the views between a reader's measurement of the
    /// columns and its read of the manifest leaves the reader a manifest that covers more than it
    /// measured: no damage. The reader measures again, and counts what the manifest covers.
    #[test]
    fn a_manifest_past_the_measurement_takes_a_round() {
        let (_dir, layout, store, journal, fs) = new_store();
        insert_and_step(&store, 0..CHUNK);
        let ckpt = journal.ckpt3().unwrap();

        // The frames are read once the columns are measured: the writer comes there, once.
        let mut rounds = 0;
        let past = || {
            rounds += 1;
            if rounds == 1 {
                insert_and_step(&store, CHUNK..2 * CHUNK);
            }
            journal.tail_frames_from(ckpt.offset)
        };
        let opened = Index::open_with_past(&layout, &fs, ckpt.fact_rows, past);

        let (index, _) = opened.unwrap();
        assert_eq!((index.len(), index.sorted_count()), (2 * CHUNK, 2 * CHUNK));
        assert_eq!(rounds, 2);
    }

    /// The same for the fact runs: facts committed, checkpointed and stepped after a reader read
    /// the frames are rows its frames do not vouch for, which the manifest it reads next covers.
    #[cfg(feature = "test-hooks")]
    #[test]
    fn fact_runs_past_the_frames_take_a_round() {
        use crate::{Expect, FactKind, supported_for_tests};

        let _guard = supported_for_tests(&["lineage"]);
        let (_dir, layout, store, journal, fs) = new_store();
        let ckpt = journal.ckpt3().unwrap();
        let put_facts = || {
            let mut write = store.write().unwrap();
            for n in 0..CHUNK {
                let subject = hash_object(ObjectKind::Blob, &n.to_le_bytes()).0;
                let fact = Fact::new(
                    FactKind::Lineage,
                    0,
                    subject,
                    [0; 32],
                    0,
                    "a".to_owned(),
                    vec![1; 32],
                );
                write.put_fact(fact.unwrap(), Expect::Any).unwrap();
            }
            write.commit().unwrap();
            store.flush().unwrap();
            assert_eq!(store.step_views().unwrap(), Step::Done);
        };

        // The writer comes once the reader has read the frames, in its first round.
        let mut rounds = 0;
        let past = || {
            rounds += 1;
            let frames = journal.tail_frames_from(ckpt.offset);
            if rounds == 1 {
                put_facts();
            }
            frames
        };
        let opened = Index::open_with_past(&layout, &fs, ckpt.fact_rows, past);

        let (index, _) = opened.unwrap();
        assert_eq!((index.fact_rows(), index.fact_tail()), (CHUNK, 0));
        assert_eq!(rounds, 2);
    }

    /// Runs that cover records the columns do not hold, measured after the manifest was read, are
    /// damage: the second round reports it.
    #[test]
    fn runs_past_the_columns_twice_are_corrupt() {
        let (_dir, layout, store, journal, fs) = new_store();
        insert_and_step(&store, 0..CHUNK);
        let ckpt = journal.ckpt3().unwrap();
        let ids = std::fs::OpenOptions::new()
            .write(true)
            .open(layout.meta_path(IDS))
            .unwrap();
        ids.set_len((CHUNK - 1) * 32).unwrap();

        let mut rounds = 0;
        let past = || {
            rounds += 1;
            journal.tail_frames_from(ckpt.offset)
        };
        let opened = Index::open_with_past(&layout, &fs, ckpt.fact_rows, past);

        let what = "a sorted view covers records the index columns do not hold";
        let is_damage =
            |e: &StoreError| matches!(e, StoreError::IndexCorrupt { what: w } if *w == what);
        assert!(opened.as_ref().is_err_and(is_damage), "{opened:?}");
        assert_eq!(rounds, 2);
        let alone = Index::open_in(&layout, &fs);
        assert!(alone.as_ref().is_err_and(is_damage), "{alone:?}");
    }
}
