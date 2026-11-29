//! The reading of a commit's signature against the signing file: what `show --signed` and
//! `log --signed` report for a changeset.
//!
//! ```text
//!   1. the changeset's gpgsig header      none: `none`
//!      (Sealer::signed_commit)            no marker git writes: `bad`
//!                                         OpenPGP or X.509: `unknown_key`, no tool is run
//!   2. the armor's key                    no armor of this layout: `bad`
//!   3. the file's tables                  no table holds the key (or no file): `unknown_key`
//!   4. the tool (ssh-keygen -Y verify)    missing: signer_tool_missing
//!      over the commit without its header exit 0: `good`, else `bad`
//! ```
//!
//! The bytes the tool is sent are the commit the changeset exports to, so an import that exports
//! to a new commit (one made with a loss, or above one) reads `bad`: its signature covers a
//! commit this store no longer exports. The tool runs for a key a table lists, and only then:
//! the armor names the key, so an unknown key needs no run. This build runs no `gpg`: an
//! OpenPGP signature cannot be checked here and is `unknown_key` with its format named, as an
//! X.509 one is.

use swarmops_api::{Identity, OpError, SignatureFormat, SignatureReport, SignatureStatus};
use swarmops_core::ChangesetId;
use swarmops_git::SignatureKind;
use swarmops_git::sign::Sealer;

use super::file::Format;
use super::gate::Gate;
use super::sshsig::Armor;
use super::tool::Tool;
use crate::error;

/// The identity a request that only reads is given to make its gate: a reader holds no key.
const READER: &str = "swarmops/reader";

/// The `signer` of a signature by the store's own key.
const STORE: &str = "store";

/// The identity of a reading request ([`READER`]), which the request's gate borrows.
pub(crate) fn reader() -> Result<Identity, OpError> {
    Identity::parse(READER)
}

/// What checking the signature of changeset `id` finds, by the steps of [the module
/// documentation](self). `sealer` is the request's, which keeps what it derives from one
/// changeset to the next. A missing tool is `signer_tool_missing` and an invalid file
/// `signing_file_invalid`, each only when the check needs them; a tool that does not end is
/// `signing_failed`.
pub(crate) fn status(
    gate: &Gate<'_>,
    sealer: &mut Sealer<'_>,
    id: ChangesetId,
) -> Result<SignatureReport, OpError> {
    // 1. The header, and the format its first line gives.
    let Some(commit) = sealer.signed_commit(id).map_err(error::op)? else {
        return Ok(SignatureReport::new(SignatureStatus::None));
    };
    let format = match commit.kind {
        Some(SignatureKind::Ssh) => SignatureFormat::Ssh,
        Some(SignatureKind::Pgp) => return Ok(unchecked(SignatureFormat::Openpgp)),
        Some(SignatureKind::X509) => return Ok(unchecked(SignatureFormat::X509)),
        _ => return Ok(SignatureReport::new(SignatureStatus::Bad)),
    };

    // 2. The key the armor names: no armor, no signature.
    let Some(armor) = Armor::read(&commit.signature) else {
        return Ok(of_format(SignatureStatus::Bad, format));
    };
    let key = armor.key.to_string();

    // 3. The tables: a key none holds is unknown, and no tool runs for it.
    let Some(signer) = gate.owner(Format::Ssh, &key)? else {
        let mut report = of_format(SignatureStatus::UnknownKey, format);
        report.key = Some(key);
        return Ok(report);
    };

    // 4. The tool, over the commit as the store exports it.
    let tool = Tool::find(gate.ops.signer_env())?;
    let good = tool.verify(&commit.signature, &commit.payload)?;
    let status = if good {
        SignatureStatus::Good
    } else {
        SignatureStatus::Bad
    };
    let mut report = of_format(status, format);
    report.signer = Some(signer);
    report.key = Some(key);
    Ok(report)
}

/// The report of a signature in a format this build does not check.
fn unchecked(format: SignatureFormat) -> SignatureReport {
    of_format(SignatureStatus::UnknownKey, format)
}

/// A report of `status` that names `format`.
fn of_format(status: SignatureStatus, format: SignatureFormat) -> SignatureReport {
    let mut report = SignatureReport::new(status);
    report.format = Some(format);
    report
}

/// The `signer` the file gives for a key of `format` whose text is `key`: the `who` of the
/// `[[signer]]` that holds it as written, or `store` for the `[store]` key.
pub(super) fn signer_of(file: &super::file::Signing, format: Format, key: &str) -> Option<String> {
    let store = || {
        let own = file.store()?;
        (own.format() == format && own.text() == key).then(|| STORE.to_owned())
    };
    file.owner(format, key).map(str::to_owned).or_else(store)
}
