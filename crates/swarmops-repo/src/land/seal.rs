//! The seal of a land's changeset: what a land's caller adds to the changeset the land makes
//! before that changeset is written, when the land must carry a signature.
//!
//! A signature is over the bytes of the git commit a changeset exports to, which the repository
//! cannot render: the git side depends on this crate, not this crate on it. So a land that must
//! be signed takes a function ([`SealFn`]). It is called outside every lock with the changeset
//! the land would write, its parents final, and answers with a [`Seal`]: the message, the extra
//! headers and the metadata that make the changeset the signed commit's own, or a refusal
//! ([`SealRefused`]), which ends the land with nothing recorded.
//!
//! ```text
//!   unsigned changeset ──▶ SealFn ──▶ Seal ──▶ Seal::apply ──▶ the changeset the land writes
//!   (its parents final)    (the caller's)                      (another id)
//! ```
//!
//! The repository knows nothing of what a seal holds, as it knows nothing of why a gate refuses
//! ([`Gated`](super::Gated)).

use std::error::Error;
use std::fmt;

use swarmops_core::{Changeset, ChangesetId, CodecError};
use swarmops_store::{InsertOutcome, ObjectStore, StoreError};

use crate::commit::WrittenChangeset;
use crate::error::RepoError;
use crate::repo::Repo;

/// What a [`SealFn`] gives the changeset a land makes, so that the changeset is the one of the
/// commit that was signed: a message and extra headers in place of the unsigned changeset's, and
/// metadata beside its own ([`Seal::apply`]). The repository reads none of it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Seal {
    /// The sealed changeset's message, in place of the unsigned one's.
    pub message: Vec<u8>,
    /// The sealed changeset's extra headers, in place of the unsigned one's.
    pub extra_headers: Vec<(Vec<u8>, Vec<u8>)>,
    /// Metadata the sealed changeset holds beside the unsigned one's, in any order: no key of
    /// the unsigned changeset's, and no key twice.
    pub metadata: Vec<(String, Vec<u8>)>,
}

impl Seal {
    /// A seal of these fields.
    pub fn new(
        message: Vec<u8>,
        extra_headers: Vec<(Vec<u8>, Vec<u8>)>,
        metadata: Vec<(String, Vec<u8>)>,
    ) -> Seal {
        Seal {
            message,
            extra_headers,
            metadata,
        }
    }

    /// The sealed changeset: `unsigned`'s parents, root, delta, author and committer, the seal's
    /// message and extra headers, and the metadata of both, merged by key. A key that both hold,
    /// or that the seal gives twice, is [`CodecError::UnsortedMetadata`]: a seal adds to a
    /// changeset's metadata and replaces none of it.
    pub fn apply(self, unsigned: &Changeset) -> Result<Changeset, CodecError> {
        let mut metadata = unsigned.metadata.clone();
        metadata.extend(self.metadata);
        metadata.sort_by(|(a, _), (b, _)| a.as_bytes().cmp(b.as_bytes()));
        Changeset::new(
            unsigned.parents.clone(),
            unsigned.root,
            unsigned.delta.clone(),
            unsigned.author.clone(),
            unsigned.committer.clone(),
            self.message,
            self.extra_headers,
            metadata,
        )
    }
}

/// The function a land that must be sealed calls: with the unsigned changeset, its parents
/// final, outside every lock. A land calls it once per attempt that reaches its write, so a
/// target that moved is sealed again on its new head.
pub type SealFn<'a> = dyn FnMut(&Changeset) -> Result<Seal, SealRefused> + 'a;

/// Why a [`SealFn`] gave no seal: the caller's own error, which the land hands back as it is
/// ([`RepoError::SealRefused`]). [`SealRefused::new`] makes one.
#[derive(Debug)]
#[non_exhaustive]
pub struct SealRefused(pub Box<dyn Error + Send + Sync>);

