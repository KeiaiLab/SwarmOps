//! A forge remote's token, by reference (M41-2): the remote names where the token is, an
//! environment variable (`token_env`) or a file (`token_file`), and never holds it.
//!
//! The token is read at each request ([`TokenRef::read`]), so a process that stays follows a
//! rotated file, and it is held in a [`Token`], which prints as redacted and has no serde form.
//! The same rule holds for both sources: one trailing `\n` or `\r\n` is cut, and what is left is
//! 1 to 1024 visible ASCII characters. Nothing else is cut: a space around the token is
//! refused, never trimmed, so that a token is the bytes the user wrote.
//!
//! The file is named by an absolute path on the caller's host, and may be a symbolic link (a
//! mounted secret is one). Its checks are those of the open file: a regular file, with no mode
//! bit of [`TOKEN_FILE_LOOSE`] (any of others', and the group's write bit: a group may read, as
//! a secret mounted under a group can), and no more than 1027 bytes are read of it. It is opened
//! without blocking, so a FIFO put at the path is refused, not waited on.
//!
//! Every refusal is `E_INVALID_ARG` with `details.remote` and a `details.reason`
//! (`token_unset`, `token_env_unset`, `token_env_value`, `token_file_missing`,
//! `token_file_kind`, `token_file_mode`, `token_file`), with the variable's name or the file's
//! path beside it; a file that cannot be read for another cause is `E_IO`. No message quotes a
//! variable's value or a file's content.

use std::ffi::OsString;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Read as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use swarmops_api::{ErrorCode, OpError};
use swarmops_store::utf8_path;

use super::file::check_token;
use crate::error;

/// The mode bits a token file must not have: any of others', and the group's write bit.
pub(crate) const TOKEN_FILE_LOOSE: u32 = 0o027;

/// The most bytes read of a token file: the longest token, a `\r\n`, and one more, which tells
/// a file too long from one that fits.
const MAX_TOKEN_FILE_READ: u64 = 1027;

/// The longest path of a token file accepted, in bytes.
const MAX_PATH_BYTES: usize = 4096;

/// Where a forge remote's token is: an environment variable, by its name, or a file, by an
/// absolute path. It holds no token.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenRef {
    /// The variable of this name.
    Env(String),
    /// The file at this absolute path.
    File(PathBuf),
}

/// A token, as read for one request. It prints as `<redacted>`, and has no `Display` and no
/// serde form: the one way out is the request's header (`crate::forge`).
pub struct Token(String);

impl Token {
    /// The token's text, for the request's header alone.
    pub(crate) fn secret(&self) -> &str {
        &self.0
    }

