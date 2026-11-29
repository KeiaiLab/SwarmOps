//! The base address of a forge's API, and a remote read as one that names a forge (M41-1),
//! with where its token is (M41-2).

use swarmops_api::{ForgeKind, OpError};

use crate::auth::TokenRef;
use swarmops_git::transport::{RemoteUrl, UrlRefused};

use super::refused;

/// What a refused base is told to give.
const API_HINT: &str = "give the address of the forge's API, such as https://forge.example/api";

/// The longest base accepted, in bytes.
const MAX_BASE_BYTES: usize = 255;

/// The characters no path of a base may hold: a quote, a backslash, a bracket or a brace.
const PATH_REFUSED: [char; 6] = ['"', '\\', '[', ']', '{', '}'];

/// The address a forge's API is served under, checked: what a bridge command's requests are
/// addressed under. The remote names it; it is never derived from the remote's URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiBase {
    /// The text as stored: as typed, one trailing `/` cut.
    text: String,
    /// The host key of its authority.
    host: String,
    /// Whether it is `https://`.
    https: bool,
}

impl ApiBase {
    /// `text`, checked against the rules: a remote URL's (`https://`, or `http://` to a literal
    /// loopback address; no user part; an authority a login's host key takes), and no `?`, no
    /// `#`, only visible ASCII, a path without an empty or a dot segment or a quote, a
    /// backslash, a bracket or a brace, and at most 255 bytes. One trailing `/` is cut.
    /// Refusal: `E_INVALID_ARG`, `details.reason` `forge_api`; the message says which rule, and
    /// never repeats the text, which may hold a password.
    pub fn parse(text: &str) -> Result<ApiBase, OpError> {
        let no = |rule: &str| {
            refused("forge_api", "api", format!("the API base {rule}")).with_hint(API_HINT)
        };

        // 1. Its bytes.
        if text.len() > MAX_BASE_BYTES {
            return Err(no("is longer than 255 bytes"));
        }
        if !text.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
            return Err(no(
                "holds a space, a control character or a byte outside ASCII",
            ));
        }
        if text.contains(['?', '#']) {
            return Err(no("takes no ? and no #"));
        }

        // 2. A remote URL's rules, with a host key to be had.
        let stored = text.strip_suffix('/').unwrap_or(text);
        let url = RemoteUrl::parse(stored).map_err(|why| match why {
            UrlRefused::CleartextHttp => {
                no("is plain http: use https://, or http:// to a loopback address")
            }
            UrlRefused::CredentialInUrl => no("holds a user part, which it takes none of"),
            UrlRefused::OptionLike => no("starts like an option"),
            _ => no("is no https:// address, nor http:// to a loopback address"),
        })?;
        let Some(host) = url.credential_host() else {
            return Err(no(
                "needs an https:// or loopback http:// address with a host and a port they take",
            ));
        };

        // 3. The path, after the authority.
        let rest = stored.split_once("://").map_or("", |(_, rest)| rest);
        let path = rest.find('/').map_or("", |at| &rest[at..]);
        if path.contains(PATH_REFUSED) {
            return Err(no(
                "holds a quote, a backslash, a bracket or a brace in its path",
            ));
        }
        if let Some(segments) = path.strip_prefix('/') {
            for segment in segments.split('/') {
                if segment.is_empty() {
                    return Err(no("holds an empty path segment"));
                }
                let plain = segment.to_ascii_lowercase().replace("%2e", ".");
                if plain == "." || plain == ".." {
                    return Err(no("holds a . or .. path segment"));
                }
            }
        }

        let scheme = stored.get(.."https://".len());
        let https = scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
        Ok(ApiBase {
            text: stored.to_owned(),
            host,
            https,
        })
    }

    /// The base as stored: as typed, one trailing `/` cut.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The base's host key: its authority lower-cased, without the scheme's own port.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether the base is `https://`.
    pub fn is_https(&self) -> bool {
        self.https
    }
}

