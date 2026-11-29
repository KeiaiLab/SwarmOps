//! The gate: the one way every writer onto a ref asks the signing file what the ref needs, made
//! per request ([`Gate::new`]).
//!
//! ```text
//!   land, queue publish ──────────── seal_fn ──► the land's seal: signed by the lander
//!   revert, land group ───────────── seal_fn ──► signed as a land is, by who asked
//!   a sync's relocation ──────────── relocate ──► the head it lands onto admitted, each
//!                                                changeset it makes signed by who syncs
//!   commit --advance, git import ─── closed ──► signing_required onto a marked ref, for good
//!   op undo ──────────────────────── rule ──► signing_required when the operation moved a
//!                                              ref whose rule has intake on
//!   ref set, ref txn, a push,        admit ──► passes with no rule or intake = false, else
//!   a sync's move of main                       only when every new commit is good
//! ```
//!
//! The file is read once per gate, the first time it is asked anything, and every answer of the
//! gate (its rules, what is ready, a seal, who owns a key, a verdict) comes from that reading,
//! so that one request, or one push hook, never mixes two versions of the file. An invalid file
//! refuses every writer the gate is asked about, whichever ref it names, for the gate's whole
//! life (`signing_file_invalid`). No file, or no
//! `[[target]]` that names the ref, is no rule, and the writer goes on as it does without
//! signing. The gate keeps for its request what it sealed, so that the land that published one
//! of its seals records the commit's external id entry and its memos ([`Gate::landed`]).

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;

use swarmops_api::{ErrorCode, Identity, OpError, SignatureStatus};
use swarmops_core::{ChangesetId, Signature};
use swarmops_git::GitOid;
use swarmops_git::sign::Sealer;
use swarmops_git::sync::{Relocated, SyncError};
use swarmops_repo::land::{SealFn, SealRefused};
use swarmops_store::{ExternalEntry, SYSTEM_GIT};

use super::file::{Format, LandBy, Signing, Target};
use super::intake;
use super::rewrite;
use super::seal;
use super::verify;
use crate::LocalOps;
use crate::serve::refused;

/// The rule a signing file gives a ref: the first `[[target]]` that names it.
pub(crate) type Rule = Target;

/// A ref move the gate let through ([`Gate::admit`]): what a writer that moves the ref shows
/// for it, so that the move it makes is the one the gate was asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Admitted {
    /// The ref.
    pub(crate) name: String,
    /// What it names before the move, if anything.
    pub(crate) old: Option<ChangesetId>,
    /// What it names after.
    pub(crate) new: ChangesetId,
}

/// The gate of one request, for the identity `who`: see [the module documentation](self).
pub(crate) struct Gate<'a> {
    /// The store's operations.
    pub(super) ops: &'a LocalOps,
    /// Who writes.
    pub(super) who: &'a Identity,
    /// The request's sealer, made when the first seal needs it: what it derives is kept across
    /// the attempts of a land and the links of a chain.
    pub(super) sealer: RefCell<Option<Sealer<'a>>>,
    /// Each changeset the gate sealed, with the commit that was signed.
    pub(super) sealed: RefCell<Vec<(ChangesetId, GitOid)>>,
    /// Each changeset a judged move brought whose signature the tool found `good`: judged once
    /// per request ([`Gate::admit`]).
    pub(super) judged: RefCell<BTreeSet<ChangesetId>>,
    /// The file as the gate first read it ([`Gate::reading`]): unset until it is read, then
    /// `None` for no file, or the refusal of a file that does not read.
    read: OnceCell<Result<Option<Signing>, OpError>>,
}

