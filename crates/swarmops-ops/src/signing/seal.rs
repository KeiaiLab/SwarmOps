//! The seal a land is signed with: what the gate's seal function ([`super::gate::Gate::seal_fn`])
//! does at each attempt of a land onto a marked target, outside every lock.
//!
//! ```text
//!   1. the gate's signing.toml         invalid: signing_file_invalid
//!   2. the lander's listed keys        none: signer_not_listed; the first one chooses the tool
//!   3. ssh: the configured key's public half (SWARMOPS_SIGNING_KEY)   none: signing_key_unset
//!      one of the lander's keys        else: signer_not_listed, and no tool runs
//!      openpgp: the first listed fingerprint, which gpg is told to sign with
//!   4. the tool (ssh-keygen or gpg)    none: signer_tool_missing
//!   5. the payload: the commit the unsigned changeset exports to (Sealer::payload)
//!   6. the tool signs it               a failure, or an answer that is no signature of the
//!                                      configured key in the namespace git: signing_failed
//!      openpgp: SwarmOps reads no packet, so the land checks what gpg gave with one more run
//!      (gpg --verify): not one good signature by the listed primary key is signing_failed
//!   7. the seal (Sealer::seal), kept by the gate for the land's entry and memos
//! ```

use std::path::PathBuf;

use swarmops_api::{ErrorCode, OpError};
use swarmops_core::{Changeset, ChangesetId, CodecError};
use swarmops_git::sign::Sealer;
use swarmops_repo::land::Seal;

use super::file::{Format, Signing};
use super::gate::Gate;
use super::gpgstatus::Outcome;
use super::sshsig::{Armor, PublicKey};
use super::tool::{self, Tool};
use crate::error;
use crate::serve::refused;

/// The namespace a commit's ssh signature is made in.
const NAMESPACE: &[u8] = b"git";

/// How the gate's identity signs: the tool, and the key it is given.
pub(super) enum Plan {
    /// `ssh-keygen -Y sign` with the key file `SWARMOPS_SIGNING_KEY` names, whose public half is
    /// `public`.
    Ssh {
        /// The key file the tool is given.
        key_file: PathBuf,
        /// Its public half, one of the lander's listed keys.
        public: PublicKey,
    },
    /// `gpg -bsau <fingerprint>`.
    Openpgp {
        /// The lander's first listed fingerprint.
        fingerprint: String,
    },
}

/// The seal of `unsigned`, the changeset an attempt of a land would write, signed as the gate's
/// identity by the steps of [the module documentation](self).
pub(super) fn seal(gate: &Gate<'_>, unsigned: &Changeset) -> Result<Seal, OpError> {
    let ops = gate.ops;
    let env = ops.signer_env();

    // 1. The file as the gate read it, and the lander's keys in it.
    let Some(signing) = gate.reading()? else {
        return Err(not_listed(gate.who.agent(), "is gone, and lists no key of"));
    };

    // 2. How the lander signs: the key, one of theirs, or no tool runs; then the tool.
    let plan = plan(gate, signing)?;
    let tool = match plan {
        Plan::Ssh { .. } => Tool::find(env)?,
        Plan::Openpgp { .. } => Tool::find_gpg(env)?,
    };

    // 3. The payload, from one sealer for the request, which is not held while the tool runs.
    let payload = {
        let mut slot = gate.sealer.borrow_mut();
        let sealer = slot.get_or_insert_with(|| Sealer::new(&ops.repo, ops.signing_memo_key()));
        sealer.payload(unsigned).map_err(error::op)?
    };

    // 4. The signature: what the tool printed, which is the lander's or a failure.
    let armor = match &plan {
        Plan::Ssh { key_file, public } => {
            let armor = tool.sign(key_file, &payload)?;
            match Armor::read(&armor) {
                Some(read) if read.namespace == NAMESPACE && read.key == *public => {}
                Some(_) => {
                    let why = "signed with another key";
                    return Err(tool::failed("sign", Some(0), false, why));
                }
                None => return Err(tool::failed("sign", Some(0), false, "printed no signature")),
            }
            armor
        }
        Plan::Openpgp { fingerprint } => {
            let armor = tool.sign_openpgp(fingerprint, &payload)?;
            checked_openpgp(&tool, fingerprint, &armor, &payload)?;
            armor
        }
    };

    // 5. The seal, kept.
    let mut slot = gate.sealer.borrow_mut();
    let sealer = slot.get_or_insert_with(|| Sealer::new(&ops.repo, ops.signing_memo_key()));
    let (seal, oid) = sealer.seal(unsigned, &payload, &armor).map_err(error::op)?;
    drop(slot);
    let internal = |e: CodecError| OpError::new(ErrorCode::Internal, e.to_string());
    let made = seal.clone().apply(unsigned).map_err(internal)?;
    let id = ChangesetId::new(made.encode_hashed().map_err(internal)?.0.id());
    gate.sealed.borrow_mut().push((id, oid));
    Ok(seal)
}