impl SealRefused {
    /// A refusal that carries `error`.
    pub fn new(error: impl Into<Box<dyn Error + Send + Sync>>) -> SealRefused {
        SealRefused(error.into())
    }
}

impl<O: ObjectStore> Repo<O> {
    /// Makes the chain of `count` changesets from `tip` down to `on_head` again, sealed (M42, a
    /// landing queue's publish): `L1' … Lg'`, each the chain's changeset with its first parent
    /// replaced by the sealed one before it (the first keeps `on_head`) and `seal` applied, in
    /// order, outside every lock. Their objects go in one batch and one flush, then their
    /// inserts in one frame that moves no ref; the sealed tip is returned, to publish exactly in
    /// place of `tip`. A seal changes no tree, so the tip's tree is the one its check passed.
    ///
    /// The chain is read as an exact publish reads it: a chain from `tip` that does not reach
    /// `on_head` in `count` first parents, or a `count` of 0, is [`StoreError::BadCall`]. A
    /// refusal of `seal` is [`RepoError::SealRefused`], and nothing is written but the objects
    /// sealed before it, which nothing names. A chain inserted and never published stays
    /// unreferenced, as a round's lost candidates do.
    pub fn seal_chain(
        &self,
        on_head: ChangesetId,
        tip: ChangesetId,
        count: usize,
        seal: &mut SealFn<'_>,
    ) -> Result<ChangesetId, RepoError> {
        // 1. The chain, oldest first, read lock-free (changesets never change).
        let bad = |why: String| RepoError::from(StoreError::BadCall(why));
        if count == 0 {
            return Err(bad("a sealed chain of no changeset".to_owned()));
        }
        let read = self.snapshot()?;
        let mut links = Vec::with_capacity(count);
        let mut at = tip;
        for _ in 0..count {
            let stored = read
                .changeset(at)?
                .ok_or_else(|| RepoError::NotFound(at.to_string()))?;
            let parent = *(stored.changeset.parents.first())
                .ok_or_else(|| bad(format!("chain changeset {at} of {tip} has no parent")))?;
            links.push(stored.changeset);
            at = parent;
        }
        if at != on_head {
            return Err(bad(format!(
                "tip {tip} is not {count} changesets above {on_head}"
            )));
        }
        drop(read);
        links.reverse();

        // 2. Each sealed on the one before.
        let mut parent = on_head;
        let mut objects = Vec::with_capacity(count);
        let mut written = Vec::with_capacity(count);
        for link in links {
            let mut parents = link.parents.clone();
            parents[0] = parent;
            let unsigned = Changeset::new(
                parents,
                link.root,
                link.delta,
                link.author,
                link.committer,
                link.message,
                link.extra_headers,
                link.metadata,
            )?;
            let sealed = seal(&unsigned)
                .map_err(RepoError::SealRefused)?
                .apply(&unsigned)?;
            let (object, delta_hash) = sealed.encode_hashed()?;
            let id = ChangesetId::new(object.id());
            objects.push(object);
            written.push(WrittenChangeset {
                id,
                changeset: sealed,
                delta_hash,
                blobs_written: 0,
                trees_written: 0,
            });
            parent = id;
        }

        // 3. The objects durable before any frame names them (I1), then their inserts.
        self.objects.put_hashed_batch(objects)?;
        self.objects.flush()?;
        let mut write = self.meta.write()?;
        let mut queued = false;
        for made in &written {
            let insert = write.insert_changeset(made.meta()).map_err(|e| match e {
                StoreError::MissingParent(parent) => RepoError::UnknownParent(parent),
                other => other.into(),
            })?;
            queued |= matches!(insert, InsertOutcome::Inserted { .. });
        }
        if queued {
            match write.commit() {
                // Committed; the next write to the store repairs a step after the commit point.
                Ok(_) | Err(StoreError::PostCommit { .. }) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(parent)
    }
}

impl fmt::Display for SealRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Error for SealRefused {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}
