//! The status lines of `gpg --verify` (M42, OpenPGP) are what a tool printed, whatever that was:
//! their reader never panics, and it says `Good` only for one good signature by a primary key of
//! 40 hex digits: exactly one `GOODSIG` and one `VALIDSIG` line after the tool's marker, and no
//! line that says a signature is bad, expired, revoked or in error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_ops::signing::fuzz_gpg_status;
use swarmops_ops::signing::gpgstatus::Outcome;

/// How many lines of `text` start with the marker and then `keyword` and a space or the end.
fn lines_of(text: &str, keyword: &str) -> usize {
    text.lines()
        .filter_map(|line| line.strip_prefix("[GNUPG:] "))
        .filter(|rest| rest.split_ascii_whitespace().next() == Some(keyword))
        .count()
}

fuzz_target!(|data: &[u8]| {
    let verdict = fuzz_gpg_status(data);
    let text = String::from_utf8_lossy(data);

    // 1. A key id or a fingerprint it gives is of its width, in lowercase hex.
    let hex = |text: &str, width: usize| {
        text.len() == width && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    if let Some(primary) = &verdict.primary {
        assert!(hex(primary, 40), "{primary}");
    }
    if let Some(keyid) = &verdict.keyid {
        assert!(hex(keyid, 16), "{keyid}");
    }

    match verdict.outcome {
        // 2. Good: one good and one valid line, a primary key, and no line that says otherwise.
        Outcome::Good => {
            assert_eq!(lines_of(&text, "GOODSIG"), 1);
            assert_eq!(lines_of(&text, "VALIDSIG"), 1);
            assert!(verdict.primary.is_some());
            for bad in [
                "BADSIG",
                "EXPSIG",
                "EXPKEYSIG",
                "REVKEYSIG",
                "ERRSIG",
                "NO_PUBKEY",
            ] {
                assert_eq!(lines_of(&text, bad), 0, "{bad}");
            }
        }
        // 3. No key: no line of a good signature, and a line that says the key is missing.
        Outcome::NoKey => {
            assert_eq!(lines_of(&text, "GOODSIG"), 0);
            assert_eq!(lines_of(&text, "VALIDSIG"), 0);
            assert!(lines_of(&text, "ERRSIG") + lines_of(&text, "NO_PUBKEY") > 0);
        }
        _ => {}
    }
});
