//! A check record's report file (M32-2), as `check record --report` reads it, never panics: it is
//! refused as `E_INVALID_ARG` (`report`) or read as a version 1 report within its bounds, and the
//! report read is the one its own encoding reads as again.
//!
//! ```text
//! bytes ─▶ check::record::parse_report
//! accepted: version 1, at most 1,000 findings, a log digest of 64 lowercase hex digits if any,
//!           at most 1 MiB encoded; encoded as its blob holds it and read again, the same report
//! refused:  E_INVALID_ARG, exit 2, details.reason report, a message of one line
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_ops::check::record::{encode_report, parse_report};
use swarmops_ops::check::{MAX_CHECK_REPORT_BLOB_BYTES, MAX_RECORD_FINDINGS};

fuzz_target!(|data: &[u8]| {
    match parse_report(data) {
        Ok(report) => {
            assert_eq!(report.version, 1);
            assert!(report.findings.len() <= MAX_RECORD_FINDINGS);
            if let Some(digest) = &report.log_digest {
                assert_eq!(digest.len(), 64, "{digest:?}");
                assert!(
                    digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                );
            }
            let encoded = encode_report(&report).expect("an accepted report encodes");
            assert!(u64::try_from(encoded.len()).unwrap() <= MAX_CHECK_REPORT_BLOB_BYTES);
            let again = parse_report(&encoded).expect("its own encoding reads");
            assert_eq!(again, report);
        }
        Err(error) => {
            assert_eq!(error.code, "E_INVALID_ARG");
            assert_eq!((error.exit, error.retryable), (2, false));
            assert_eq!(error.details["reason"], "report");
            assert!(!error.message.contains('\n'), "{error:?}");
        }
    }
});
