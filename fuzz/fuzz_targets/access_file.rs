//! The access file (M14, and the `check` grant of M32-8) is text a store's operator writes and
//! another account may change: its reader never panics, refuses in one line with a line number
//! and no path, and what it reads is as the file's rules say.
//!
//! ```text
//! accepted: version = 1; each [[grant]] a who, and read, push, force, land and check lists of
//!           patterns the one grammar takes, no force that covers main; [checks] with a
//!           retention_days from 1 to 3,650, else 90; a caller a grant of `check` names may
//!           record exactly the check names that grant lists, and no one else may
//! refused:  E_POLICY_DENIED `access_file_invalid`, `details.line` from 1 to the input's lines,
//!           a message of one line that names access.toml
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_api::Identity;
use swarmops_ops::check::MAX_RETENTION_DAYS;
use swarmops_ops::serve::access::fuzz_access_file;

/// Callers and check names the accepted file is asked about.
const WHO: [&str; 4] = ["ci/runner-1", "person/ada", "agent/worker-17", "x/y"];
const CHECKS: [&str; 4] = ["unit", "docs", "github/lint", "a-b_c"];

fuzz_target!(|data: &[u8]| {
    match fuzz_access_file(data) {
        Ok(access) => {
            // 1. How long results stay: inside the bound, whatever the file said.
            let days = access.retention_days();
            assert!((1..=MAX_RETENTION_DAYS).contains(&days), "{days}");

            // 2. The grant the record is judged by and the one a result is counted by agree.
            for who in WHO {
                let identity = Identity::parse(who).expect("an identity");
                for name in CHECKS {
                    let may = access.check_record(&identity, name);
                    assert_eq!(may.is_ok(), access.grants_check(who, name), "{who} {name}");
                    if let Err(error) = may {
                        let reason = error.details["reason"].as_str().unwrap_or_default();
                        assert!(
                            matches!(reason, "unknown_identity" | "not_granted"),
                            "{error:?}"
                        );
                    }
                }
            }

            // 3. A word that is no identity counts for nothing.
            for actor in ["", "ci", "ci/", "/a", "ci/.a", "a b/c", "x/y/z"] {
                assert!(!access.grants_check(actor, "unit"), "{actor:?}");
            }
        }
        Err(error) => {
            assert_eq!(error.code, "E_POLICY_DENIED", "{error:?}");
            assert_eq!(error.details["reason"], "access_file_invalid", "{error:?}");
            assert!(!error.message.contains('\n'), "{:?}", error.message);
            assert!(error.message.contains("access.toml"), "{:?}", error.message);
            let lines = u64::try_from(data.iter().filter(|&&b| b == b'\n').count()).unwrap() + 1;
            let line = error.details["line"].as_u64().expect("a line");
            assert!((1..=lines).contains(&line), "line {line} of {lines}");
        }
    }
});
