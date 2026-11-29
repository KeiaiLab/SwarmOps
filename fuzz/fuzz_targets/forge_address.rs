//! The forge seam's address rules (M41-2) never panic, and never give an address off the
//! remote's API base. The input is split at its first `\n` into a base and a text; when
//! `ApiBase::parse` takes the base, the text goes to both rules:
//!
//! ```text
//! base \n text ─▶ fuzz_path(base, text)    (an endpoint's path)
//!              ─▶ fuzz_follow(base, text)  (an address an answer named)
//! a Some: the base's scheme; an authority whose host_key is the base's; a path whose segments,
//!         split and percent-decoded here, begin with the base's and hold no `.` or `..`
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_git::transport::host_key;
use swarmops_ops::forge::{ApiBase, fuzz_follow, fuzz_path};

/// `address` cut by this target: its scheme, lower-cased; its authority, up to the first `/` or
/// `?`; and its path, up to the `?`.
fn parts(address: &str) -> (String, &str, &str) {
    let (scheme, rest) = address.split_once("://").expect("a scheme");
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let path = tail.split('?').next().unwrap_or_default();
    (scheme.to_ascii_lowercase(), authority, path)
}

/// The segments of `path`, each percent-decoded byte by byte (an invalid escape left as it is).
fn segments(path: &str) -> Vec<Vec<u8>> {
    let Some(path) = path.strip_prefix('/') else {
        return Vec::new();
    };
    path.split('/')
        .map(|segment| {
            let bytes = segment.as_bytes();
            let mut out = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let hex = bytes
                    .get(at + 1..at + 3)
                    .and_then(|hex| std::str::from_utf8(hex).ok())
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                match (bytes[at], hex) {
                    (b'%', Some(byte)) => {
                        out.push(byte);
                        at += 3;
                    }
                    (byte, _) => {
                        out.push(byte);
                        at += 1;
                    }
                }
            }
            out
        })
        .collect()
}

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let Some((base, rest)) = text.split_once('\n') else {
        return;
    };
    let Ok(api) = ApiBase::parse(base) else {
        return;
    };
    let (scheme, authority, path) = parts(api.as_str());
    let https = scheme == "https";
    let own_host = host_key(authority, https).expect("the base's host key");
    assert_eq!(own_host, api.host());
    let own = segments(path);

    for address in [fuzz_path(base, rest), fuzz_follow(base, rest)]
        .into_iter()
        .flatten()
    {
        let (got_scheme, got_authority, got_path) = parts(&address);
        assert_eq!(got_scheme, scheme, "{address}");
        assert_eq!(
            host_key(got_authority, https).as_deref(),
            Some(api.host()),
            "{address}"
        );
        let got = segments(got_path);
        assert!(got.starts_with(&own), "{address}");
        for segment in &got {
            assert!(segment != b"." && segment != b"..", "{address}");
        }
    }
});
