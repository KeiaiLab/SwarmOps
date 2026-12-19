//! A stand-in for `gpg`, for the tests of OpenPGP signing: SwarmOps asks the host's `gpg` to sign
//! a commit's bytes and to check a signature, and a test must neither need a key of the host's
//! nor depend on what the host's GnuPG would print.
//!
//! ```text
//!   SwarmOps ── SWARMOPS_GPG=<dir>/gpg ── the stand-in
//!                 -bsau <fingerprint>                      stdin: the payload ──► an armor
//!                 --status-fd=1 --verify <sig> -           stdin: the payload ──► status lines
//! ```
//!
//! It is a [`FakeSigner`] with another script, and answers a function of its input as that does
//! ([`FakeGpg`] derefs to it for the queued instructions and the record of runs). A key
//! ([`FakeGpg::key`]) is a fingerprint of 40 lowercase hex digits made from its name, and a file
//! of the stand-in's keyring that holds its state, `good`. A sign by a key not in the keyring
//! exits 2 and prints nothing. The armor is the marker lines of an OpenPGP signature around the
//! base64 of the signing key's fingerprint, the primary key's, and the CRC and the length of what
//! the run read on stdin. A verify decodes the signature it is given and works the two numbers
//! out again, and prints the documented status lines (`[GNUPG:] ...`) of what it finds:
//!
//! | The signature | The status lines |
//! | --- | --- |
//! | by a key of the keyring, over the payload | `GOODSIG`, `VALIDSIG` (its last field the primary key) |
//! | over other bytes | `BADSIG`, exit 1 |
//! | by a key the keyring does not hold | `ERRSIG` (reason 9), `NO_PUBKEY`, exit 2 |
//! | by an expired key ([`FakeGpg::expire`]) | `EXPKEYSIG`, `VALIDSIG`, exit 0 |
//! | by a revoked key ([`FakeGpg::revoke`]) | `REVKEYSIG`, `VALIDSIG`, exit 0 |
//! | by a key that [`FakeGpg::exit_nonzero`] marks | `GOODSIG`, `VALIDSIG`, exit 1 |
//! | not a signature of this stand-in | `NODATA`, exit 2 |
//!
//! A key made as a subkey signer ([`FakeGpg::subkey`]) signs with a subkey: the first field of
//! `VALIDSIG` is the subkey's fingerprint and the last the primary key's.

use std::fs;
use std::ops::Deref;
use std::path::PathBuf;

use crate::signer::{FakeSigner, PROLOGUE};

/// The variable that names the `gpg` the product runs: `swarmops-ops`'s, which this crate cannot
/// name by its constant.
pub const GPG_ENV: &str = "SWARMOPS_GPG";

/// The armor's first line.
pub const BEGIN: &str = "-----BEGIN PGP SIGNATURE-----";

/// The armor's last line.
pub const END: &str = "-----END PGP SIGNATURE-----";

/// The part of the stand-in that signs or verifies.
const BODY: &str = r#"
mode= sigfile= user=
while [ $# -gt 0 ]; do
  case "$1" in
    --verify) mode=verify; sigfile=$2; shift 2 ;;
    -bsau) mode=sign; user=$2; shift 2 ;;
    *) shift ;;
  esac
done

case "$mode" in
  sign)
    [ -f "$dir/keys/$user" ] || exit 2
    signer=$user
    [ -f "$dir/keys/$user.sub" ] && signer=$(cat "$dir/keys/$user.sub")
    set -- $(cksum < "$dir/calls/$n/stdin")
    digits=$(printf '%010d%010d' "$1" "$2")
    echo '-----BEGIN PGP SIGNATURE-----'
    echo
    printf '%s%s%s' "$signer" "$user" "$digits" | base64
    echo '-----END PGP SIGNATURE-----'
    ;;
  verify)
    body=$(sed -e '/^-----/d' -e '/^$/d' "$sigfile" | base64 -d 2>/dev/null)
    if [ "${#body}" -ne 100 ]; then
      echo '[GNUPG:] NODATA 3'
      exit 2
    fi
    signer=$(printf %s "$body" | cut -c1-40)
    primary=$(printf %s "$body" | cut -c41-80)
    signed=$(printf %s "$body" | cut -c81-100)
    set -- $(cksum < "$dir/calls/$n/stdin")
    now=$(printf '%010d%010d' "$1" "$2")
    keyid=$(printf %s "$signer" | cut -c25-40 | tr a-f A-F)
    signer_uc=$(printf %s "$signer" | tr a-f A-F)
    primary_uc=$(printf %s "$primary" | tr a-f A-F)
    state=missing
    [ -f "$dir/keys/$primary" ] && state=$(cat "$dir/keys/$primary")
    if [ "$state" = missing ]; then
      echo "[GNUPG:] ERRSIG $keyid 1 10 00 1700000000 9 $signer_uc"
      echo "[GNUPG:] NO_PUBKEY $keyid"
      exit 2
    fi
    echo '[GNUPG:] NEWSIG'
    if [ "$signed" != "$now" ]; then
      echo "[GNUPG:] BADSIG $keyid Fake Signer <fake@example.invalid>"
      exit 1
    fi
    word=GOODSIG
    [ "$state" = expired ] && word=EXPKEYSIG
    [ "$state" = revoked ] && word=REVKEYSIG
    echo "[GNUPG:] $word $keyid Fake Signer <fake@example.invalid>"
    echo "[GNUPG:] VALIDSIG $signer_uc 2026-01-01 1700000000 0 4 0 22 10 00 $primary_uc"
    echo '[GNUPG:] TRUST_ULTIMATE 0 pgp'
    [ "$state" = exits1 ] && exit 1
    exit 0
    ;;
  *) exit 2 ;;