/// What gpg's signature `armor` of `payload` must be: one good signature by the primary key
/// `fingerprint`, as `gpg --verify` says it (a subkey of it may have made it). `signing_failed`
/// otherwise. One run of the tool.
fn checked_openpgp(
    tool: &Tool,
    fingerprint: &str,
    armor: &[u8],
    payload: &[u8],
) -> Result<(), OpError> {
    let verdict = tool.verify_openpgp(armor, payload)?;
    match (verdict.outcome, verdict.primary.as_deref()) {
        (Outcome::Good, Some(primary)) if primary == fingerprint => Ok(()),
        (Outcome::Good, _) => {
            let why = "signed with another key";
            Err(tool::failed_gpg("sign", Some(0), false, why))
        }
        _ => {
            let why = "printed no signature that checks";
            Err(tool::failed_gpg("sign", Some(0), false, why))
        }
    }
}

/// How the gate's identity signs: by the first key `signing` lists for it, in file order. An ssh
/// key is signed with the configured key file, which must be one of the keys listed; an OpenPGP
/// key by its fingerprint. `signer_not_listed` when the file lists no key of the identity, or
/// not the configured ssh one; `signing_key_unset` when no ssh key is configured. No tool runs.
pub(super) fn plan(gate: &Gate<'_>, signing: &Signing) -> Result<Plan, OpError> {
    let keys = signing.keys_of(gate.who);
    match keys.first() {
        None => Err(not_listed(gate.who.agent(), "lists no key of")),
        Some(first) if first.format() == Format::Openpgp => Ok(Plan::Openpgp {
            fingerprint: first.text().to_owned(),
        }),
        Some(_) => {
            let (key_file, public) = configured_key(gate, signing)?;
            Ok(Plan::Ssh { key_file, public })
        }
    }
}

/// Whether the tool the identity's [`plan`] names can be found, which a queue's enqueue and
/// rounds ask before work that would end in a land. No tool runs.
pub(super) fn find_tool(gate: &Gate<'_>, signing: &Signing) -> Result<(), OpError> {
    let env = gate.ops.signer_env();
    match plan(gate, signing)? {
        Plan::Ssh { .. } => Tool::find(env).map(drop),
        Plan::Openpgp { .. } => Tool::find_gpg(env).map(drop),
    }
}

/// The key the gate's identity signs with, its file and its public half: one of the keys
/// `signing` lists for the identity. `signer_not_listed` when it lists none, or not this one;
/// `signing_key_unset` when no key is configured. No tool runs.
fn configured_key(gate: &Gate<'_>, signing: &Signing) -> Result<(PathBuf, PublicKey), OpError> {
    let keys = signing.keys_of(gate.who);
    if keys.is_empty() {
        return Err(not_listed(gate.who.agent(), "lists no key of"));
    }
    let (key_file, public) = tool::public_half(gate.ops.signer_env())?;
    let text = public.to_string();
    let listed = (keys.iter()).any(|key| key.format() == Format::Ssh && key.text() == text);
    if !listed {
        return Err(not_listed(
            gate.who.agent(),
            "does not list the configured key for",
        ));
    }
    Ok((key_file, public))
}

/// `E_POLICY_DENIED` `signer_not_listed`: the file `why` the identity `who`
/// (`details.identity`).
pub(super) fn not_listed(who: &str, why: &str) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "signer_not_listed",
        format!("signing.toml {why} {who}"),
    )
    .with_hint(format!(
        "add a [[signer]] table for {who} with this key's public half to signing.toml"
    ));
    error.details.insert("identity".to_owned(), who.into());
    error
}
