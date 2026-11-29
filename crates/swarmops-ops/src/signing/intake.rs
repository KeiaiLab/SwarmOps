//! The judging of a ref move that is no land onto a marked target ([`Gate::admit`]): `ref set`
//! (and the native wire's move through it), each move of `ref txn`, a push through `serve` in
//! both its hooks, either sync's move of `main`, and the head a sync's relocation lands onto.
//!
//! ```text
//!   1. the rule          no file, no table, or intake = false: passes
//!                        an invalid file: signing_file_invalid, whatever the ref
//!   2. the new commits   new's first parents, newest first, down to the first that the base
//!                        reaches over every parent (the base: old, else main's head; with
//!                        neither, down to the root), or to the one whose export is `since`
//!                        more than MAX_JUDGED: signature_chain_too_long, no tool run
//!   3. each judged       one the gate sealed, or one it judged good before: passes again
//!                        else verify::status: `good` for a listed signer or the store, or
//!                        the first that is not is unsigned_commit
//! ```
//!
//! A move to what the ref names already brings nothing and runs no tool; a deletion is never
//! asked about. The walk reads the store only; the tool runs once per commit it judges, each run
//! bounded by the signer's `verify_wait`, and a run that does not end, or a tool that is missing,
//! is the refusal of the move: no answer of the tool but a good one admits a commit.
//!
//! The base reaches a commit along its first parents by the skip list; over a merge's other
//! parents by one walk from the base, which reads no changeset of a lower generation than the
//! oldest commit of the chain and no more than [`MAX_REACH_READS`] changesets. A commit the
//! walk did not come to is judged: a walk cut short judges more, never less.

use std::collections::BTreeSet;

use swarmops_api::{ErrorCode, OpError, SignatureStatus};
use swarmops_core::ChangesetId;
use swarmops_git::GitOid;
use swarmops_git::sign::Sealer;
use swarmops_repo::{RepoError, RepoRead};
use swarmops_store::FsObjectStore;

use super::gate::{Admitted, Gate};
use super::verify;
use crate::error;
use crate::serve::refused;

/// The most new first-parent commits one judged move may bring.
pub(crate) const MAX_JUDGED: usize = 1_000;

/// The most changesets the walk over every parent from the base reads for one judged move.
pub(crate) const MAX_REACH_READS: usize = 10 * MAX_JUDGED;

/// The ref whose head a creation of another ref is judged from.
const MAIN: &str = "main";

/// [`Gate::admit`]: the move of the ref `name` from `old` (`None`: a creation) to `new`, judged
/// by the steps of [the module documentation](self) through `gate`, which keeps what it judged
/// good for the rest of its request.
pub(super) fn admit(
    gate: &Gate<'_>,
    name: &str,
    old: Option<ChangesetId>,
    new: ChangesetId,
) -> Result<Admitted, OpError> {
    let admitted = Admitted {
        name: name.to_owned(),
        old,
        new,
    };

    // 1. The rule: an invalid file refuses here, before anything else is read.
    let Some(rule) = gate.rule(name)? else {
        return Ok(admitted);
    };
    if !rule.intake() || old == Some(new) {
        return Ok(admitted);
    }

    // 2. The new commits.
    let ops = gate.ops;
    let mut sealer = Sealer::new(&ops.repo, ops.signing_memo_key());
    let chain = new_commits(gate, &mut sealer, name, old, new, rule.since())?;

    // 3. Each judged, newest first.
    for id in chain {
        let own = gate.sealed.borrow().iter().any(|(made, _)| *made == id);
        if own || gate.judged.borrow().contains(&id) {
            continue;
        }
        let report = verify::status(gate, &mut sealer, id)?;
        if report.status != SignatureStatus::Good {
            let commit = sealer.export_oid(id).map_err(error::op)?;
            return Err(unsigned_commit(name, id, commit, report.status));
        }
        gate.judged.borrow_mut().insert(id);
    }
    Ok(admitted)
}