esac
"#;

/// A stand-in for `gpg` with its keyring, and the record of its runs.
#[derive(Debug)]
pub struct FakeGpg {
    /// The stand-in, which keeps the keyring in its `keys/` directory.
    inner: FakeSigner,
}

impl Default for FakeGpg {
    fn default() -> FakeGpg {
        FakeGpg::new()
    }
}

impl Deref for FakeGpg {
    type Target = FakeSigner;

    fn deref(&self) -> &FakeSigner {
        &self.inner
    }
}

impl FakeGpg {
    /// A stand-in with an empty keyring and no instruction queued.
    pub fn new() -> FakeGpg {
        let script = format!("{PROLOGUE}{BODY}");
        FakeGpg {
            inner: FakeSigner::build("gpg", &script),
        }
    }

    /// Puts the key `name` in the keyring, as `good`: its fingerprint.
    pub fn key(&self, name: &str) -> String {
        let fingerprint = fingerprint(name);
        self.set_state(&fingerprint, "good");
        fingerprint
    }

    /// Puts the key `name` in the keyring and makes its signatures by a subkey: its (primary)
    /// fingerprint, the one a signing file lists.
    pub fn subkey(&self, name: &str) -> String {
        let primary = self.key(name);
        let sub = fingerprint(&format!("{name}/subkey"));
        fs::write(self.keys().join(format!("{primary}.sub")), &sub).expect("write a subkey");
        primary
    }

    /// Takes the key `fingerprint` out of the keyring: a signature by it has no public key.
    pub fn forget(&self, fingerprint: &str) {
        fs::remove_file(self.keys().join(fingerprint)).expect("remove a key");
    }

    /// Makes the key `fingerprint` expired: its signatures read `EXPKEYSIG`.
    pub fn expire(&self, fingerprint: &str) {
        self.set_state(fingerprint, "expired");
    }

    /// Makes the key `fingerprint` revoked: its signatures read `REVKEYSIG`.
    pub fn revoke(&self, fingerprint: &str) {
        self.set_state(fingerprint, "revoked");
    }

    /// Makes the stand-in print the status lines of a good signature for the key `fingerprint`
    /// and then exit 1, which no check of GnuPG's does: a reader that trusts the lines alone is
    /// caught.
    pub fn exit_nonzero(&self, fingerprint: &str) {
        self.set_state(fingerprint, "exits1");
    }

    /// The armor a sign by the key `fingerprint` over `payload` prints, as the product's run
    /// would get it.
    pub fn sign(&self, fingerprint: &str, payload: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        use swarmops_process::{Command, Stdio};
        let mut child = Command::new(self.path())
            .args(["--batch", "-bsau", fingerprint])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run the stand-in");
        let mut pipe = child.stdin.take().expect("a piped stdin");
        pipe.write_all(payload).expect("write its stdin");
        drop(pipe);
        let output = child.wait_with_output().expect("wait for the stand-in");
        assert!(output.status.success(), "the stand-in signs: {output:?}");
        output.stdout
    }

    /// The keyring's directory.
    fn keys(&self) -> PathBuf {
        self.dir_path().join("keys")
    }

    /// Writes the state of the key `fingerprint`.
    fn set_state(&self, fingerprint: &str, state: &str) {
        fs::write(self.keys().join(fingerprint), state).expect("write a key's state");
    }
}

