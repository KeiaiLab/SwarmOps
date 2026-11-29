//! Signed commits (M42): who may sign with which key, which targets require a signed land, and
//! the user's tool that signs and checks.
//!
//! ```text
//!   signing.toml ─ file ──► who signs with which key, and the targets that need a signed land
//!   ssh-keygen, gpg ─ tool ► `-Y sign` and `-Y verify`, `-bsau` and `--verify`, bounded, with a
//!                            cleared environment
//!                   sshsig ► the key and the namespace an ssh signature's armor names
//!                gpgstatus ► what `gpg --verify`'s status lines say of a signature
//! ```
//!
//! SwarmOps runs the user's `ssh-keygen` or `gpg` and holds no private key. The modules
//! after the three above are the later units': the gate that asks the file for a target's rule,
//! the seal a land is signed with, the reading of signatures, the rewriting of signed lands and
//! the intake of signed moves.

pub mod file;
pub(crate) mod gate;
pub mod gpgstatus;
mod intake;
mod rewrite;
mod seal;
pub mod sshsig;
pub mod tool;
pub(crate) mod verify;

/// The signing file's reader for the fuzz targets: the rules `bytes` give, or the refusal.
#[cfg(feature = "fuzzing")]
pub fn fuzz_signing_file(bytes: &[u8]) -> Result<file::Signing, swarmops_api::OpError> {
    file::Signing::parse(bytes)
}

/// The reader of `gpg`'s status lines for the fuzz targets: the verdict `bytes` give.
#[cfg(feature = "fuzzing")]
pub fn fuzz_gpg_status(bytes: &[u8]) -> gpgstatus::Verdict {
    gpgstatus::read(bytes)
}

/// The readers of an ssh signature's armor and of a public key for the fuzz targets: the armor
/// `bytes` is, if it is one. The key blob reader and both readers of a public key's line run on
/// the same bytes.
#[cfg(feature = "fuzzing")]
pub fn fuzz_sshsig(bytes: &[u8]) -> Option<sshsig::Armor> {
    let _ = sshsig::PublicKey::from_blob(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        let _ = sshsig::PublicKey::parse(text);
        let _ = sshsig::PublicKey::parse_line(text);
    }
    sshsig::Armor::read(bytes)
}