/// The commits a move of `name` from `old` to `new` brings, newest first: step 2 of [the module
/// documentation](self). `since` is the rule's commit id, if it has one.
fn new_commits(
    gate: &Gate<'_>,
    sealer: &mut Sealer<'_>,
    name: &str,
    old: Option<ChangesetId>,
    new: ChangesetId,
    since: Option<&str>,
) -> Result<Vec<ChangesetId>, OpError> {
    let repo = &gate.ops.repo;
    let read = repo.snapshot().map_err(error::op)?;
    let base = match old {
        Some(old) => Some(old),
        None => read
            .get_ref(MAIN)
            .map_err(error::op)?
            .map(|state| state.target),
    };

    // a. Down the first parents to what the base reaches along its own, or to `since`; one
    //    more than the bound is enough to know it is passed.
    let mut chain = Vec::new();
    for id in read.first_parents(new) {
        let id = id.map_err(error::op)?;
        if let Some(base) = base
            && read.is_ancestor(id, base).map_err(error::op)?
        {
            break;
        }
        if let Some(since) = since
            && sealer.export_oid(id).map_err(error::op)?.to_string() == since
        {
            break;
        }
        chain.push(id);
        if chain.len() > MAX_JUDGED {
            break;
        }
    }

    // b. Cut at the newest the base reaches over a merge's other parents.
    if let Some(base) = base
        && let Some(at) = reached_over_merges(&read, base, &chain)?
    {
        chain.truncate(at);
    }
    if chain.len() > MAX_JUDGED {
        return Err(signature_chain_too_long(name));
    }
    Ok(chain)
}

/// Where in `chain` (newest first) the newest stands that `base` reaches over every parent:
/// one walk from `base`, which reads no changeset of a lower generation than the oldest of
/// `chain` and stops after [`MAX_REACH_READS`] reads; `None` when it comes to none of them.
fn reached_over_merges(
    read: &RepoRead<'_, FsObjectStore>,
    base: ChangesetId,
    chain: &[ChangesetId],
) -> Result<Option<usize>, OpError> {
    let Some(&oldest) = chain.last() else {
        return Ok(None);
    };
    let floor = generation(read, oldest)?;
    let wanted: BTreeSet<ChangesetId> = chain.iter().copied().collect();
    let mut seen = BTreeSet::new();
    let mut found = BTreeSet::new();
    let mut next = vec![base];
    let mut reads = 0;
    while let Some(id) = next.pop() {
        if !seen.insert(id) {
            continue;
        }
        if wanted.contains(&id) {
            found.insert(id);
            continue;
        }
        if reads == reach_limit() {
            break;
        }
        reads += 1;
        let Some(stored) = read.changeset(id).map_err(error::op)? else {
            continue;
        };
        if stored.generation <= floor {
            continue;
        }
        next.extend(stored.changeset.parents.iter().copied());
    }
    Ok(chain.iter().position(|id| found.contains(id)))
}

/// The generation of changeset `id`.
fn generation(read: &RepoRead<'_, FsObjectStore>, id: ChangesetId) -> Result<u64, OpError> {
    let stored = read.changeset(id).map_err(error::op)?;
    let stored = stored.ok_or_else(|| error::op(RepoError::NotFound(id.to_string())))?;
    Ok(stored.generation)
}

/// `E_POLICY_DENIED` `unsigned_commit`: a move onto the ref `name`, which the signing file
/// marks, brings changeset `id`, the commit `commit`, whose signature is `status`, not `good`.
fn unsigned_commit(
    name: &str,
    id: ChangesetId,
    commit: GitOid,
    status: SignatureStatus,
) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "unsigned_commit",
        format!(
            "a move of {name} brings changeset {id} (git commit {commit}), whose signature is {}: \
             signing.toml marks {name}, and every new commit on it must be good",
            status.as_str()
        ),
    )
    .with_hint(format!(
        "swarmops show --signed {id}; sign it where it is made, or set since in signing.toml"
    ));
    error.details.insert("ref".to_owned(), name.into());
    error
        .details
        .insert("changeset".to_owned(), id.to_string().into());
    error
        .details
        .insert("commit".to_owned(), commit.to_string().into());
    error
        .details
        .insert("status".to_owned(), status.as_str().into());
    error
}

