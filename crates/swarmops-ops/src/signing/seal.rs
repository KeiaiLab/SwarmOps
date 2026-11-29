//! The seal a land is signed with: what the gate's seal function ([`super::gate::Gate::seal_fn`])
//! does at each attempt of a land onto a marked target, outside every lock.
//!
//! ```text
//!   1. signing.toml, read again        invalid: signing_file_invalid
//!   2. the lander's listed keys        none: signer_not_listed
//!   3. the configured key's public half (SWARMOPS_SIGNING_KEY)   none: signing_key_unset
//!      one of the lander's keys        else: signer_not_listed, and no tool runs
//!   4. the tool (ssh-keygen)           none: signer_tool_missing
//!   5. the payload: the commit the unsigned changeset exports to (Sealer::payload)
//!   6. the tool signs it               a failure, or an answer that is no signature of the
//!                                      configured key in the namespace git: signing_failed
//!   7. the seal (Sealer::seal), kept by the gate for the land's entry and memos
//! ```

use std::path::PathBuf;

use swarmops_api::{ErrorCode, OpError};
use swarmops_core::{Changeset, ChangesetId, CodecError};
use swarmops_git::sign::Sealer;
use swarmops_repo::land::Seal;

use super::file::{Format, Signing};
use super::gate::Gate;
use super::sshsig::{Armor, PublicKey};
use super::tool::{self, Tool};
use crate::error;
use crate::serve::refused;

/// The namespace a commit's ssh signature is made in.
const NAMESPACE: &[u8] = b"git";

/// The seal of `unsigned`, the changeset an attempt of a land would write, signed as the gate's
/// identity by the steps of [the module documentation](self).
pub(super) fn seal(gate: &Gate<'_>, unsigned: &Changeset) -> Result<Seal, OpError> {
    let ops = gate.ops;
    let env = ops.signer_env();

    // 1. The file again, and the lander's keys in it.
    let Some(signing) = Signing::load(ops)? else {
        return Err(not_listed(gate.who.agent(), "is gone, and lists no key of"));
    };

    // 2. The configured key's public half: one of theirs, or no tool runs.
    let (key_file, public) = configured_key(gate, &signing)?;
    let tool = Tool::find(env)?;

    // 3. The payload, from one sealer for the request.
    let mut slot = gate.sealer.borrow_mut();
    let sealer = slot.get_or_insert_with(|| Sealer::new(&ops.repo, ops.signing_memo_key()));
    let payload = sealer.payload(unsigned).map_err(error::op)?;

    // 4. The signature: an armor of the configured key, in the namespace git, or a failure.
    let armor = tool.sign(&key_file, &payload)?;
    match Armor::read(&armor) {
        Some(read) if read.namespace == NAMESPACE && read.key == public => {}
        Some(_) => {
            return Err(tool::failed(
                "sign",
                Some(0),
                false,
                "signed with another key",
            ));
        }
        None => return Err(tool::failed("sign", Some(0), false, "printed no signature")),
    }

    // 5. The seal, kept.
    let (seal, oid) = sealer.seal(unsigned, &payload, &armor).map_err(error::op)?;
    let internal = |e: CodecError| OpError::new(ErrorCode::Internal, e.to_string());
    let made = seal.clone().apply(unsigned).map_err(internal)?;
    let id = ChangesetId::new(made.encode_hashed().map_err(internal)?.0.id());
    gate.sealed.borrow_mut().push((id, oid));
    Ok(seal)
}

/// The key the gate's identity signs with, its file and its public half: one of the keys
/// `signing` lists for the identity. `signer_not_listed` when it lists none, or not this one;
/// `signing_key_unset` when no key is configured. No tool runs.
pub(super) fn configured_key(
    gate: &Gate<'_>,
    signing: &Signing,
) -> Result<(PathBuf, PublicKey), OpError> {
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