    /// A token of `text`, for the tests of the seam.
    #[cfg(test)]
    pub(crate) fn for_test(text: &str) -> Token {
        Token(text.to_owned())
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

impl TokenRef {
    /// The token the source holds now, for a request to the forge of `remote`: the variable
    /// read through `env`, or the file read and checked as the module says.
    pub fn read(
        &self,
        remote: &str,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Token, OpError> {
        match self {
            TokenRef::Env(name) => read_env(remote, name, env),
            TokenRef::File(path) => read_file(remote, path),
        }
    }
}

/// The token of the variable `name`.
fn read_env(
    remote: &str,
    name: &str,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Token, OpError> {
    let no = |reason: &str, why: String| refused(remote, reason, "token_env", name, why);

    let value = env(name).filter(|value| !value.is_empty());
    let Some(value) = value else {
        let why = format!("the variable {name} that the remote {remote:?} names is unset or empty");
        return Err(no("token_env_unset", why).with_hint(format!(
            "set {name} to the forge's token in the command's environment"
        )));
    };
    let Ok(text) = value.into_string() else {
        let why = format!("the variable {name} holds no UTF-8 text");
        return Err(no("token_env_value", why));
    };
    match checked(text) {
        Ok(token) => Ok(token),
        Err(rule) => Err(no("token_env_value", format!("the token in {name} {rule}"))),
    }
}

/// The token of the file at `path`.
fn read_file(remote: &str, path: &Path) -> Result<Token, OpError> {
    let at = utf8_path::text(path);
    let no = |reason: &str, why: String| refused(remote, reason, "token_file", at, why);
    let unreadable = |e: &io::Error| {
        let details = in_remote(remote, "token_file", at);
        error::error(
            ErrorCode::Io,
            format!("the token file {at} cannot be read: {e}"),
        )
        .with_details(details)
    };
    if let Err(refusal) = check_token_file_path(at) {
        let mut refusal = refusal;
        refusal.details.insert("remote".to_owned(), remote.into());
        return Err(refusal);
    }

    // 1. Opened, following a link, and without waiting on what is no regular file.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let why = format!("the token file {at} of the remote {remote:?} is not there");
            return Err(no("token_file_missing", why));
        }
        Err(e) => return Err(unreadable(&e)),
    };

    // 2. The open file's kind and mode.
    let opened = file.metadata().map_err(|e| unreadable(&e))?;
    if !opened.file_type().is_file() {
        let why = format!("the token file {at} is no regular file");
        return Err(no("token_file_kind", why));
    }
    if opened.mode() & TOKEN_FILE_LOOSE != 0 {
        let why = format!(
            "the token file {at} has mode {:04o}: others can read or write it, or its group can \
             write it",
            opened.mode() & 0o7777
        );
        let fix = format!("chmod o-rwx,g-w {}", error::shell_word(at));
        return Err(no("token_file_mode", why).with_hint(error::hint(fix)));
    }

    // 3. Its bytes, no further than one past the longest token and its line break.
    let mut bytes = Vec::new();
    file.take(MAX_TOKEN_FILE_READ)
        .read_to_end(&mut bytes)
        .map_err(|e| unreadable(&e))?;
    let Ok(text) = String::from_utf8(bytes) else {
        let why = format!("the token in the file {at} is not UTF-8");
        return Err(no("token_file", why));
    };
    checked(text).map_err(|rule| no("token_file", format!("the token in the file {at} {rule}")))
}

/// `text` as a token: one trailing `\n` or `\r\n` cut, then the login file's rule. `Err` holds
/// the words of the rule it broke, never the text.
fn checked(mut text: String) -> Result<Token, String> {
    if text.ends_with("\r\n") {
        text.truncate(text.len() - 2);
    } else if text.ends_with('\n') {
        text.truncate(text.len() - 1);
    }
    match check_token(&text) {
        Ok(()) => Ok(Token(text)),
        Err(refusal) => Err(refusal
            .message
            .strip_prefix("the token ")
            .unwrap_or("breaks the token rule")
            .to_owned()),
    }
}

/// Refuses a token file's path that is not absolute, holds a control character or is longer
/// than 4096 bytes (`E_INVALID_ARG`, `details.reason` `token_file_path`, `details.key`
/// `token_file`). The path is not opened, and not made absolute.
pub(crate) fn check_token_file_path(path: &str) -> Result<(), OpError> {
    let why = if path.len() > MAX_PATH_BYTES {
        "is longer than 4096 bytes"
    } else if path.contains(char::is_control) {
        "holds a control character"
    } else if !path.starts_with('/') {
        "is not absolute"
    } else {
        return Ok(());
    };
    let refused = error::error(
        ErrorCode::InvalidArg,
        format!("the path of a token file {why}"),
    );
    Err(refused
        .with_details(error::details([
            ("reason", "token_file_path".into()),
            ("key", "token_file".into()),
        ]))
        .with_hint(
            "name the token file by an absolute path on this host, such as /run/secrets/forge",
        ))
}

/// The details of a failure to read `remote`'s token: the remote, and the source's `key`
/// (`token_env` or `token_file`) with its `value`, a name or a path.
fn in_remote(remote: &str, key: &str, value: &str) -> Map<String, Value> {
    error::details([("remote", remote.into()), (key, value.into())])
}

/// `E_INVALID_ARG` for `remote`'s token: `reason`, the source's `key` and `value`, and `why`.
fn refused(remote: &str, reason: &str, key: &str, value: &str, why: String) -> OpError {
    let mut details = in_remote(remote, key, value);
    details.insert("reason".to_owned(), reason.into());
    error::error(ErrorCode::InvalidArg, why).with_details(details)
}

/// `E_INVALID_ARG` `token_unset`: the forge remote `remote` names no source of a token.
pub(crate) fn token_unset(remote: &str) -> OpError {
    let fix = format!(
        "swarmops remote set {} --token-env VAR, or --token-file PATH",
        error::shell_word(remote)
    );
    error::error(
        ErrorCode::InvalidArg,
        format!("the remote {remote:?} names no token for its forge's API"),
    )
    .with_details(error::details([
        ("reason", "token_unset".into()),
        ("remote", remote.into()),
    ]))
    .with_hint(error::hint(fix))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::ffi::OsStringExt as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use tempfile::TempDir;

    use super::*;

    /// A token no provider issued.
    const TOKEN: &str = "example-forge-token-not-a-secret";

    /// The variable the tests name.
    const VAR: &str = "FORGE_TOKEN";

    /// The remote the tests read for.
    const REMOTE: &str = "origin";

    /// An environment holding `vars` only.
    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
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

    /// A temp directory and a token file in it holding `bytes`, with mode `mode`.
    fn holding(bytes: &[u8], mode: u32) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = utf8_path::from_path(dir.path()).expect("a UTF-8 temp dir");
        let path = root.join("token");
        fs::write(&path, bytes).expect("write the file");
        chmod(&path, mode);
        (dir, path)
    }

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set the mode");
    }