impl<'a> Gate<'a> {
    /// The gate of a request of `who` on the store `ops` serves; it has read nothing yet.
    pub(crate) fn new(ops: &'a LocalOps, who: &'a Identity) -> Gate<'a> {
        Gate {
            ops,
            who,
            sealer: RefCell::new(None),
            sealed: RefCell::new(Vec::new()),
            judged: RefCell::new(BTreeSet::new()),
            read: OnceCell::new(),
        }
    }

    /// Who the file says holds the key `key` of `format`: the `who` of its `[[signer]]` as
    /// written, or `store` for the `[store]` key; `None` when no table holds it, or with no file.
    /// An invalid file is `signing_file_invalid`.
    pub(crate) fn owner(&self, format: Format, key: &str) -> Result<Option<String>, OpError> {
        let file = self.reading()?;
        Ok(file.and_then(|file| verify::signer_of(file, format, key)))
    }

    /// Who the file says holds the OpenPGP key whose fingerprint ends in `keyid` (16 lowercase
    /// hex digits, the id a tool's status lines give when they give no fingerprint): the `who`
    /// as written or `store`, and the fingerprint the file lists. `None` when no table holds
    /// such a key, or with no file.
    pub(crate) fn owner_of_keyid(&self, keyid: &str) -> Result<Option<(String, String)>, OpError> {
        let file = self.reading()?;
        Ok(file.and_then(|file| verify::signer_of_keyid(file, keyid)))
    }

    /// The file as the gate first read it, every answer's one source: read the first time the
    /// gate is asked and kept for its life; `None` for no file. A file that did not read is its
    /// refusal, `signing_file_invalid`, every time.
    pub(super) fn reading(&self) -> Result<Option<&Signing>, OpError> {
        let read = self.read.get_or_init(|| Signing::load(self.ops));
        match read {
            Ok(file) => Ok(file.as_ref()),
            Err(refused) => Err(refused.clone()),
        }
    }

    /// The rule for the ref `name`: `None` with no file, or with no `[[target]]` that names it.
    /// An invalid file is `E_POLICY_DENIED` `signing_file_invalid`, whatever ref is asked about.
    pub(crate) fn rule(&self, name: &str) -> Result<Option<Rule>, OpError> {
        Ok(self.reading()?.and_then(|file| file.rule(name).cloned()))
    }

    /// Whether the file judges a move of some ref: it is there and a `[[target]]` has its
    /// `intake` on. An invalid file is `signing_file_invalid`.
    pub(crate) fn judges_any(&self) -> Result<bool, OpError> {
        Ok(self.reading()?.is_some_and(Signing::judges_any))
    }

    /// Refuses a writer this build does not sign or judge, `op`, onto the ref `name` when the
    /// file marks it: `E_POLICY_DENIED` `signing_required` (`details.ref`, `details.op`).
    pub(crate) fn closed(&self, name: &str, op: &'static str) -> Result<(), OpError> {
        match self.rule(name)? {
            Some(_) => Err(signing_required(name, op)),
            None => Ok(()),
        }
    }

    /// The seal of a land onto the ref `name`, when the file marks it: a function that signs
    /// each attempt's changeset as the gate's identity ([`seal`]). `None` with no rule. A
    /// target whose rule is `land = "store"` is `E_POLICY_DENIED` `store_signer_not_built`.
    pub(crate) fn seal_fn(&self, name: &str) -> Result<Option<Box<SealFn<'_>>>, OpError> {
        let Some(rule) = self.rule(name)? else {
            return Ok(None);
        };
        if rule.land() == LandBy::Store {
            return Err(store_signer_not_built(name));
        }
        let seal = move |unsigned: &swarmops_core::Changeset| {
            seal::seal(self, unsigned).map_err(SealRefused::new)
        };
        Ok(Some(Box::new(seal)))
    }

    /// Whether the gate's identity can sign a land onto the ref `name`, asked before work that
    /// would end in one (a queue's enqueue and each of its rounds): the rule, `None` with none;
    /// `store_signer_not_built` where the store signs; `signer_not_listed` when the file lists
    /// no key of the identity's. With `deep`, also the key it signs with ([`seal::plan`]: the
    /// configured ssh key, which must be one of those listed), and the tool, which must be
    /// there. No tool runs.
    pub(crate) fn ready(&self, name: &str, deep: bool) -> Result<Option<Rule>, OpError> {
        let Some(signing) = self.reading()? else {
            return Ok(None);
        };
        let Some(rule) = signing.rule(name).cloned() else {
            return Ok(None);
        };
        if rule.land() == LandBy::Store {
            return Err(store_signer_not_built(name));
        }
        if signing.keys_of(self.who).is_empty() {
            return Err(seal::not_listed(self.who.agent(), "lists no key of"));
        }
        if deep {
            seal::find_tool(self, signing)?;
        }
        Ok(Some(rule))
    }

    /// A sync's relocation of `to_land` onto `onto`, `main`'s new base, landed by `lander`: onto
    /// a marked `main`, `onto` admitted and each changeset it makes signed by the gate's
    /// identity ([`rewrite::relocate`]). A refusal is the repository's error that holds it,
    /// which the sync's errors give back as it is.
    /// `main` is what `main` names before the sync moves it, the `old` the head it lands onto is
    /// admitted from.
    pub(crate) fn relocate(
        &self,
        main: ChangesetId,
        to_land: &[ChangesetId],
        onto: ChangesetId,
        lander: &Signature,
    ) -> Result<Relocated, SyncError> {
        rewrite::relocate(self, main, to_land, onto, lander)
    }

    /// Where in `unpublished` (oldest first) the first changeset stands that the gate did not
    /// seal and whose signature is not `good` ([`rewrite::first_not_good`]): what a git sync onto
    /// a marked `main` makes again, with every one above it, signed.
    pub(crate) fn first_not_good(
        &self,
        unpublished: &[ChangesetId],
    ) -> Result<Option<usize>, OpError> {
        rewrite::first_not_good(self, unpublished)
    }

    /// [`Gate::landed`] of each of `ids`, the changesets a writer published, in the order given:
    /// those the gate did not seal are passed over. A writer whose attempts may seal more than
    /// once (a group land, a sync's relocation) names what it published, so that no entry is
    /// recorded for a changeset an earlier attempt sealed and did not publish.
    pub(crate) fn landed_all(&self, ids: &[ChangesetId]) -> Vec<String> {
        ids.iter().flat_map(|&id| self.landed(id)).collect()
    }

    /// Whether a move of the ref `name` from `old` to `new` that is no land may be made: it
    /// passes with no rule, or with a rule whose `intake` is false; onto a marked ref whose
    /// intake is on, only when every new commit on `new`'s first-parent chain is one the gate
    /// sealed or `good` for a listed signer ([`intake`]): else `unsigned_commit`, or
    /// `signature_chain_too_long` past the bound. `old` is the ref's value before the move, so
    /// that only the commits the move brings above it are judged; `None` only for a creation of
    /// the ref. What the gate judged good is not judged again in its request.
    pub(crate) fn admit(
        &self,
        name: &str,
        old: Option<ChangesetId>,
        new: ChangesetId,
    ) -> Result<Admitted, OpError> {
        intake::admit(self, name, old, new)
    }

    /// Whether changeset `id` is good: one the gate sealed, one it found good before in its
    /// request, or one whose signature the tool finds `good` for a key the file lists
    /// ([`verify::status`]), kept then so that it is not checked again. `Err` holds the status
    /// of one that is not. `sealer` exports what is checked.
    pub(super) fn is_good(
        &self,
        sealer: &mut Sealer<'_>,
        id: ChangesetId,
    ) -> Result<Result<(), SignatureStatus>, OpError> {
        let own = self.sealed.borrow().iter().any(|(made, _)| *made == id);
        if own || self.judged.borrow().contains(&id) {
            return Ok(Ok(()));
        }
        let report = verify::status(self, sealer, id)?;
        if report.status != SignatureStatus::Good {
            return Ok(Err(report.status));
        }
        self.judged.borrow_mut().insert(id);
        Ok(Ok(()))
    }

    /// [`Gate::landed`] of every changeset the gate sealed, in the order it sealed them: what
    /// follows the exact publish of a sealed chain, by a gate that sealed that one chain once
    /// (the queue's publish). A writer that may seal again names what it published
    /// ([`Gate::landed_all`]).
    pub(crate) fn landed_every(&self) -> Vec<String> {
        let ids: Vec<ChangesetId> = self.sealed.borrow().iter().map(|(id, _)| *id).collect();
        ids.into_iter().flat_map(|id| self.landed(id)).collect()
    }

    /// What follows the commit of a land that published `landed`: when it is one the gate
    /// sealed, its commit's external id entry and its memos ([`Sealer::remember`]). A failure
    /// is a warning, one line each: the land is committed, and the export records a missing
    /// entry again.
    pub(crate) fn landed(&self, landed: ChangesetId) -> Vec<String> {
        let found = (self.sealed.borrow().iter())
            .find(|(id, _)| *id == landed)
            .copied();
        let Some((id, oid)) = found else {
            return Vec::new();
        };
        let mut warnings = Vec::new();
        let entry = vec![(oid.0.to_vec(), ExternalEntry::new(id, true))];
        match self.ops.repo.record_external_ids(SYSTEM_GIT, &entry) {
            Ok(put) if put.conflicts.is_empty() => {}
            Ok(_) => warnings.push(format!(
                "the external id index holds another entry for git commit {oid} than its \
                 changeset {id}: the entry is left as it is"
            )),
            Err(e) => warnings.push(format!(
                "the external id entry of git commit {oid} for changeset {id} was not recorded: \
                 {e}; the next git export records it"
            )),
        }
        if let Some(sealer) = self.sealer.borrow_mut().as_mut()
            && let Err(e) = sealer.remember(id, oid)
        {
            warnings.push(format!(
                "the export oid memo of changeset {id} was not written: {e}"
            ));
        }
        warnings
    }
}

