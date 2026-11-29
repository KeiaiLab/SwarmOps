//! The transport of a request to a forge's API (M41-2): one run of the host's curl per request,
//! on the runner the device flow and `update` use ([`Curl`]).
//!
//! Each request is a curl configuration on curl's stdin ([`config`]), so neither the address
//! nor the token is an argument a process list shows, and curl runs with the cleared
//! environment the runner gives it, in which no variable of a remote's token is. The request
//! goes to the address [`ForgeCall`] holds, which the forge client built under the remote's API
//! base, and no further: no redirect is followed, `globoff` keeps a bracket or a brace from
//! making a second request, and curl speaks the base's scheme alone; an `http://` request, to
//! a loopback address, goes past every proxy, so that none is sent its token in clear. What
//! curl prints is the body, a line break and the status, as the device flow's requests print
//! it, so the test kit's stand-in for curl serves a forge's tests too.

#![allow(dead_code, reason = "the bridge commands (M41-3 to M41-7) use it")]

use swarmops_api::{ErrorCode, OpError};
use swarmops_ops::forge::{
    ForgeAnswer, ForgeCall, ForgeFailed, ForgeTransport, MAX_FORGE_ANSWER_BYTES, Method,
};

use super::device_flow::{self, Caller, Curl, Failed, JSON_AGENT_CONFIG, SHARED_CONFIG};
use crate::context::Env;

/// A forge's API, which nothing does without.
pub(super) const FORGE: Caller = Caller {
    what: "a forge's API",
    without: None,
};

/// curl's exit code for an answer over `max-filesize`.
const FILE_TOO_LARGE: i32 = 63;

/// The host's curl, as a forge's transport.
pub(super) struct CurlForge {
    curl: Curl,
}

impl CurlForge {
    /// The curl `env` names ([`Curl::find`]); `E_INVALID_ARG` `curl_missing` when there is none.
    pub(super) fn find(env: Env<'_>) -> Result<CurlForge, OpError> {
        Ok(CurlForge {
            curl: Curl::find(env, &FORGE)?,
        })
    }
}

impl ForgeTransport for CurlForge {
    fn send(&self, call: &ForgeCall<'_>) -> Result<ForgeAnswer, ForgeFailed> {
        let header = call.secret_header();
        let Some(config) = config(
            call.method(),
            call.address(),
            call.is_https(),
            &header,
            call.body(),
        ) else {
            let why = "a forge request holds a character curl's configuration cannot carry";
            let refused = OpError::new(ErrorCode::Internal, why);
            return Err(ForgeFailed::CannotRun(refused));
        };
        let most = MAX_FORGE_ANSWER_BYTES + "\n000".len();
        let (status, printed) = match self.curl.run(&config, most) {
            Ok(ran) => ran,
            Err(Failed::Curl(e)) => return Err(ForgeFailed::CannotRun(e)),
            Err(Failed::Network { exit }) => {
                let cause = device_flow::cause(exit);
                return Err(ForgeFailed::Network { cause, exit });
            }
        };

        // An answer too long is no answer, whether curl stopped at its limit or this did.
        if printed.len() > most || status.code() == Some(FILE_TOO_LARGE) {
            return Err(ForgeFailed::Unread);
        }
        if !status.success() {
            let exit = status.code();
            let cause = device_flow::cause(exit);
            return Err(ForgeFailed::Network { cause, exit });
        }
        ForgeAnswer::of_printed(&printed).ok_or(ForgeFailed::Unread)
    }
}