    /// The token `source` reads with no variable set.
    fn read(source: &TokenRef) -> Result<Token, OpError> {
        source.read(REMOTE, &env_of(&[]))
    }

    /// The error's code and `details.reason`.
    fn reason(result: Result<Token, OpError>) -> (String, String) {
        let error = result.expect_err("a refusal");
        let reason = error.details.get("reason").and_then(Value::as_str);
        (error.code.clone(), reason.unwrap_or_default().to_owned())
    }

    /// Asserts that `result` is `E_INVALID_ARG` for `want`, with the remote, and returns it.
    fn refused_as(result: Result<Token, OpError>, want: &str) -> OpError {
        let error = result.expect_err(want);
        assert_eq!(error.code, "E_INVALID_ARG", "{want}: {}", error.message);
        assert_eq!(error.details["reason"], want, "{}", error.message);
        assert_eq!(error.details["remote"], REMOTE, "{want}");
        error
    }

    #[test]
    fn a_token_file_is_read_at_each_call() {
        let (_dir, path) = holding(b"first-token\n", 0o600);
        let source = TokenRef::File(path.clone());
        assert_eq!(read(&source).unwrap().secret(), "first-token");
        fs::write(&path, "second-token\n").expect("rotate the file");
        assert_eq!(read(&source).unwrap().secret(), "second-token");
    }

    #[test]
    fn a_trailing_line_break_is_cut_and_nothing_else() {
        // 1. A file: one \n or \r\n cut, nothing else.
        for (bytes, taken) in [
            (TOKEN.to_owned(), true),
            (format!("{TOKEN}\n"), true),
            (format!("{TOKEN}\r\n"), true),
            (format!("{TOKEN}\n\n"), false),
            (format!("{TOKEN} "), false),
            (format!(" {TOKEN}"), false),
            (format!("{TOKEN} \n"), false),
            (format!("\t{TOKEN}\n"), false),
            (format!("{TOKEN}\r"), false),
        ] {
            let (_dir, path) = holding(bytes.as_bytes(), 0o600);
            let read = read(&TokenRef::File(path));
            if taken {
                assert_eq!(read.unwrap().secret(), TOKEN, "{bytes:?}");
            } else {
                refused_as(read, "token_file");
            }
        }

        // 2. A variable: the same rule.
        for (value, taken) in [
            (format!("{TOKEN}\r\n"), true),
            (format!("{TOKEN}\n\n"), false),
            (format!("{TOKEN} "), false),
        ] {
            let read = TokenRef::Env(VAR.to_owned()).read(REMOTE, &env_of(&[(VAR, &value)]));
            if taken {
                assert_eq!(read.unwrap().secret(), TOKEN, "{value:?}");
            } else {
                refused_as(read, "token_env_value");
            }
        }
    }

    #[test]
    fn a_variable_with_a_line_break_is_cut() {
        let source = TokenRef::Env(VAR.to_owned());
        let value = format!("{TOKEN}\n");
        let token = source.read(REMOTE, &env_of(&[(VAR, &value)])).unwrap();
        assert_eq!(token.secret(), TOKEN);
    }

    #[test]
    fn a_variable_with_a_space_is_refused_not_internal() {
        let source = TokenRef::Env(VAR.to_owned());
        let value = format!("{TOKEN} more");
        let error = refused_as(
            source.read(REMOTE, &env_of(&[(VAR, &value)])),
            "token_env_value",
        );
        assert_eq!(error.details["token_env"], VAR);
        let printed = format!("{error:?} {}", serde_json::to_string(&error).unwrap());
        assert!(!printed.contains(TOKEN), "{printed}");

        // A value that is no UTF-8 text is the same refusal.
        let raw = OsString::from_vec(vec![b'a', 0xff, b'b']);
        let env = move |name: &str| (name == VAR).then(|| raw.clone());
        refused_as(source.read(REMOTE, &env), "token_env_value");
    }

    #[test]
    fn an_unset_or_empty_variable_is_refused() {
        let source = TokenRef::Env(VAR.to_owned());
        for env in [env_of(&[]), env_of(&[(VAR, "")])] {
            let error = refused_as(source.read(REMOTE, &env), "token_env_unset");
            assert_eq!(error.details["token_env"], VAR, "the variable's name");
        }
    }