/// `E_POLICY_DENIED` `signature_chain_too_long`: a move onto the ref `name` brings more than
/// [`MAX_JUDGED`] new first-parent commits.
fn signature_chain_too_long(name: &str) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "signature_chain_too_long",
        format!(
            "a move of {name} brings more than {MAX_JUDGED} new first-parent commits, more than \
             one move is judged by"
        ),
    )
    .with_hint(format!(
        "move the ref in steps of at most {MAX_JUDGED} commits, or set since in signing.toml"
    ));
    error.details.insert("ref".to_owned(), name.into());
    error.details.insert(
        "limit".to_owned(),
        u64::try_from(MAX_JUDGED).unwrap_or(u64::MAX).into(),
    );
    error
}

/// How many changesets the walk over every parent reads at most: [`MAX_REACH_READS`], or in a
/// test the limit its thread set.
fn reach_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = tests::REACH_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_REACH_READS
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use camino::Utf8PathBuf;
    use swarmops_api::{ErrorCode, Identity};
    use swarmops_core::{ChangesetId, Signature};
    use swarmops_git::GitOid;
    use swarmops_repo::CommitRequest;

    use super::Gate;
    use crate::LocalOps;

    thread_local! {
        /// The read limit of this thread's walks, when a test set one.
        pub(super) static REACH_LIMIT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    /// Runs `f` with the walk over every parent reading at most `limit` changesets.
    fn with_reach_limit<T>(limit: usize, f: impl FnOnce() -> T) -> T {
        REACH_LIMIT.with(|cell| cell.set(Some(limit)));
        let out = f();
        REACH_LIMIT.with(|cell| cell.set(None));
        out
    }

    /// A changeset on `parents`, changing nothing, its message `message`.
    fn made(ops: &LocalOps, parents: &[ChangesetId], message: &str) -> ChangesetId {
        let who = Signature::new(
            b"T".to_vec(),
            b"t@example.test".to_vec(),
            1_700_000_000,
            0,
            false,
        )
        .unwrap();
        let req = CommitRequest::new(
            parents.to_vec(),
            Vec::new(),
            who.clone(),
            who,
            format!("{message}\n").into_bytes(),
            Vec::new(),
            true,
            None,
        );
        ops.repo.commit(req).unwrap().id
    }

    /// A walk over every parent cut short by its read limit judges more, never less: a forced
    /// move of a marked branch from a merge to a chain above the merge's other parent, the chain
    /// the gate's own seals. With the walk whole, the other parent is reached and nothing but the
    /// seals is new: the move passes. With it cut at no read, the other parent (not signed) is
    /// judged too, and refuses the move.
    #[test]
    fn a_walk_cut_short_judges_more() {
        // 1. root, first and side on it, a merge of them; one and two above side.
        let dir = tempfile::tempdir().unwrap();
        let path = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&path, "acme").unwrap();
        let root = made(&ops, &[], "root");
        let first = made(&ops, &[root], "first");
        let side = made(&ops, &[root], "side");
        let merge = made(&ops, &[first, side], "merge");
        let one = made(&ops, &[side], "one");
        let two = made(&ops, &[one], "two");
        let signing = format!(
            "version = 1\n\n[[signer]]\nwho = \"agent/a\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
             [[target]]\nref = [\"feature/*\"]\nland = \"lander\"\n",
            swarmops_testkit::signer::public_key("a")
        );
        std::fs::write(path.join("signing.toml"), signing).unwrap();

        // 2. The gate that sealed one and two.
        let who = Identity::parse("agent/a").unwrap();
        let gate = Gate::new(&ops, &who);
        for id in [one, two] {
            let oid = GitOid::from_hex(&[b'0'; 40]).unwrap();
            gate.sealed.borrow_mut().push((id, oid));
        }

        // 3. The whole walk reaches side over the merge's other parent: nothing else is new.
        assert!(gate.admit("feature/x", Some(merge), two).is_ok());

        // 4. Cut at no read: side is judged, and it is not signed.
        let cut = with_reach_limit(0, || gate.admit("feature/x", Some(merge), two));
        let refused = cut.unwrap_err();
        assert_eq!(refused.code, ErrorCode::PolicyDenied.as_str());
        assert_eq!(refused.details["reason"], "unsigned_commit", "{refused:?}");
        assert_eq!(refused.details["changeset"], side.to_string().as_str());
    }
}
