//! Where a forge request may go (M41-2): an address under the remote's API base, and nowhere
//! else.
//!
//! An endpoint names a path under the base ([`of_path`]); an address an answer names, such as a
//! next page, is a stranger's input, and is taken only when it lies under the base by the
//! base's own scheme, host key and path ([`followed`]). Either way the request goes to the base
//! as stored plus what is left, never to an address's own spelling of the scheme and the host.

use std::fmt::Write as _;

use swarmops_git::transport;

use super::ApiBase;

/// The longest path an endpoint names, and the longest address an answer may name, in bytes.
const MAX_ADDRESS_BYTES: usize = 2048;

/// The characters no path may hold: a quote, a backslash, a fragment's mark, a bracket or a
/// brace (curl would read the last four as a range or a set of requests, were it not told
/// `globoff`).
const REFUSED: &[u8] = b"\"\\#[]{}";

/// The address of `path` under `base`: the base as stored, then `path`; `None` when `path` breaks
/// the path rule: it starts with `/`, is at most 2048 bytes of visible ASCII without a quote, a
/// backslash, a `#`, a bracket or a brace, holds one `?` at most, and before it no empty
/// segment and no `.` or `..` segment, `%2e` read as `.`.
pub(super) fn of_path(base: &ApiBase, path: &str) -> Option<String> {
    if !path.starts_with('/') || path.len() > MAX_ADDRESS_BYTES || !rest_rule(path) {
        return None;
    }
    Some(format!("{}{path}", base.as_str()))
}

/// The address the answer's `address` names, when it is under `base`: at most 2048 bytes of
/// visible ASCII; the base's scheme; an authority, up to the first `/` or `?`, of the base's
/// host key; a path that starts with the base's by whole segments; and what is left, empty or
/// starting with `/` or `?`, under the path rule. The address given back is the base as stored
/// plus what is left. `None` for anything else.
pub(super) fn followed(base: &ApiBase, address: &str) -> Option<String> {
    if address.len() > MAX_ADDRESS_BYTES || !address.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }

    // 1. The scheme, the base's.
    let (scheme, rest) = address.split_once("://")?;
    let own = if base.is_https() { "https" } else { "http" };
    if !scheme.eq_ignore_ascii_case(own) {
        return None;
    }

    // 2. The authority, of the base's host key.
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if transport::host_key(authority, base.is_https()).as_deref() != Some(base.host()) {
        return None;
    }

    // 3. The base's path by whole segments, then what is left.
    let left = tail.strip_prefix(base_path(base))?;
    if !(left.is_empty() || left.starts_with(['/', '?'])) || !rest_rule(left) {
        return None;
    }
    Some(format!("{}{left}", base.as_str()))
}

/// The path of `base`: what follows its authority, empty when it has none.
fn base_path(base: &ApiBase) -> &str {
    let text = base.as_str();
    let rest = text.split_once("://").map_or("", |(_, rest)| rest);
    rest.find('/').map_or("", |at| &rest[at..])
}

/// Whether `rest`, empty or starting with `/` or `?`, keeps the path rule's bytes, its one `?`,
/// and its segments.
fn rest_rule(rest: &str) -> bool {
    let bytes_taken = rest
        .bytes()
        .all(|byte| byte.is_ascii_graphic() && !REFUSED.contains(&byte));
    if !bytes_taken || rest.matches('?').count() > 1 {
        return false;
    }
    let path = rest.split('?').next().unwrap_or_default();
    let Some(segments) = path.strip_prefix('/') else {
        return path.is_empty();
    };
    segments.split('/').all(|segment| {
        let plain = segment.to_ascii_lowercase().replace("%2e", ".");
        !segment.is_empty() && plain != "." && plain != ".."
    })
}

