//! A request to a forge's API (M41-2): the client the bridge commands call, and the transport it
//! calls through.
//!
//! ```text
//!   ForgeClient::call(method, path, body)
//!     1. the token, read now from the remote's source  (token_unset, token_env_*, token_file_*)
//!     2. the address: the base, then the path          (E_INTERNAL for an endpoint's bad path)
//!     3. the body, as ASCII JSON, at most 256 KiB      (E_TOO_LARGE)
//!     4. ForgeTransport::send(ForgeCall)               (the CLI's curl, or `Recorded` in a test)
//!     5. every HTTP answer, whatever its status        (refused() maps one an endpoint has no use for)
//! ```
//!
//! A token leaves the process one way only: [`ForgeCall::secret_header`], which the transport
//! writes into the request it sends. [`ForgeCall`] is made here alone, so its address is always
//! under the remote's API base. Neither it nor [`Token`] has a `Display` or a serde form, and
//! their `Debug` prints the token as `<redacted>`; [`ForgeAnswer`]'s prints the status and the
//! body's length. No error holds an answer's body, a request's body or the token.

use std::ffi::OsString;
use std::fmt::{self, Write as _};

use serde_json::Value;
use swarmops_api::{ErrorCode, ForgeKind, OpError};

use super::ForgeRemote;
use super::address;
use crate::auth::{self, Token};
use crate::error;

/// The most bytes of an answer's body a transport reads.
pub const MAX_FORGE_ANSWER_BYTES: usize = 1024 * 1024;

/// The most bytes of a request's body.
pub const MAX_FORGE_BODY_BYTES: usize = 256 * 1024;

/// The word of the `Authorization` header before the token (RFC 6750), for every kind of forge.
fn scheme_word(_kind: ForgeKind) -> &'static str {
    "Bearer"
}

/// The method of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Method {
    /// `GET`.
    Get,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
}

impl Method {
    /// The method as HTTP writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

/// One request, made by [`ForgeClient`] alone: its method, its address under the remote's API
/// base, the token, and its body as ASCII JSON.
pub struct ForgeCall<'a> {
    method: Method,
    address: String,
    https: bool,
    word: &'static str,
    token: &'a Token,
    body: Option<&'a str>,
}

impl ForgeCall<'_> {
    /// The request's method.
    pub fn method(&self) -> Method {
        self.method
    }

    /// The request's address: the base as stored, then a path the rules took.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Whether the address is `https://`: the one scheme the request may speak, else `http://`
    /// to a loopback address.
    pub fn is_https(&self) -> bool {
        self.https
    }

    /// The request's body: JSON in bytes 0x20 to 0x7E.
    pub fn body(&self) -> Option<&str> {
        self.body
    }

    /// The `Authorization` header's value, `Bearer <token>`: the one way the token leaves the
    /// process. The transport writes it into the request and nowhere else.
    pub fn secret_header(&self) -> String {
        format!("{} {}", self.word, self.token.secret())
    }
}

impl fmt::Debug for ForgeCall<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgeCall")
            .field("method", &self.method)
            .field("address", &self.address)
            .field("token", &"<redacted>")
            .field("body_bytes", &self.body.map(str::len))
            .finish()
    }
}

/// An HTTP answer: its status and its body.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ForgeAnswer {
    status: u16,
    body: Vec<u8>,
}

impl ForgeAnswer {
    /// An answer of `status` with `body`.
    pub fn new(status: u16, body: Vec<u8>) -> ForgeAnswer {
        ForgeAnswer { status, body }
    }

    /// The answer in what a transport printed: the body, a line break, and the status's three
    /// digits. `None` for anything else, and for a body over [`MAX_FORGE_ANSWER_BYTES`].
    pub fn of_printed(printed: &[u8]) -> Option<ForgeAnswer> {
        let at = printed.iter().rposition(|byte| *byte == b'\n')?;
        if at > MAX_FORGE_ANSWER_BYTES {
            return None;
        }
        let digits = &printed[at + 1..];
        if digits.len() != 3 || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let status = std::str::from_utf8(digits).ok()?.parse().ok()?;
        Some(ForgeAnswer {
            status,
            body: printed[..at].to_vec(),
        })
    }

