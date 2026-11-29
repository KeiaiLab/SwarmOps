//! The status lines of `gpg --status-fd=1 --verify` (M42, OpenPGP): what a check of a detached
//! signature says, read by the tool's documented machine-readable output and nothing else.
//! SwarmOps reads no OpenPGP packet.

/// What a check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// One signature, cryptographically valid and made by a key that is neither expired nor
    /// revoked: the tool accepts it.
    Good,
    /// Anything the tool does not accept: a signature over other bytes, by an expired or a
    /// revoked key, an error, more than one signature, or no signature.
    Bad,
    /// The signing key is not in the keyring: the tool cannot say.
    NoKey,
}

/// A check's answer, with what the lines say of the key.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Verdict {
    /// What the check found.
    pub outcome: Outcome,
    /// The primary key's fingerprint, 40 lowercase hex digits, when the lines give one
    /// (`VALIDSIG`'s last field): the key a signing file lists, whatever subkey signed.
    pub primary: Option<String>,
    /// The signing key's id, 16 lowercase hex digits, when the lines give one.
    pub keyid: Option<String>,
}

/// What every line starts with: the tool's marker for a status line.
const MARKER: &str = "[GNUPG:] ";

/// The reason `ERRSIG` gives for a key the keyring does not hold.
const NO_PUBLIC_KEY: &str = "9";

/// The fields `VALIDSIG` has: the last is the primary key's fingerprint.
const VALIDSIG_FIELDS: usize = 10;

/// The verdict the status lines `status` give.
///
/// Only lines that start with the marker are read, and of those:
///
/// - `GOODSIG` is a good signature; `BADSIG`, `EXPSIG`, `EXPKEYSIG` and `REVKEYSIG` are not (a
///   signature over other bytes, one that has expired, one by a key that has expired or been
///   revoked), and neither is an `ERRSIG` other than for a missing key.
/// - `ERRSIG` for a missing key (reason 9), and `NO_PUBKEY`, say the key is not in the keyring.
/// - `VALIDSIG` says the signature is cryptographically correct, whichever of those it is
///   beside, and its last field is the primary key's fingerprint: the key a signing file lists,
///   whether the primary key or a subkey of it made the signature.
///
/// The verdict is [`Outcome::Good`] only for exactly one `GOODSIG` and exactly one `VALIDSIG`
/// with a primary key of 40 hex digits, and no line of any other kind of result. A key that is
/// not in the keyring, with no other result, is [`Outcome::NoKey`]. Everything else, nothing at
/// all included, is [`Outcome::Bad`]: this reader never gives `Good` for a line it does not
/// know.
pub fn read(status: &[u8]) -> Verdict {
    let text = String::from_utf8_lossy(status);
    let mut good = 0_usize;
    let mut other = 0_usize;
    let mut missing = 0_usize;
    let mut valid: Vec<Option<String>> = Vec::new();
    let mut keyids: Vec<String> = Vec::new();
    for line in text.lines() {
        let Some(line) = line.strip_prefix(MARKER) else {
            continue;
        };
        let mut fields = line.split_ascii_whitespace();
        let Some(keyword) = fields.next() else {
            continue;
        };
        match keyword {
            "GOODSIG" => {
                good += 1;
                keyids.extend(keyid_of(fields.next()));
            }
            "BADSIG" | "EXPSIG" | "EXPKEYSIG" | "REVKEYSIG" => {
                other += 1;
                keyids.extend(keyid_of(fields.next()));
            }
            "ERRSIG" => {
                // ERRSIG <keyid> <pkalgo> <hashalgo> <class> <time> <rc> [<fpr>]
                let keyid = keyid_of(fields.next());
                let reason = fields.nth(4);
                if reason == Some(NO_PUBLIC_KEY) {
                    missing += 1;
                } else {
                    other += 1;
                }
                keyids.extend(keyid);
            }
            "NO_PUBKEY" => {
                missing += 1;
                keyids.extend(keyid_of(fields.next()));
            }
            "VALIDSIG" => valid.push(primary_of(fields)),
            _ => {}
        }
    }
    keyids.sort();
    keyids.dedup();
    let keyid = (keyids.len() == 1).then(|| keyids.swap_remove(0));
    let primary = match valid.as_slice() {
        [one] => one.clone(),
        _ => None,
    };

    let outcome = match (good, other, missing, valid.len()) {
        (1, 0, 0, 1) if primary.is_some() => Outcome::Good,
        (0, 0, 1.., 0) => Outcome::NoKey,
        _ => Outcome::Bad,
    };
    Verdict {
        outcome,
        primary,
        keyid,
    }
}