/// The fingerprint of the key `name`: 40 lowercase hex digits, made from the name. Two names
/// make two fingerprints.
pub fn fingerprint(name: &str) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for round in 0_u32..5 {
        let mut hash = 0x811c_9dc5_u32 ^ round.wrapping_mul(0x9e37_79b9);
        for byte in name.bytes() {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        let _ = write!(text, "{hash:08x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the stand-in's verify over `payload` with `armor`: its stdout and exit code.
    fn verify(gpg: &FakeGpg, armor: &[u8], payload: &[u8]) -> (String, Option<i32>) {
        use std::io::Write as _;
        use swarmops_process::{Command, Stdio};
        let sig = gpg.dir_path().join("work").join("sig");
        fs::write(&sig, armor).expect("write a signature");
        let mut child = Command::new(gpg.path())
            .args(["--batch", "--status-fd=1", "--verify"])
            .arg(&sig)
            .arg("-")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("run the stand-in");
        let mut pipe = child.stdin.take().expect("a piped stdin");
        pipe.write_all(payload).expect("write its stdin");
        drop(pipe);
        let output = child.wait_with_output().expect("wait");
        (
            String::from_utf8(output.stdout).expect("UTF-8 status lines"),
            output.status.code(),
        )
    }

    #[test]
    fn a_fingerprint_is_forty_lowercase_hex_digits_and_a_name_makes_one() {
        let a = fingerprint("a");
        assert_eq!(a.len(), 40);
        assert!(a.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_ne!(a, fingerprint("b"));
        assert_ne!(a, fingerprint("a/subkey"));
        assert_eq!(a, fingerprint("a"));
    }

    #[test]
    fn a_sign_prints_the_armor_of_its_key_and_a_verify_reads_it_back() {
        let gpg = FakeGpg::new();
        let key = gpg.key("a");
        let armor = gpg.sign(&key, b"payload");
        let text = String::from_utf8(armor.clone()).expect("text");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first(), Some(&BEGIN), "{text}");
        assert_eq!(lines.last(), Some(&END), "{text}");

        // 1. The payload it signed: good, the key twice (a primary key signs for itself).
        let (status, code) = verify(&gpg, &armor, b"payload");
        let upper = key.to_uppercase();
        assert_eq!(code, Some(0), "{status}");
        assert!(status.contains("[GNUPG:] GOODSIG "), "{status}");
        let valid = format!("VALIDSIG {upper} ");
        assert!(status.contains(&valid), "{status}");
        assert!(status.contains(&format!(" {upper}\n")), "{status}");

        // 2. One byte changed anywhere, or one more or fewer: bad.
        for at in 0..b"payload".len() {
            let mut changed = b"payload".to_vec();
            changed[at] ^= 1;
            let (status, code) = verify(&gpg, &armor, &changed);
            assert_eq!(code, Some(1), "byte {at}: {status}");
            assert!(status.contains("BADSIG"), "{status}");
        }
        assert!(verify(&gpg, &armor, b"payloa").0.contains("BADSIG"));
        assert!(verify(&gpg, &armor, b"payload\n").0.contains("BADSIG"));

        // 3. Not an armor of this stand-in.
        let (status, code) = verify(&gpg, b"nothing", b"payload");
        assert_eq!((status.as_str(), code), ("[GNUPG:] NODATA 3\n", Some(2)));
    }

    #[test]
    fn a_key_out_of_the_keyring_or_in_another_state_reads_as_its_status() {
        let gpg = FakeGpg::new();
        let (a, b, c, d) = (gpg.key("a"), gpg.key("b"), gpg.key("c"), gpg.subkey("d"));
        let (armor_a, armor_b) = (gpg.sign(&a, b"p"), gpg.sign(&b, b"p"));
        let (armor_c, armor_d) = (gpg.sign(&c, b"p"), gpg.sign(&d, b"p"));
        gpg.forget(&a);
        gpg.expire(&b);
        gpg.revoke(&c);

        let (status, code) = verify(&gpg, &armor_a, b"p");
        assert_eq!(code, Some(2), "{status}");
        assert!(status.contains(" 9 "), "{status}");
        assert!(status.contains("NO_PUBKEY"), "{status}");
        let (status, _) = verify(&gpg, &armor_b, b"p");
        assert!(
            status.contains("EXPKEYSIG") && status.contains("VALIDSIG"),
            "{status}"
        );
        let (status, _) = verify(&gpg, &armor_c, b"p");
        assert!(
            status.contains("REVKEYSIG") && status.contains("VALIDSIG"),
            "{status}"
        );

        // A subkey signs: the first field of VALIDSIG is the subkey's, the last the primary's.
        let (status, code) = verify(&gpg, &armor_d, b"p");
        assert_eq!(code, Some(0), "{status}");
        let sub = fingerprint("d/subkey").to_uppercase();
        let primary = d.to_uppercase();
        assert!(status.contains(&format!("VALIDSIG {sub} ")), "{status}");
        assert!(status.contains(&format!(" {primary}\n")), "{status}");
    }

    #[test]
    fn a_sign_by_a_key_not_in_the_keyring_prints_nothing() {
        let gpg = FakeGpg::new();
        let output = swarmops_process::Command::new(gpg.path())
            .args(["--batch", "-bsau", &fingerprint("nobody")])
            .env_clear()
            .stdin(swarmops_process::Stdio::null())
            .output()
            .expect("run the stand-in");
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout.len(), 0);
    }
}