    /// The HTTP status.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The body.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// The body as JSON; `None` when it is none.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

impl fmt::Debug for ForgeAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgeAnswer")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// A request that got no HTTP answer.
#[derive(Debug)]
#[non_exhaustive]
pub enum ForgeFailed {
    /// The transport could not be run at all (no curl: `curl_missing`); the error as it stands.
    CannotRun(OpError),
    /// The transport ran and reached no answer: why, in a remote failure's words (`dns`,
    /// `connect`, `timeout`, `tls`, `disconnected`), and its exit code, `None` for a signal.
    Network {
        /// Why.
        cause: &'static str,
        /// The exit code.
        exit: Option<i32>,
    },
    /// What came is no answer: too long, or without its status.
    Unread,
}

/// What sends a request: the CLI's curl, or a recorded answer in a test.
pub trait ForgeTransport: Sync {
    /// Sends `call`, and gives the HTTP answer, whatever its status.
    fn send(&self, call: &ForgeCall<'_>) -> Result<ForgeAnswer, ForgeFailed>;
}

/// The variables a client reads a token variable through.
type EnvFn<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// A client of a forge remote's API: the remote, the transport it sends through, and the
/// variables its token may be read from. It holds the token's source, never the token, which is
/// read at each request.
pub struct ForgeClient<'a> {
    remote: ForgeRemote,
    transport: &'a dyn ForgeTransport,
    env: EnvFn<'a>,
}

impl ForgeRemote {
    /// A client of this remote's API, through `transport`, its token variable read from `env`.
    pub fn client<'a>(
        self,
        transport: &'a dyn ForgeTransport,
        env: &'a dyn Fn(&str) -> Option<OsString>,
    ) -> ForgeClient<'a> {
        ForgeClient {
            remote: self,
            transport,
            env,
        }
    }
}

impl ForgeClient<'_> {
    /// The forge's kind.
    pub fn kind(&self) -> ForgeKind {
        self.remote.kind()
    }

    /// The remote's name.
    pub fn remote(&self) -> &str {
        self.remote.name()
    }

    /// A request of `method` to `path` under the remote's API base, with `body` as JSON: every
    /// HTTP answer, whatever its status. Refused before any request: a remote with no token
    /// source or a token the rules refuse ([`auth::TokenRef::read`]), a path that breaks the
    /// path rule (`E_INTERNAL`: the endpoint's bug), and a body over
    /// [`MAX_FORGE_BODY_BYTES`] (`E_TOO_LARGE`).
    pub fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<ForgeAnswer, OpError> {
        let token = self.token()?;
        let Some(address) = address::of_path(self.remote.base(), path) else {
            return Err(error::error(
                ErrorCode::Internal,
                "a forge request's path breaks the path rule: no request was made",
            )
            .with_details(error::details([("remote", self.remote().into())])));
        };
        let body = body.map(ascii_json);
        if let Some(body) = &body
            && body.len() > MAX_FORGE_BODY_BYTES
        {
            return Err(error::forge_body_too_large(
                self.remote(),
                body.len(),
                MAX_FORGE_BODY_BYTES,
            ));
        }
        self.send(method, address, &token, body.as_deref())
    }

    /// A `GET` of `address`, which an answer named (a next page): refused before any request
    /// unless it lies under the remote's API base (`E_REMOTE_REJECTED` `unclassified`, the
    /// address not quoted); then sent to the base as stored plus what is left.
    pub fn follow(&self, address: &str) -> Result<ForgeAnswer, OpError> {
        let token = self.token()?;
        let Some(address) = address::followed(self.remote.base(), address) else {
            return Err(error::forge_not_under_base(
                self.remote(),
                self.remote.base().host(),
            ));
        };
        self.send(Method::Get, address, &token, None)
    }

    /// The error for `answer`, of a status the endpoint has no use for.
    pub fn refused(&self, answer: &ForgeAnswer) -> OpError {
        error::forge_status(self.remote(), self.remote.base().host(), answer.status())
    }

    /// The token, read now.
    fn token(&self) -> Result<Token, OpError> {
        let Some(source) = self.remote.source() else {
            return Err(auth::token_unset(self.remote()));
        };
        source.read(self.remote(), self.env)
    }

    /// Sends one request and maps a failure to get an answer.
    fn send(
        &self,
        method: Method,
        address: String,
        token: &Token,
        body: Option<&str>,
    ) -> Result<ForgeAnswer, OpError> {
        let call = ForgeCall {
            method,
            address,
            https: self.remote.base().is_https(),
            word: scheme_word(self.kind()),
            token,
            body,
        };
        let host = self.remote.base().host();
        match self.transport.send(&call) {
            Ok(answer) => Ok(answer),
            Err(ForgeFailed::CannotRun(e)) => Err(e),
            Err(ForgeFailed::Network { cause, exit }) => {
                Err(error::forge_unanswered(self.remote(), host, cause, exit))
            }
            Err(ForgeFailed::Unread) => Err(error::forge_unread(self.remote())),
        }
    }
}