/// The key id in `field`, in lowercase: 16 hex digits, or `None`.
fn keyid_of(field: Option<&str>) -> Option<String> {
    let id = field?;
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

/// The primary key's fingerprint of the fields of a `VALIDSIG` line, in lowercase: its tenth
/// field, 40 hex digits; `None` for a line with fewer fields or another last one.
fn primary_of<'a>(fields: impl Iterator<Item = &'a str>) -> Option<String> {
    // The keyword is read: nine more fields follow the signing key's fingerprint, then the
    // primary's, so ten in all.
    let fields: Vec<&str> = fields.take(VALIDSIG_FIELDS + 1).collect();
    if fields.len() != VALIDSIG_FIELDS {
        return None;
    }
    let primary = fields[VALIDSIG_FIELDS - 1];
    (primary.len() == 40 && primary.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| primary.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::{Outcome, Verdict, read};

    const SUB: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const PRIMARY: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
    const KEYID: &str = "89ABCDEF01234567";

    /// The status lines of `body`, each after the marker.
    fn lines(body: &[&str]) -> Vec<u8> {
        let mut text = String::new();
        for line in body {
            text.push_str("[GNUPG:] ");
            text.push_str(line);
            text.push('\n');
        }
        text.into_bytes()
    }

    /// A case of `what_the_tool_does_not_accept_is_bad`: what it is, the lines, and the primary
    /// key and key id they name.
    type Case<'a> = (&'a str, Vec<u8>, Option<&'a str>, Option<&'a str>);

    fn goodsig() -> String {
        format!("GOODSIG {KEYID} Ada <ada@example.test>")
    }

    fn validsig() -> String {
        format!("VALIDSIG {SUB} 2026-01-01 1700000000 0 4 0 22 10 00 {PRIMARY}")
    }

    fn verdict(outcome: Outcome, primary: Option<&str>, keyid: Option<&str>) -> Verdict {
        Verdict {
            outcome,
            primary: primary.map(str::to_ascii_lowercase),
            keyid: keyid.map(str::to_ascii_lowercase),
        }
    }

    #[test]
    fn one_good_signature_is_good_and_names_the_primary_key() {
        let status = lines(&[
            "NEWSIG",
            "KEY_CONSIDERED 0123456789ABCDEF0123456789ABCDEF01234567 0",
            "SIG_ID abc 2026-01-01 1700000000",
            &goodsig(),
            &validsig(),
            "TRUST_ULTIMATE 0 pgp",
        ]);
        let expected = verdict(Outcome::Good, Some(PRIMARY), Some(KEYID));
        assert_eq!(read(&status), expected);

        // The order of the two lines does not matter, and a line break of two bytes is one.
        let swapped = lines(&[&validsig(), &goodsig()]);
        assert_eq!(read(&swapped), expected);
        let crlf = String::from_utf8(status).unwrap().replace('\n', "\r\n");
        assert_eq!(read(crlf.as_bytes()), expected);
    }

    #[test]
    fn what_the_tool_does_not_accept_is_bad() {
        let expkey = format!("EXPKEYSIG {KEYID} Ada <ada@example.test>");
        let revkey = format!("REVKEYSIG {KEYID} Ada <ada@example.test>");
        let expsig = format!("EXPSIG {KEYID} Ada <ada@example.test>");
        let badsig = format!("BADSIG {KEYID} Ada <ada@example.test>");
        let errsig = format!("ERRSIG {KEYID} 1 10 00 1700000000 4 {SUB}");
        let short = format!("VALIDSIG {SUB} 2026-01-01 1700000000");
        let weak = format!("VALIDSIG {SUB} 2026-01-01 1700000000 0 4 0 22 10 00 not-a-fingerprint");
        let cases: Vec<Case<'_>> = vec![
            (
                "a bad signature",
                lines(&["NEWSIG", &badsig]),
                None,
                Some(KEYID),
            ),
            (
                "an expired key",
                lines(&[&expkey, &validsig()]),
                Some(PRIMARY),
                Some(KEYID),
            ),
            (
                "a revoked key",
                lines(&[&revkey, &validsig()]),
                Some(PRIMARY),
                Some(KEYID),
            ),
            (
                "an expired signature",
                lines(&[&expsig, &validsig()]),
                Some(PRIMARY),
                Some(KEYID),
            ),
            (
                "an error that is not a missing key",
                lines(&[&errsig]),
                None,
                Some(KEYID),
            ),
            (
                "a good signature with no valid one",
                lines(&[&goodsig()]),
                None,
                Some(KEYID),
            ),
            (
                "a valid one with no good one",
                lines(&[&validsig()]),
                Some(PRIMARY),
                None,
            ),
            (
                "a good and a bad signature",
                lines(&[&goodsig(), &validsig(), &badsig]),
                Some(PRIMARY),
                Some(KEYID),
            ),
            (
                "two good signatures",
                lines(&[&goodsig(), &validsig(), &goodsig(), &validsig()]),
                None,
                Some(KEYID),
            ),
            (
                "a valid line that is cut short",
                lines(&[&goodsig(), &short]),
                None,
                Some(KEYID),
            ),
            (
                "a primary key that is no fingerprint",
                lines(&[&goodsig(), &weak]),
                None,
                Some(KEYID),
            ),
            ("no data", lines(&["NODATA 3"]), None, None),
            ("nothing", Vec::new(), None, None),
            (
                "text that is not a status line",
                b"GOODSIG 89ABCDEF01234567 x\n".to_vec(),
                None,
                None,
            ),
            (
                "a marker that is not at the start",
                format!(" [GNUPG:] {}\n [GNUPG:] {}\n", goodsig(), validsig()).into_bytes(),
                None,
                None,
            ),
        ];
        for (what, status, primary, keyid) in cases {
            assert_eq!(
                read(&status),
                verdict(Outcome::Bad, primary, keyid),
                "{what}"
            );
        }
    }

    #[test]
    fn a_key_the_keyring_lacks_is_no_key() {
        let errsig = format!("ERRSIG {KEYID} 1 10 00 1700000000 9 {SUB}");
        let by_id = format!("NO_PUBKEY {KEYID}");
        let expected = verdict(Outcome::NoKey, None, Some(KEYID));
        assert_eq!(read(&lines(&["NEWSIG", &errsig, &by_id])), expected);
        assert_eq!(read(&lines(&[&errsig])), expected);
        assert_eq!(read(&lines(&[&by_id])), expected);

        // A good signature beside it is two signatures, and the missing key is not good.
        let both = lines(&[&goodsig(), &validsig(), &errsig, &by_id]);
        assert_eq!(read(&both).outcome, Outcome::Bad);
    }

    #[test]
    fn a_key_id_that_is_no_key_id_is_not_kept() {
        let odd = lines(&["BADSIG 12 Ada", "BADSIG ZZZZZZZZZZZZZZZZ Ada"]);
        assert_eq!(read(&odd), verdict(Outcome::Bad, None, None));
    }

    #[test]
    fn a_status_of_any_bytes_is_read_without_a_panic() {
        let mut bytes = lines(&[&goodsig(), &validsig()]);
        bytes.extend_from_slice(b"[GNUPG:] GOODSIG \xff\xfe\n[GNUPG:]\n[GNUPG:] \n\0\n");
        let _ = read(&bytes);
        let _ = read(&[0xff; 200]);
        let long = format!("[GNUPG:] VALIDSIG {}\n", "a ".repeat(10_000));
        assert_eq!(read(long.as_bytes()).outcome, Outcome::Bad);
    }
}
