//! The required list (M32-15) is text a store's operator writes and another account may change:
//! its reader never panics, refuses in one line with a line number or a size and no path, and
//! what it reads is as the file's rules say.
//!
//! ```text
//! accepted: version = 1; each [[target]] 1 to 64 refs, a stage, 1 to 64 names of 1 to 128 bytes
//!           with no control character and no space, none twice
//! refused:  E_POLICY_DENIED `rules_file_invalid`, `details.line` (and no `bytes`), a message of
//!           one line that names rules.toml
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_ops::check::fuzz_rules_file;

fuzz_target!(|data: &[u8]| {
    match fuzz_rules_file(data) {
        Ok(targets) => {
            for (refs, _stage, require) in targets {
                assert!((1..=64).contains(&refs), "{refs}");
                assert!((1..=64).contains(&require.len()), "{require:?}");
                for (at, name) in require.iter().enumerate() {
                    assert!((1..=128).contains(&name.len()), "{name:?}");
                    assert!(
                        !name.chars().any(|c| c.is_control() || c == ' '),
                        "{name:?}"
                    );
                    assert!(!require[..at].contains(name), "{name:?} twice");
                }
            }
        }
        Err(error) => {
            assert_eq!(error.code, "E_POLICY_DENIED", "{error:?}");
            assert_eq!(error.details["reason"], "rules_file_invalid", "{error:?}");
            assert!(!error.message.contains('\n'), "{:?}", error.message);
            assert!(error.message.contains("rules.toml"), "{:?}", error.message);
            assert!(error.details.contains_key("line"), "{error:?}");
        }
    }
});