/// `text` as one segment of a path: every byte but `A-Z a-z 0-9 - . _ ~` percent-encoded.
/// `None` for an empty text, `.` and `..`, so that an endpoint never builds an address by hand
/// and decides itself how it refuses such a name.
pub fn segment(text: &str) -> Option<String> {
    if text.is_empty() || text == "." || text == ".." {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn base(text: &str) -> ApiBase {
        ApiBase::parse(text).expect("a base")
    }

    #[test]
    fn an_address_is_the_base_then_the_path() {
        let api = base("https://Forge.Example/api/");
        assert_eq!(
            of_path(&api, "/repos/a/b").as_deref(),
            Some("https://Forge.Example/api/repos/a/b")
        );
        assert_eq!(
            of_path(&api, "/repos?page=2&per=50").as_deref(),
            Some("https://Forge.Example/api/repos?page=2&per=50")
        );
        let root = base("http://127.0.0.1:3000");
        assert_eq!(
            of_path(&root, "/x").as_deref(),
            Some("http://127.0.0.1:3000/x")
        );
        let most = format!("/{}", "a".repeat(2047));
        assert!(of_path(&api, &most).is_some());
        let long = format!("/{}", "a".repeat(2048));
        assert_eq!(of_path(&api, &long), None);
    }

    #[test]
    fn a_path_that_leaves_the_base_is_refused() {
        let api = base("https://forge.example/api");
        for path in [
            "//host",
            "//host/x",
            "/../x",
            "/a/../x",
            "/./x",
            "/%2e%2E/x",
            "/%2E/x",
            "/a#b",
            "/a b",
            "/a\"b",
            "/a\\b",
            "/x[1-3]",
            "/{a,b}",
            "/a?b?c",
            "/a//b",
            "/a/",
            "",
            "x",
            "?page=2",
            "@evil.example/x",
            "/caf\u{e9}",
            "/a\nb",
            "/a\u{7f}",
        ] {
            assert_eq!(of_path(&api, path), None, "{path:?}");
        }
        // What follows the `?` is no segment.
        assert!(of_path(&api, "/a?next=/../x").is_some());
    }

    #[test]
    fn follow_parses_the_address() {
        let api = base("https://forge.example/api");
        let taken = [
            ("https://forge.example/api", "https://forge.example/api"),
            (
                "https://forge.example/api?page=2",
                "https://forge.example/api?page=2",
            ),
            (
                "https://Forge.Example:443/api?page=2",
                "https://forge.example/api?page=2",
            ),
            (
                "HTTPS://FORGE.EXAMPLE/api/repos/x",
                "https://forge.example/api/repos/x",
            ),
        ];
        for (address, want) in taken {
            assert_eq!(followed(&api, address).as_deref(), Some(want), "{address}");
        }

        let long = format!("https://forge.example/api/{}", "a".repeat(2048 - 26 + 1));
        assert_eq!(long.len(), 2049);
        let refused = [
            "https://other.example/api",
            "http://forge.example/api",
            "https://forge.example:8443/api",
            "https://forge.example.evil/api",
            "https://forge.examplex/api",
            "https://forge.example/apix",
            "https://forge.example/apix/y",
            "https://forge.example/ap",
            "https://forge.example/",
            "https://forge.example",
            "https://forge.example/api/../x",
            "https://forge.example/api/%2e%2e/x",
            "https://forge.example/api/a b",
            "https://forge.example/api/caf\u{e9}",
            "https://user@forge.example/api",
            "https://forge.example@evil.example/api",
            "//forge.example/api",
            "/api/x",
            "forge.example/api",
            "https://forge.example/api#x",
            "https://forge.example/api//x",
            long.as_str(),
        ];
        for address in refused {
            assert_eq!(followed(&api, address), None, "{address}");
        }

        // A base with no path, and a loopback http base.
        let root = base("https://forge.example");
        assert_eq!(
            followed(&root, "https://forge.example/x?page=3").as_deref(),
            Some("https://forge.example/x?page=3")
        );
        let local = base("http://127.0.0.1:3000/api");
        assert_eq!(
            followed(&local, "http://127.0.0.1:3000/api/x").as_deref(),
            Some("http://127.0.0.1:3000/api/x")
        );
        assert_eq!(followed(&local, "http://127.0.0.1:3001/api/x"), None);
        assert_eq!(followed(&local, "https://127.0.0.1:3000/api/x"), None);
    }

    #[test]
    fn segment_refuses_dots_and_encodes_the_rest() {
        for refused in ["", ".", ".."] {
            assert_eq!(segment(refused), None, "{refused:?}");
        }
        assert_eq!(segment("acme").as_deref(), Some("acme"));
        assert_eq!(segment("a.b-c_d~e").as_deref(), Some("a.b-c_d~e"));
        assert_eq!(segment("...").as_deref(), Some("..."));
        assert_eq!(segment("a/b").as_deref(), Some("a%2Fb"));
        assert_eq!(segment("a b?#").as_deref(), Some("a%20b%3F%23"));
        assert_eq!(segment("caf\u{e9}").as_deref(), Some("caf%C3%A9"));
        assert_eq!(segment("%2e").as_deref(), Some("%252e"));
        let api = base("https://forge.example/api");
        let encoded = segment("../[x]{y}\"\\").expect("encoded");
        assert!(of_path(&api, &format!("/{encoded}")).is_some(), "{encoded}");
    }

    /// The scheme and the host key of `address`, cut by the test itself.
    fn authority_of(address: &str) -> (String, Option<String>) {
        let (scheme, rest) = address.split_once("://").expect("a scheme");
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let https = scheme.eq_ignore_ascii_case("https");
        (
            scheme.to_ascii_lowercase(),
            transport::host_key(&rest[..end], https),
        )
    }

    proptest! {
        #[test]
        fn no_accepted_address_changes_the_authority(
            text in "[ -~]{0,40}",
            pick in 0usize..4,
        ) {
            let bases = [
                "https://forge.example/api",
                "https://forge.example",
                "http://127.0.0.1:3000/a/b",
                "https://[::1]:8443/v1",
            ];
            let api = base(bases[pick]);
            let own = authority_of(api.as_str());
            let candidates = [
                of_path(&api, &text),
                of_path(&api, &format!("/{text}")),
                followed(&api, &text),
                followed(&api, &format!("{}{text}", api.as_str())),
                followed(&api, &format!("{}/{text}", api.as_str())),
            ];
            for address in candidates.into_iter().flatten() {
                prop_assert_eq!(authority_of(&address), own.clone(), "{}", address);
                prop_assert!(address.starts_with(api.as_str()), "{}", address);
            }
        }
    }
}
