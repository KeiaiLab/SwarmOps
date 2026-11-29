//! The signing of what a sync's relocation writes onto a marked `main`, and the changesets a git
//! sync makes again because they are not signed (M42-4).
//!
//! ```text
//!   relocate(to_land, onto)      no rule for main: as without signing
//!                                a rule: the head it lands onto admitted (Gate::admit), then
//!                                each changeset it makes sealed as the syncing identity, as a
//!                                land is (Gate::seal_fn), outside the writer lock
//!   first_not_good(unpublished)  the first, oldest first, that the gate did not seal and whose
//!                                signature is not `good` (Gate::is_good): a git sync makes it,
//!                                and every one above it, again, signed
//! ```
//!
//! A revert and a group land are signed through their land's seal ([`Gate::seal_fn`]) where the
//! operations make them; nothing of theirs is here.

use swarmops_api::OpError;
use swarmops_core::{ChangesetId, Signature};
use swarmops_git::sign::Sealer;
use swarmops_git::sync::{self as engine, Relocated, SyncError};
use swarmops_repo::RepoError;
use swarmops_repo::land::SealRefused;

use super::gate::Gate;

/// The name of the ref a sync moves.
const MAIN: &str = "main";

/// A sync's relocation of `to_land` onto `onto`, landed by `lander`, through `gate`, `main`
/// naming `main` before the sync moves it: with no rule for `main`, the relocation as it is
/// without signing. With one, `onto` is admitted as a move of `main` from `main` would be
/// ([`Gate::admit`]), then each changeset the relocation makes is sealed
/// as the gate's identity ([`Gate::seal_fn`]), outside the writer lock. A refusal is the
/// repository's error that holds it ([`RepoError::SealRefused`]), which the sync's errors give
/// back as it is. A merge among `to_land`, which a relocation cannot make again, is
/// `merge_not_signable` under a rule ([`super::gate::merge_not_signable`]), in place of the
/// sync's own refusal, whose hint says to push the merge with git.
pub(crate) fn relocate(
    gate: &Gate<'_>,
    main: ChangesetId,
    to_land: &[ChangesetId],
    onto: ChangesetId,
    lander: &Signature,
) -> Result<Relocated, SyncError> {
    let refused = |e: OpError| SyncError::Repo(RepoError::SealRefused(SealRefused::new(e)));
    let repo = &gate.ops.repo;
    if gate.rule(MAIN).map_err(refused)?.is_none() {
        return engine::relocate(repo, to_land, onto, lander, None);
    }
    gate.admit(MAIN, Some(main), onto).map_err(refused)?;
    let mut seal = gate.seal_fn(MAIN).map_err(refused)?;
    match engine::relocate(repo, to_land, onto, lander, seal.as_deref_mut()) {
        Err(SyncError::MergeChangeset(merge)) => {
            Err(refused(super::gate::merge_not_signable(MAIN, merge)))
        }
        relocated => relocated,
    }
}

/// Where in `unpublished`, `main`'s changesets above what the remote holds, oldest first, the
/// first stands that is not good for `gate` ([`Gate::is_good`]: sealed by it, found good by it
/// before in its request, or `good` for a key the signing file lists); `None` when each is.
/// The tool checks each signed one the gate has not found good yet, under the sync's
/// `git/lock`, and what it finds good the gate keeps.
pub(crate) fn first_not_good(
    gate: &Gate<'_>,
    unpublished: &[ChangesetId],
) -> Result<Option<usize>, OpError> {
    let ops = gate.ops;
    let mut sealer = Sealer::new(&ops.repo, ops.signing_memo_key());
    for (n, &id) in unpublished.iter().enumerate() {
        if gate.is_good(&mut sealer, id)?.is_err() {
            return Ok(Some(n));
        }
    }
    Ok(None)
}