    #[test]
    fn a_link_to_a_file_is_read() {
        let (dir, path) = holding(format!("{TOKEN}\n").as_bytes(), 0o400);
        let link = utf8_path::from_path(dir.path()).unwrap().join("link");
        symlink(&path, &link).expect("make a link");
        assert_eq!(read(&TokenRef::File(link.clone())).unwrap().secret(), TOKEN);

        // A link to nothing is a missing file.
        fs::remove_file(&path).expect("remove the target");
        refused_as(read(&TokenRef::File(link)), "token_file_missing");
    }

    #[test]
    fn the_mode_mask() {
        for mode in [0o400, 0o600, 0o440, 0o640] {
            let (_dir, path) = holding(TOKEN.as_bytes(), mode);
            let token = read(&TokenRef::File(path)).unwrap_or_else(|e| panic!("{mode:o}: {e:?}"));
            assert_eq!(token.secret(), TOKEN, "{mode:o}");
        }
        for mode in [0o444, 0o604, 0o660, 0o666] {
            let (_dir, path) = holding(TOKEN.as_bytes(), mode);
            let error = refused_as(read(&TokenRef::File(path.clone())), "token_file_mode");
            let hint = error.hint.unwrap_or_default();
            assert!(hint.contains("chmod o-rwx,g-w"), "{mode:o}: {hint}");
            assert!(hint.contains(utf8_path::text(&path)), "{hint}");
            assert_eq!(error.details["token_file"], utf8_path::text(&path));
        }
    }

    #[test]
    fn a_missing_file_and_a_directory_are_refused() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = utf8_path::from_path(dir.path()).unwrap().to_owned();
        refused_as(
            read(&TokenRef::File(root.join("none"))),
            "token_file_missing",
        );
        let sub = root.join("sub");
        fs::create_dir(&sub).expect("a directory");
        chmod(&sub, 0o700);
        refused_as(read(&TokenRef::File(sub)), "token_file_kind");

        // An empty file, and one longer than any token, break the token rule.
        let (_dir, empty) = holding(b"", 0o600);
        refused_as(read(&TokenRef::File(empty)), "token_file");
        let (_dir, long) = holding(&[b'a'; 1025], 0o600);
        refused_as(read(&TokenRef::File(long)), "token_file");
        let (_dir, most) = holding(&[b'a'; 1024], 0o600);
        assert_eq!(read(&TokenRef::File(most)).unwrap().secret().len(), 1024);
        let (_dir, huge) = holding(&vec![b'a'; 1 << 20], 0o600);
        refused_as(read(&TokenRef::File(huge)), "token_file");
    }

    #[test]
    fn no_refusal_quotes_the_content() {
        let secret = "hunter2-secret-value";
        let mut results = Vec::new();
        for bytes in [
            format!("{secret} {secret}"),
            format!("{secret}\n\n"),
            format!("{secret}\u{e9}"),
        ] {
            let (_dir, path) = holding(bytes.as_bytes(), 0o600);
            results.push(read(&TokenRef::File(path)));
            let value = bytes.clone();
            let env = move |name: &str| (name == VAR).then(|| OsString::from(&value));
            results.push(TokenRef::Env(VAR.to_owned()).read(REMOTE, &env));
        }
        let (_dir, loose) = holding(secret.as_bytes(), 0o666);
        results.push(read(&TokenRef::File(loose)));
        for result in results {
            let error = result.expect_err("refused");
            let printed = format!("{error:?} {}", serde_json::to_string(&error).unwrap());
            assert!(!printed.contains(secret), "{printed}");
        }

        // A token that is taken prints as redacted.
        let (_dir, path) = holding(secret.as_bytes(), 0o600);
        let token = read(&TokenRef::File(path)).unwrap();
        assert_eq!(format!("{token:?}"), "Token(<redacted>)");
    }

    #[test]
    fn a_relative_path_is_refused() {
        for path in ["token", "./token", "../token", "~/token", ""] {
            let error = check_token_file_path(path).expect_err(path);
            assert_eq!(error.code, "E_INVALID_ARG");
            assert_eq!(error.details["reason"], "token_file_path", "{path:?}");
            assert_eq!(error.details["key"], "token_file");
            let (code, why) = reason(read(&TokenRef::File(path.into())));
            assert_eq!(
                (code.as_str(), why.as_str()),
                ("E_INVALID_ARG", "token_file_path")
            );
        }
        for path in [
            "/a\nb".to_owned(),
            "/a\u{7f}".to_owned(),
            format!("/{}", "a".repeat(4096)),
        ] {
            let error = check_token_file_path(&path).expect_err("refused");
            assert_eq!(error.details["reason"], "token_file_path");
        }
        assert!(check_token_file_path("/run/secrets/forge").is_ok());
        assert!(check_token_file_path(&format!("/{}", "a".repeat(4095))).is_ok());
    }
}