/// `E_POLICY_DENIED` `signing_required`: `op`, a writer this build does not sign or judge, onto
/// the ref `name`, which the signing file marks.
pub(crate) fn signing_required(name: &str, op: &'static str) -> OpError {
    let hint = match op {
        "git_import" => "import to another ref, then swarmops ref set",
        "clone" => "clone into a store that has no signing.toml, then write the file",
        "op_undo" => "move the ref back with swarmops ref set, which judges what it brings",
        _ => "swarmops land signs",
    };
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "signing_required",
        format!("{op} onto {name}: signing.toml marks it, and this build does not sign {op}"),
    )
    .with_hint(hint);
    error.details.insert("ref".to_owned(), name.into());
    error.details.insert("op".to_owned(), op.into());
    error
}

/// `E_POLICY_DENIED` `merge_not_signable`: a sync's relocation onto the ref `name`, which the
/// signing file marks, would have to make the unpublished merge changeset `merge` again and sign
/// it (because the remote moved, or because it is not signed), and a relocation makes single
/// changes again only.
pub(crate) fn merge_not_signable(name: &str, merge: ChangesetId) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "merge_not_signable",
        format!(
            "{merge} is an unpublished merge changeset on {name}, which signing.toml marks: a \
             sync cannot make it again signed"
        ),
    )
    .with_hint(
        "land the merge's changes again with swarmops land, which signs them; where the remote \
         did not move, the operator can instead set since in signing.toml to a commit above it",
    );
    error.details.insert("ref".to_owned(), name.into());
    error
        .details
        .insert("changeset".to_owned(), merge.to_string().into());
    error
}