/// `value` as compact JSON in bytes 0x20 to 0x7E: `serde_json`'s compact form, every character
/// above 0x7E (and 0x7F) written as its `\uXXXX` escape, a pair of them above U+FFFF. Such a
/// character stands only inside a string in compact JSON, so the result is the same value.
pub fn ascii_json(value: &Value) -> String {
    let compact = value.to_string();
    let mut out = String::with_capacity(compact.len());
    for c in compact.chars() {
        if c < '\u{7f}' {
            out.push(c);
            continue;
        }
        let mut units = [0u16; 2];
        for unit in c.encode_utf16(&mut units) {
            let _ = write!(out, "\\u{unit:04x}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use proptest::prelude::*;
    use serde_json::json;

    use super::super::{ApiBase, Recorded};
    use super::*;
    use crate::auth::TokenRef;

    /// A token no forge issued.
    const TOKEN: &str = "example-forge-token-not-a-secret";

    /// The variable the remote names.
    const VAR: &str = "FORGE_TOKEN";

    /// The base the remote's API is under.
    const BASE: &str = "https://forge.example/api";

    /// A remote `origin` of a Forgejo under [`BASE`], its token at `source`.
    fn remote(source: Option<TokenRef>) -> ForgeRemote {
        let base = ApiBase::parse(BASE).expect("a base");
        ForgeRemote::new("origin".to_owned(), ForgeKind::Forgejo, base, source)
    }

    /// An environment in which [`VAR`] holds [`TOKEN`].
    fn env(name: &str) -> Option<OsString> {
        (name == VAR).then(|| OsString::from(TOKEN))
    }

    /// No variable at all.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "it stands where an environment does"
    )]
    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    /// The variable's source.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "it stands where a remote's source does"
    )]
    fn by_var() -> Option<TokenRef> {
        Some(TokenRef::Env(VAR.to_owned()))
    }

    /// A transport whose every answer is unread.
    struct Unread;

    impl ForgeTransport for Unread {
        fn send(&self, _: &ForgeCall<'_>) -> Result<ForgeAnswer, ForgeFailed> {
            Err(ForgeFailed::Unread)
        }
    }

    /// A transport that cannot run.
    struct Missing;

    impl ForgeTransport for Missing {
        fn send(&self, _: &ForgeCall<'_>) -> Result<ForgeAnswer, ForgeFailed> {
            let e = OpError::new(ErrorCode::InvalidArg, "no curl");
            Err(ForgeFailed::CannotRun(e))
        }
    }

    #[test]
    fn a_remote_with_no_source_is_refused_before_any_request() {
        let recorded = Recorded::new();
        recorded.answer(200, "{}");
        let client = remote(None).client(&recorded, &env);
        let error = client.call(Method::Get, "/x", None).expect_err("no token");
        assert_eq!(error.code, "E_INVALID_ARG");
        assert_eq!(error.details["reason"], "token_unset");
        assert_eq!(error.details["remote"], "origin");
        let hint = error.hint.unwrap_or_default();
        assert!(
            hint.contains("--token-env") && hint.contains("--token-file"),
            "{hint}"
        );
        let error = client.follow(BASE).expect_err("no token");
        assert_eq!(error.details["reason"], "token_unset");
        assert_eq!(recorded.calls().len(), 0);

        // A source that reads no token is the same: no call.
        let client = remote(by_var()).client(&recorded, &no_env);
        let error = client.call(Method::Get, "/x", None).expect_err("unset");
        assert_eq!(error.details["reason"], "token_env_unset");
        assert_eq!(recorded.calls().len(), 0);
    }

    /// A login file for the base's host, made loose so that opening it would fail: the forge
    /// client never opens it, and the answer is still `token_unset`.
    #[test]
    fn a_login_is_never_sent() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join("auth.toml");
        let text = format!(
            "version = 1\n\n[[login]]\nhost = \"forge.example\"\nprovider = \"gh\"\n\
             source = \"with_token\"\ntoken = \"{TOKEN}\"\n"
        );
        fs::write(&file, text).expect("write a login file");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).expect("loose");
        let named = file.to_str().expect("UTF-8").to_owned();
        let login_env =
            move |name: &str| (name == crate::auth::AUTH_FILE_ENV).then(|| OsString::from(&named));

        let recorded = Recorded::new();
        recorded.answer(200, "{}");
        let client = remote(None).client(&recorded, &login_env);
        let error = client
            .call(Method::Get, "/user", None)
            .expect_err("no token");
        assert_eq!(error.details["reason"], "token_unset", "{}", error.message);
        assert_eq!(recorded.calls().len(), 0);
    }

    #[test]
    fn the_token_goes_as_the_header() {
        let recorded = Recorded::new();
        recorded.answer(201, "{\"id\":7}");
        let client = remote(by_var()).client(&recorded, &env);
        let body = json!({"title": "caf\u{e9} \"x\"", "n": 1});
        let answer = client
            .call(Method::Post, "/repos/a/b/pulls", Some(&body))
            .expect("an answer");
        assert_eq!(answer.status(), 201);
        assert_eq!(answer.json(), Some(json!({"id": 7})));

        let calls = recorded.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, Method::Post);
        assert_eq!(
            calls[0].address,
            "https://forge.example/api/repos/a/b/pulls"
        );
        assert_eq!(calls[0].header, format!("Bearer {TOKEN}"));
        let sent = calls[0].body.as_deref().expect("a body");
        assert_eq!(sent, ascii_json(&body));
        assert!(sent.contains("\\u00e9"), "{sent}");
        assert!(calls[0].https);

        // A token file, read at the call.
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("token");
        fs::write(&path, "from-the-file\n").expect("write the token");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("mode");
        let source = TokenRef::File(path.to_str().expect("UTF-8").into());
        recorded.answer(200, "[]");
        let client = remote(Some(source)).client(&recorded, &no_env);
        client.call(Method::Get, "/user", None).expect("an answer");
        assert_eq!(recorded.calls()[1].header, "Bearer from-the-file");
        assert_eq!(recorded.calls()[1].body, None);
    }

    #[test]
    fn a_refused_follow_makes_no_call() {
        let recorded = Recorded::new();
        recorded.answer(200, "[]");
        let client = remote(by_var()).client(&recorded, &env);
        for address in [
            "https://evil.example/api?page=2",
            "https://forge.example/api/../x",
            "https://forge.example:8443/api",
            "http://forge.example/api",
            "https://forge.example/apix",
        ] {
            let error = client.follow(address).expect_err(address);
            assert_eq!(error.code, "E_REMOTE_REJECTED", "{address}");
            assert_eq!(error.details["reason"], "unclassified");
            assert_eq!(error.details["remote"], "origin");
            assert_eq!(error.details["host"], "forge.example");
            assert!(!error.message.contains("evil"), "{}", error.message);
        }
        assert_eq!(recorded.calls().len(), 0);

        // An address under the base goes to the base as stored.
        let answer = client
            .follow("https://FORGE.example:443/api?page=2")
            .expect("followed");
        assert_eq!(answer.status(), 200);
        assert_eq!(
            recorded.calls()[0].address,
            "https://forge.example/api?page=2"
        );
        assert_eq!(recorded.calls()[0].method, Method::Get);

        // A path an endpoint got wrong is its bug, and no request.
        let error = client
            .call(Method::Get, "/../x", None)
            .expect_err("bad path");
        assert_eq!(error.code, "E_INTERNAL");
        assert_eq!(recorded.calls().len(), 1);
    }

    #[test]
    fn each_status_maps_to_its_code() {
        let client_of = |recorded: &Recorded| {
            let client = remote(by_var()).client(recorded, &env);
            client
                .call(Method::Get, "/x", None)
                .map(|answer| client.refused(&answer))
        };
        let table: [(u16, &str, Option<&str>); 12] = [
            (408, "E_REMOTE_UNREACHABLE", None),
            (429, "E_REMOTE_UNREACHABLE", None),
            (500, "E_REMOTE_UNREACHABLE", None),
            (503, "E_REMOTE_UNREACHABLE", None),
            (599, "E_REMOTE_UNREACHABLE", None),
            (401, "E_REMOTE_REJECTED", Some("auth")),
            (403, "E_REMOTE_REJECTED", Some("auth")),
            (404, "E_REMOTE_REJECTED", Some("not_found")),
            (400, "E_REMOTE_REJECTED", Some("declined")),
            (422, "E_REMOTE_REJECTED", Some("declined")),
            (302, "E_REMOTE_REJECTED", Some("unclassified")),
            (600, "E_REMOTE_REJECTED", Some("unclassified")),
        ];
        for (status, code, reason) in table {
            let recorded = Recorded::new();
            recorded.answer(status, "{\"message\":\"secret body\"}");
            let error = client_of(&recorded).expect("an answer, whatever its status");
            assert_eq!(error.code, code, "{status}");
            assert_eq!(error.details["remote"], "origin", "{status}");
            assert_eq!(error.details["http_status"], status, "{status}");
            if let Some(reason) = reason {
                assert_eq!(error.details["reason"], reason, "{status}");
            } else {
                assert_eq!(error.details["phase"], "forge", "{status}");
                assert_eq!(error.details["host"], "forge.example", "{status}");
                assert!(error.retryable, "{status}");
            }
            if matches!(status, 401 | 403) {
                let hint = error.hint.clone().unwrap_or_default();
                assert!(hint.contains("remote set"), "{hint}");
                assert!(
                    hint.contains("--token-env") && hint.contains("--token-file"),
                    "{hint}"
                );
            }
            assert!(!format!("{error:?}").contains("secret body"), "{status}");
        }

        // No answer at all: curl's cause and exit code.
        let recorded = Recorded::new();
        recorded.fail("timeout", 28);
        let error = client_of(&recorded).expect_err("no answer");
        assert_eq!(error.code, "E_REMOTE_UNREACHABLE");
        assert_eq!(error.details["phase"], "forge");
        assert_eq!(error.details["cause"], "timeout");
        assert_eq!(error.details["curl_exit"], 28);
        assert_eq!(error.details["host"], "forge.example");
        assert!(error.retryable);

        // What came is no answer: unclassified, with no status.
        let client = remote(by_var()).client(&Unread, &env);
        let error = client.call(Method::Get, "/x", None).expect_err("unread");
        assert_eq!(error.code, "E_REMOTE_REJECTED");
        assert_eq!(error.details["reason"], "unclassified");
        assert!(error.details.get("http_status").is_none());

        // A transport that cannot run gives its own error.
        let client = remote(by_var()).client(&Missing, &env);
        let error = client.call(Method::Get, "/x", None).expect_err("no curl");
        assert_eq!(error.message, "no curl");
    }

    #[test]
    fn a_body_too_long_is_refused_before_any_request() {
        let recorded = Recorded::new();
        recorded.answer(200, "{}");
        let client = remote(by_var()).client(&recorded, &env);
        // `"` and its quotes: the body's JSON is two bytes longer than the text.
        let fits = json!("a".repeat(MAX_FORGE_BODY_BYTES - 2));
        client.call(Method::Post, "/x", Some(&fits)).expect("fits");
        let long = json!("a".repeat(MAX_FORGE_BODY_BYTES - 1));
        let error = client
            .call(Method::Post, "/x", Some(&long))
            .expect_err("too long");
        assert_eq!(error.code, "E_TOO_LARGE");
        assert_eq!(error.details["limit"], "forge_body_bytes");
        assert_eq!(error.details["max"], MAX_FORGE_BODY_BYTES);
        assert_eq!(error.details["size"], MAX_FORGE_BODY_BYTES + 1);
        assert_eq!(error.details["remote"], "origin");
        assert_eq!(recorded.calls().len(), 1);
    }

    #[test]
    fn no_error_and_no_debug_output_holds_the_token_or_a_body() {
        let body = json!({"secret_body": "body-words-0123"});
        let recorded = Recorded::new();
        recorded
            .answer(401, "{\"answer\":\"body-words-0123\"}")
            .fail("connect", 7)
            .answer(500, "body-words-0123");
        let client = remote(by_var()).client(&recorded, &env);
        let mut printed = Vec::new();
        for _ in 0..3 {
            match client.call(Method::Post, "/x", Some(&body)) {
                Ok(answer) => {
                    printed.push(format!("{answer:?}"));
                    let error = client.refused(&answer);
                    printed.push(format!(
                        "{error:?} {}",
                        serde_json::to_string(&error).unwrap()
                    ));
                }
                Err(error) => {
                    printed.push(format!(
                        "{error:?} {}",
                        serde_json::to_string(&error).unwrap()
                    ));
                }
            }
        }
        let error = client
            .follow("https://evil.example/x")
            .expect_err("refused");
        printed.push(format!("{error:?}"));
        let token = Token::for_test(TOKEN);
        let call = ForgeCall {
            method: Method::Post,
            address: format!("{BASE}/x"),
            https: true,
            word: "Bearer",
            token: &token,
            body: Some("{\"secret_body\":\"body-words-0123\"}"),
        };
        printed.push(format!("{call:?} {token:?}"));
        printed.push(format!("{:?}", recorded.calls()));
        for text in &printed {
            assert!(!text.contains(TOKEN), "{text}");
            assert!(!text.contains("body-words-0123"), "{text}");
        }
        assert!(printed.iter().any(|text| text.contains("<redacted>")));
        assert_eq!(
            format!("{:?}", ForgeAnswer::new(200, b"abc".to_vec())),
            "ForgeAnswer { status: 200, body_bytes: 3 }"
        );
    }

    #[test]
    fn an_answer_is_the_body_then_its_status() {
        let answer = ForgeAnswer::of_printed(b"{\"a\":1}\n\n200").expect("an answer");
        assert_eq!((answer.status(), answer.body()), (200, &b"{\"a\":1}\n"[..]));
        assert_eq!(
            ForgeAnswer::of_printed(b"\n404").expect("empty").body(),
            b""
        );
        for printed in [
            &b""[..],
            b"200",
            b"x\n20",
            b"x\n2000",
            b"x\n20a",
            b"x\n200\n",
        ] {
            assert_eq!(ForgeAnswer::of_printed(printed), None, "{printed:?}");
        }
        let most = [vec![b'x'; MAX_FORGE_ANSWER_BYTES], b"\n200".to_vec()].concat();
        assert_eq!(
            ForgeAnswer::of_printed(&most).expect("fits").body().len(),
            MAX_FORGE_ANSWER_BYTES
        );
        let over = [vec![b'x'; MAX_FORGE_ANSWER_BYTES + 1], b"\n200".to_vec()].concat();
        assert_eq!(ForgeAnswer::of_printed(&over), None);
    }

    proptest! {
        #[test]
        fn ascii_json_reads_back(text in "\\PC{0,24}", n in any::<i64>(), key in "\\PC{0,8}") {
            let mut map = serde_json::Map::new();
            map.insert(key, json!([text, n, null, true, {"inner": text}]));
            let value = Value::Object(map);
            let ascii = ascii_json(&value);
            prop_assert!(ascii.bytes().all(|byte| (0x20..=0x7e).contains(&byte)), "{}", ascii);
            let back: Value = serde_json::from_str(&ascii).expect("JSON");
            prop_assert_eq!(back, value);
        }
    }
}