/// A remote that names a forge, read and checked. It owns what it holds, so that a command
/// reads its remote, releases every lock, and only then calls the forge. It holds where the
/// token is, never the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRemote {
    name: String,
    kind: ForgeKind,
    base: ApiBase,
    source: Option<TokenRef>,
}

impl ForgeRemote {
    /// The remote of `name` on a forge of `kind`, its API under `base`, its token at `source`.
    pub(super) fn new(
        name: String,
        kind: ForgeKind,
        base: ApiBase,
        source: Option<TokenRef>,
    ) -> ForgeRemote {
        ForgeRemote {
            name,
            kind,
            base,
            source,
        }
    }

    /// The remote's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The forge's kind.
    pub fn kind(&self) -> ForgeKind {
        self.kind
    }

    /// The base address of the forge's API.
    pub fn base(&self) -> &ApiBase {
        &self.base
    }

    /// Where the remote's token is; `None` when it names no source.
    pub fn source(&self) -> Option<&TokenRef> {
        self.source.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::ApiBase;

    /// The base rules, as a table: what is taken (and how it is stored), and what is refused,
    /// each as `E_INVALID_ARG` `forge_api`.
    #[test]
    fn api_base_rules() {
        let taken = [
            ("https://h", "https://h", "h", true),
            (
                "https://h:8443/api/v1",
                "https://h:8443/api/v1",
                "h:8443",
                true,
            ),
            (
                "http://127.0.0.1:3000",
                "http://127.0.0.1:3000",
                "127.0.0.1:3000",
                false,
            ),
            ("https://[::1]/api", "https://[::1]/api", "[::1]", true),
            ("https://h/api/", "https://h/api", "h", true),
            ("https://h/", "https://h", "h", true),
            (
                "https://Forge.Example:443/api",
                "https://Forge.Example:443/api",
                "forge.example",
                true,
            ),
        ];
        for (text, stored, host, https) in taken {
            let base = ApiBase::parse(text).unwrap_or_else(|e| panic!("{text}: {}", e.message));
            assert_eq!(base.as_str(), stored, "{text}");
            assert_eq!(base.host(), host, "{text}");
            assert_eq!(base.is_https(), https, "{text}");
        }

        let long = format!("https://h/{}", "a".repeat(246));
        assert_eq!(long.len(), 256);
        let refused = [
            "http://h",
            "ssh://h/x",
            "git@h:x",
            "https://user@h/api",
            "https://u:p@h/api",
            "https://h/api?x=1",
            "https://h/api#top",
            "https://h/a b",
            "https://h/a\"b",
            "https://h/a\\b",
            "https://h/a[1]",
            "https://h/a{b}",
            "https://h/a/../b",
            "https://h/a/./b",
            "https://h/a/%2E%2e/b",
            "https://h/a/%2e/b",
            "https://h/a//b",
            "https://h//",
            "https://",
            "https:///api",
            "https://h:0/api",
            "https://h:65536/api",
            "https://h\u{e9}/api",
            "https://h/\u{e9}",
            "https://h/a\u{7f}",
            "https://h/a\nb",
            "",
            "-x",
            "file:///etc",
            long.as_str(),
        ];
        for text in refused {
            let Err(error) = ApiBase::parse(text) else {
                panic!("{text:?} was taken");
            };
            assert_eq!(error.code, "E_INVALID_ARG", "{text:?}");
            assert_eq!(error.details["reason"], "forge_api", "{text:?}");
            assert_eq!(error.details["key"], "api", "{text:?}");
            // The text is never said back: it may hold a password.
            assert!(
                !text.contains('@') || !error.message.contains(text),
                "{text:?}: {}",
                error.message
            );
        }

        // 255 bytes are taken.
        let most = format!("https://h/{}", "a".repeat(245));
        assert_eq!(most.len(), 255);
        assert!(ApiBase::parse(&most).is_ok());
    }
}