/// `E_POLICY_DENIED` `store_signer_not_built`: a land onto the ref `name`, whose rule says the
/// store signs, which this build does not.
pub(crate) fn store_signer_not_built(name: &str) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "store_signer_not_built",
        format!("signing.toml says the store signs a land onto {name}, and this build does not"),
    )
    .with_hint("this build signs as the lander only: set land = \"lander\"");
    error.details.insert("ref".to_owned(), name.into());
    error
}

/// `E_POLICY_DENIED` `signed_land_not_served`: a land in the serving process onto the ref
/// `name`, which the lander signs: the server holds no key of the lander's.
pub(crate) fn signed_land_not_served(name: &str) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "signed_land_not_served",
        format!(
            "a land onto {name} is signed by its lander, and a land through the server cannot \
             be: the server holds no key of the lander's"
        ),
    )
    .with_hint("land on the store's host, enqueue for its runner, or push signed commits with git");
    error.details.insert("ref".to_owned(), name.into());
    error
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;
    use swarmops_api::Identity;
    use swarmops_testkit::signer::public_key;

    use super::{Format, Gate, LandBy};
    use crate::LocalOps;

    /// A file listing `key` for `agent/a`, and marking `refs`.
    fn file(key: &str, refs: &str) -> String {
        format!(
            "version = 1\n\n[[signer]]\nwho = \"agent/a\"\nformat = \"ssh\"\nkey = \"{}\"\n\n\
             [[target]]\nref = [{refs}]\nland = \"lander\"\n",
            public_key(key)
        )
    }

    /// One gate reads the file once: what is written after its first reading, a file that
    /// marks nothing and then one that does not read, changes none of its answers.
    #[test]
    fn a_gate_answers_from_its_first_reading() {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&root, "acme").unwrap();
        let path = root.join("signing.toml");
        std::fs::write(&path, file("a", "\"main\"")).unwrap();
        let who = Identity::parse("agent/a").unwrap();
        let key = public_key("a");

        // 1. Asked who holds a key first, then about a rule after the file changed.
        let gate = Gate::new(&ops, &who);
        assert_eq!(
            gate.owner(Format::Ssh, &key).unwrap().as_deref(),
            Some("agent/a")
        );
        std::fs::write(&path, file("b", "\"release\"")).unwrap();
        let rule = gate.rule("main").unwrap().expect("main is marked");
        assert_eq!(rule.land(), LandBy::Lander);
        assert!(gate.ready("main", false).unwrap().is_some());
        assert_eq!(
            gate.owner(Format::Ssh, &key).unwrap().as_deref(),
            Some("agent/a")
        );

        // 2. Asked about a rule first, then who holds a key after the file stopped reading.
        let gate = Gate::new(&ops, &who);
        assert!(gate.rule("main").unwrap().is_none());
        std::fs::write(&path, "version = 2\n").unwrap();
        assert!(gate.rule("release").unwrap().is_some());
        assert_eq!(gate.owner(Format::Ssh, &key).unwrap(), None);

        // 3. A gate made now refuses every question, and keeps refusing when the file reads
        //    again.
        let gate = Gate::new(&ops, &who);
        let refused = gate.rule("main").unwrap_err();
        assert_eq!(refused.details["reason"], "signing_file_invalid");
        std::fs::write(&path, file("a", "\"main\"")).unwrap();
        let again = gate.owner(Format::Ssh, &key).unwrap_err();
        assert_eq!(again.details["reason"], "signing_file_invalid");
        let not_ready = gate.ready("main", false).unwrap_err();
        assert_eq!(not_ready.details["reason"], "signing_file_invalid");
    }
}