/// The configuration of one request: `method` to `address`, whose scheme is `https://` when
/// `https` says so and else `http://` ([`ForgeCall::is_https`]), with `header` as the value of
/// its `Authorization` header and `body` as JSON, and the HTTP status printed on a line of its
/// own after the body. curl speaks that scheme alone, follows no redirect, and reads no `[` or
/// `{` as a range; an `http://` request, which goes to a loopback address, goes past every
/// proxy (`noproxy = "*"`), so that no proxy the environment names is sent the header in clear.
/// `None` when a value holds a byte [`config_value`] cannot write.
fn config(
    method: Method,
    address: &str,
    https: bool,
    header: &str,
    body: Option<&str>,
) -> Option<String> {
    let (scheme, proxy) = if https {
        ("https", "")
    } else {
        ("http", "noproxy = \"*\"\n")
    };
    let mut out = format!(
        "url = {}\ngloboff\nproto = \"={scheme}\"\nproto-redir = \"={scheme}\"\n{proxy}\
         {SHARED_CONFIG}max-filesize = {MAX_FORGE_ANSWER_BYTES}\nrequest = {}\n\
         {JSON_AGENT_CONFIG}header = {}\n",
        config_value(address)?,
        config_value(method.as_str())?,
        config_value(&format!("Authorization: {header}"))?,
    );
    if let Some(body) = body {
        out.push_str("header = \"Content-Type: application/json\"\n");
        out.push_str("data-raw = ");
        out.push_str(&config_value(body)?);
        out.push('\n');
    }
    out.push_str("write-out = \"\\n%{http_code}\"\n");
    Some(out)
}

