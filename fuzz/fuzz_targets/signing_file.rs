//! The signing file (M42-1) is text a store's operator writes and a stranger may have changed:
//! its reader never panics, refuses in one line with a line number or a size and no path, and
//! what it reads is as the file's rules say.
//!
//! ```text
//! accepted: version = 1; each [[signer]] a who of two segments, a format and a key that
//!           belongs to it alone; [store]; each [[target]] a non-empty ref, a land and a since
//!           that is 40 lowercase hex digits
//! refused:  E_POLICY_DENIED `signing_file_invalid`, `details.line` (and no `bytes`), a message
//!           of one line that names signing.toml
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_ops::signing::file::{Format, LandBy};
use swarmops_ops::signing::fuzz_signing_file;
use swarmops_ops::signing::sshsig::PublicKey;

fuzz_target!(|data: &[u8]| {
    match fuzz_signing_file(data) {
        Ok(signing) => {
            // 1. Each key it holds is one of its format: an ssh key reads again as it is
            // written, a fingerprint is 40 lowercase hex digits.
            if let Some(key) = signing.store() {
                well_formed(key.format(), key.text());
            }

            // 2. A ref no table names has no rule; one it names has a rule that names it.
            for name in ["main", "release/1", "feature/a/b", "x"] {
                if let Some(target) = signing.rule(name) {
                    assert!(target.names(name), "{name}");
                    assert!(matches!(target.land(), LandBy::Lander | LandBy::Store));
                    if let Some(since) = target.since() {
                        well_formed(Format::Openpgp, since);
                    }
                }
            }
        }
        Err(error) => {
            assert_eq!(error.code, "E_POLICY_DENIED", "{error:?}");
            assert_eq!(error.details["reason"], "signing_file_invalid", "{error:?}");
            assert!(!error.message.contains('\n'), "{:?}", error.message);
            assert!(
                error.message.contains("signing.toml"),
                "{:?}",
                error.message
            );
            assert!(error.details.contains_key("line"), "{error:?}");
        }
    }
});

/// `text` is a key of `format`: an ssh key that reads again and writes as it was, or 40
/// lowercase hex digits.
fn well_formed(format: Format, text: &str) {
    match format {
        Format::Ssh => {
            let key = PublicKey::parse(text).expect("a key the file accepted reads again");
            assert_eq!(key.to_string(), text);
        }
        _ => {
            assert_eq!(text.len(), 40, "{text:?}");
            assert!(
                text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "{text:?}"
            );
        }
    }
}