/// `text` as a quoted value of curl's configuration: inside double quotes, `\` written `\\`
/// and `"` written `\"`, the escapes of curl's configuration syntax. `None` for a byte outside
/// 0x20 to 0x7E, which could end the value's line.
fn config_value(text: &str) -> Option<String> {
    if !text.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if matches!(c, '\\' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io::{ErrorKind, Read as _, Write as _};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::thread::{self, JoinHandle};

    use camino::Utf8PathBuf;
    use serde_json::{Value, json};
    use swarmops_api::{ForgeKind, RemoteAddReq};
    use swarmops_ops::LocalOps;
    use swarmops_ops::forge::{ForgeRemote, ascii_json};
    use swarmops_testkit::curl::FakeCurl;
    use tempfile::TempDir;

    use super::*;
    use crate::commands::device_flow::{CURL_ENV, CURL_ENV_KEPT};

    /// The variable the remote names, and a token no forge issued.
    const VAR: &str = "FORGE_TOKEN";
    const TOKEN: &str = "example-forge-token-not-a-secret";

    /// The base of the tests that reach no listener.
    const BASE: &str = "https://forge.example/api";

    /// An environment holding `vars` only.
    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let vars: Vec<(String, OsString)> = vars
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(value)))
            .collect();
        move |name| {
            vars.iter()
                .find(|(n, _)| n == name)
                .map(|(_, value)| value.clone())
        }
    }

    /// A store in a temp directory with a remote `origin` of a Forgejo whose API is under `api`
    /// and whose token is in [`VAR`] (the branch named, so nothing is asked of the remote), and
    /// that remote as a bridge command opens it.
    fn forge_remote(api: &str) -> (TempDir, ForgeRemote) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).expect("UTF-8 paths");
        let (ops, _) = LocalOps::init(&root, "acme").expect("a store");
        let mut req = RemoteAddReq::new("origin", "https://forge.example/acme/acme.git");
        req.branch = Some("main".to_owned());
        req.forge = Some(ForgeKind::Forgejo);
        req.api = Some(api.to_owned());
        req.token_env = Some(VAR.to_owned());
        ops.remote_add(req).expect("the remote is recorded");
        let remote = ops.forge_remote("origin").expect("a forge remote");
        (dir, remote)
    }

    /// The stand-in for curl, named as the one to run, with `extra` variables beside it.
    fn fake_curl(fake: &FakeCurl, extra: &[(&str, &str)]) -> CurlForge {
        let stand_in = fake.path();
        let mut vars = vec![
            (CURL_ENV, stand_in.to_str().expect("a UTF-8 path")),
            ("PATH", "/usr/bin:/bin"),
        ];
        vars.extend_from_slice(extra);
        CurlForge::find(&env_of(&vars)).expect("the stand-in")
    }

    #[test]
    fn a_call_is_one_run_of_curl() {
        let (_dir, remote) = forge_remote(BASE);
        let fake = FakeCurl::new();
        fake.answer(200, "{\"login\":\"ada\"}");
        let env = env_of(&[(VAR, TOKEN), ("HOME", "/home/me")]);
        let curl = fake_curl(&fake, &[(VAR, TOKEN), ("HOME", "/home/me")]);
        let client = remote.client(&curl, &env);
        let answer = client.call(Method::Get, "/user", None).expect("an answer");
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.json(), Some(json!({"login": "ada"})));

        let calls = fake.calls();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.args, ["-q", "--config", "-"]);
        assert!(!call.args.iter().any(|arg| arg.contains(TOKEN)), "{call:?}");
        assert!(
            call.stdin
                .contains(&format!("header = \"Authorization: Bearer {TOKEN}\"\n")),
            "{}",
            call.stdin
        );
        assert!(call.stdin.contains("\ngloboff\n"), "{}", call.stdin);
        assert!(
            call.stdin
                .starts_with("url = \"https://forge.example/api/user\"\n")
        );
        assert!(call.stdin.contains("request = \"GET\"\n"), "{}", call.stdin);
        assert!(call.stdin.contains("max-redirs = 0\n"), "{}", call.stdin);
        let shell = ["PWD", "SHLVL", "_", "OLDPWD"];
        for name in &call.env {
            let kept = CURL_ENV_KEPT.contains(&name.as_str()) || shell.contains(&name.as_str());
            assert!(kept, "{name} was passed on");
        }
        assert!(!call.env.iter().any(|name| name == VAR || name == "HOME"));
    }

    /// A request to a loopback `http://` base goes past every proxy the caller's environment
    /// names, so that its `Authorization` header is not sent to one in clear; an `https://`
    /// request uses the proxy as curl does.
    #[test]
    fn an_http_call_goes_past_a_proxy() {
        let proxy = [("ALL_PROXY", "http://proxy.example:3128")];
        for (base, past) in [("http://127.0.0.1:9/api", true), (BASE, false)] {
            let (_dir, remote) = forge_remote(base);
            let fake = FakeCurl::new();
            fake.answer(200, "{}");
            let env = env_of(&[(VAR, TOKEN)]);
            let curl = fake_curl(&fake, &proxy);
            let client = remote.client(&curl, &env);
            client.call(Method::Get, "/x", None).expect("an answer");
            let calls = fake.calls();
            let call = &calls[0];
            assert!(call.env.iter().any(|name| name == "ALL_PROXY"), "{base}");
            let holds = call.stdin.contains("\nnoproxy = \"*\"\n");
            assert_eq!(holds, past, "{base}: {}", call.stdin);
        }
    }

    #[test]
    fn http_goes_to_loopback_alone() {
        let token = "t0k";
        let https = config(
            Method::Get,
            "https://forge.example/api/x",
            true,
            &format!("Bearer {token}"),
            None,
        )
        .expect("a configuration");
        let version = env!("CARGO_PKG_VERSION");
        let want = format!(
            "url = \"https://forge.example/api/x\"\n\
             globoff\n\
             proto = \"=https\"\n\
             proto-redir = \"=https\"\n\
             max-redirs = 0\n\
             tlsv1.2\n\
             silent\n\
             connect-timeout = 10\n\
             max-time = 30\n\
             max-filesize = 1048576\n\
             request = \"GET\"\n\
             header = \"Accept: application/json\"\n\
             header = \"User-Agent: swarmops/{version}\"\n\
             header = \"Authorization: Bearer t0k\"\n\
             write-out = \"\\n%{{http_code}}\"\n"
        );
        assert_eq!(https, want);

        let http = config(
            Method::Post,
            "http://127.0.0.1:3000/api/x",
            false,
            "Bearer t",
            Some("{}"),
        )
        .expect("a configuration");
        assert!(
            http.contains("proto = \"=http\"\nproto-redir = \"=http\"\nnoproxy = \"*\"\n"),
            "{http}"
        );
        assert!(!https.contains("noproxy"), "{https}");
        assert!(!http.contains("=https"), "{http}");
        assert!(http.ends_with(
            "header = \"Content-Type: application/json\"\ndata-raw = \"{}\"\n\
             write-out = \"\\n%{http_code}\"\n"
        ));

        // A value that could end its line makes no configuration; a quote and a backslash are
        // escaped.
        assert_eq!(
            config(Method::Get, "https://h/a\nb", true, "Bearer t", None),
            None
        );
        assert_eq!(
            config(Method::Get, "https://h/a", true, "Bearer t\u{e9}", None),
            None
        );
        assert_eq!(
            config(
                Method::Get,
                "https://h/a",
                true,
                "Bearer t",
                Some("\"\u{7f}\"")
            ),
            None
        );
        assert_eq!(
            config_value("a\"b\\c d").as_deref(),
            Some("\"a\\\"b\\\\c d\"")
        );
    }

    #[test]
    fn an_answer_too_long_or_without_a_status_is_unread() {
        let (_dir, remote) = forge_remote(BASE);
        let fake = FakeCurl::new();
        let long = "x".repeat(MAX_FORGE_ANSWER_BYTES + 1);
        fake.answer(200, &long)
            .print("no status")
            .answer(200, "ok")
            .fail(63);
        let env = env_of(&[(VAR, TOKEN)]);
        let curl = fake_curl(&fake, &[]);
        let client = remote.client(&curl, &env);
        for _ in 0..2 {
            let error = client.call(Method::Get, "/x", None).expect_err("unread");
            assert_eq!(error.code, "E_REMOTE_REJECTED");
            assert_eq!(error.details["reason"], "unclassified");
            assert!(error.details.get("http_status").is_none());
        }
        assert_eq!(
            client.call(Method::Get, "/x", None).expect("fits").body(),
            b"ok"
        );
        let error = client
            .call(Method::Get, "/x", None)
            .expect_err("over max-filesize");
        assert_eq!(error.details["reason"], "unclassified");
    }

    #[test]
    fn curl_s_exit_code_names_the_cause() {
        let (_dir, remote) = forge_remote(BASE);
        let fake = FakeCurl::new();
        let causes = [
            (6, "dns"),
            (7, "connect"),
            (28, "timeout"),
            (60, "tls"),
            (52, "disconnected"),
        ];
        for (exit, _) in causes {
            fake.fail(exit);
        }
        let env = env_of(&[(VAR, TOKEN)]);
        let curl = fake_curl(&fake, &[]);
        let client = remote.client(&curl, &env);
        for (exit, cause) in causes {
            let error = client.call(Method::Get, "/x", None).expect_err("no answer");
            assert_eq!(error.code, "E_REMOTE_UNREACHABLE", "{exit}");
            assert_eq!(error.details["phase"], "forge");
            assert_eq!(error.details["cause"], cause, "{exit}");
            assert_eq!(error.details["curl_exit"], exit);
            assert_eq!(error.details["host"], "forge.example");
            assert!(!format!("{error:?}").contains(TOKEN));
        }

        // No curl at all: the runner's refusal, with no request.
        let missing = CurlForge::find(&env_of(&[("PATH", "/nowhere")]));
        let Err(error) = missing else {
            panic!("a curl was found where there is none");
        };
        assert_eq!(error.details["reason"], "curl_missing");
        assert!(error.message.contains("a forge's API"), "{}", error.message);
    }

    // ---- The host's own curl, against a listener of the test's own on 127.0.0.1 ----

    /// The host's curl, or `None` when `PATH` holds none.
    fn host_curl() -> Option<CurlForge> {
        let path = std::env::var("PATH").unwrap_or_default();
        let found = CurlForge::find(&env_of(&[("PATH", &path)])).ok();
        if found.is_none() {
            eprintln!("skipped: no curl on this host");
        }
        found
    }

    /// A listener on a port of its own, and its address.
    fn listener() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
        let at = listener.local_addr().expect("its address");
        (listener, at)
    }

    /// Takes one connection on `listener`, reads one request (its headers, then the body its
    /// `Content-Length` names), answers `response`, and gives the request's bytes.
    fn serve_once(listener: TcpListener, response: String) -> JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return Vec::new();
            };
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|n| n.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
            let _ = stream.write_all(response.as_bytes());
            request
        })
    }

    /// An answer of `status` with `body` and `more` headers.
    fn response(status: &str, more: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{more}\r\n{body}",
            body.len()
        )
    }

    /// Ends a wait for a connection that never came, then gives what the thread read.
    fn joined(server: JoinHandle<Vec<u8>>, at: SocketAddr) -> Vec<u8> {
        let _ = TcpStream::connect(at);
        server.join().expect("the listener's thread")
    }

    /// The request's head and its body.
    fn split(request: &[u8]) -> (String, Vec<u8>) {
        let end = request
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("a whole request");
        let head = String::from_utf8(request[..end].to_vec()).expect("an ASCII head");
        (head, request[end + 4..].to_vec())
    }

    #[test]
    fn the_host_s_curl_takes_the_configuration() {
        let Some(curl) = host_curl() else { return };
        let (listen, at) = listener();
        let server = serve_once(listen, response("200 OK", "", "{\"ok\":true}"));
        let (_dir, remote) = forge_remote(&format!("http://{at}/api"));
        let token = "tok\"en\\x-0123";
        let env = env_of(&[(VAR, token)]);
        let client = remote.client(&curl, &env);
        let body = json!({"text": "a \"quote\" \\ back caf\u{e9} \u{1f600}"});
        let answer = client.call(Method::Post, "/repos/a/b", Some(&body));
        let request = joined(server, at);
        let answer = answer.expect("the listener's answer");
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.json(), Some(json!({"ok": true})));

        let (head, sent) = split(&request);
        let mut lines = head.split("\r\n");
        assert_eq!(lines.next(), Some("POST /api/repos/a/b HTTP/1.1"), "{head}");
        let headers: Vec<&str> = lines.collect();
        let auth = format!("Authorization: Bearer {token}");
        assert!(headers.contains(&auth.as_str()), "{head}");
        assert!(
            headers.contains(&"Content-Type: application/json"),
            "{head}"
        );
        assert_eq!(sent, ascii_json(&body).into_bytes());
        let back: Value = serde_json::from_slice(&sent).expect("JSON");
        assert_eq!(back, body);
    }

    #[test]
    fn a_bracket_range_is_one_request() {
        let Some(curl) = host_curl() else { return };
        let (listen, at) = listener();
        let probe = listen.try_clone().expect("a second handle");
        let server = serve_once(listen, response("200 OK", "", "{}"));
        let address = format!("http://{at}/x[1-3]");
        let config =
            config(Method::Get, &address, false, "Bearer t", None).expect("a configuration");
        let ran = curl.curl.run(&config, MAX_FORGE_ANSWER_BYTES);
        let request = joined(server, at);
        let Ok((status, printed)) = ran else {
            panic!("curl did not run");
        };
        assert!(status.success(), "{status:?}");
        assert_eq!(
            ForgeAnswer::of_printed(&printed).map(|a| a.status()),
            Some(200)
        );
        let (head, _) = split(&request);
        assert!(head.starts_with("GET /x[1-3] HTTP/1.1\r\n"), "{head}");

        // No second request is waiting.
        probe.set_nonblocking(true).expect("non-blocking");
        let next = probe.accept();
        assert!(
            matches!(&next, Err(e) if e.kind() == ErrorKind::WouldBlock) || is_unblock(&next),
            "a second request came"
        );
    }

    /// Whether `accepted` is the empty connection [`joined`] made to end a wait.
    fn is_unblock(accepted: &std::io::Result<(TcpStream, SocketAddr)>) -> bool {
        let Ok((stream, _)) = accepted else {
            return false;
        };
        let mut stream = stream;
        stream.set_nonblocking(false).ok();
        let mut buf = [0u8; 1];
        matches!(stream.read(&mut buf), Ok(0))
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let Some(curl) = host_curl() else { return };
        let (second, second_at) = listener();
        let (listen, at) = listener();
        let location = format!("Location: http://{second_at}/api/x\r\n");
        let server = serve_once(listen, response("302 Found", &location, ""));
        let (_dir, remote) = forge_remote(&format!("http://{at}/api"));
        let env = env_of(&[(VAR, TOKEN)]);
        let client = remote.client(&curl, &env);
        let answer = client.call(Method::Get, "/x", None);
        let request = joined(server, at);
        assert_ne!(request.len(), 0, "the first listener was asked");
        assert_eq!(answer.expect("the redirect itself").status(), 302);

        second.set_nonblocking(true).expect("non-blocking");
        let next = second.accept();
        assert!(
            matches!(&next, Err(e) if e.kind() == ErrorKind::WouldBlock),
            "the second listener was asked"
        );
    }
}
