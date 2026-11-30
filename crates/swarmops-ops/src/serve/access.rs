//! Who may do what through `serve` (M14 design §5): the store's `access.toml`, read on every
//! connection and before each land attempt (the M15 design §6), and the caller named by
//! [`resolve_identity`], the one resolver of `serve`'s identity.

use std::io::{ErrorKind, Read};

use camino::Utf8Path;
use serde::Deserialize;
use swarmops_api::{ErrorCode, Identity, OpError};
use swarmops_repo::RepoError;
use swarmops_store::{FileOp, FsMethod, IoFailure, StoreError, StoreFs};
use toml::Spanned;

use super::{IdentitySource, refused};
use crate::LocalOps;
use crate::check::{DEFAULT_RETENTION_DAYS, MAX_RETENTION_DAYS};
use crate::error::{self, line_of};
use crate::pattern::Pattern;

/// The most bytes `access.toml` may hold: a longer one is invalid, `E_POLICY_DENIED`.
pub const MAX_ACCESS_BYTES: u64 = 1 << 20;

/// The file's name in the store's root.
const ACCESS_TOML: &str = "access.toml";

/// The only `version` of `access.toml` this build reads.
const VERSION: i64 = 1;

/// The ref a `force` pattern may never cover: a non-fast-forward on `main` is never allowed.
const MAIN: &str = "main";

/// What the hint of a connection that names no caller says to do.
const NO_IDENTITY_HINT: &str = "name the caller with --as <family>/<instance> on serve's command \
line: the command= of its authorized_keys line, or the web server's CGI entry";

/// What the hint of a refusal for a missing or invalid `access.toml` says to do.
const ACCESS_HINT: &str = "the operator writes access.toml in the store's root: version = 1, then \
one [[grant]] per set of callers (who, read, push, force, land, check)";

/// What a caller asks to do with a ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Action {
    /// Fetch or clone it.
    Read,
    /// Move it forward.
    Push,
    /// Move it otherwise than forward.
    Force,
    /// Delete it.
    Delete,
    /// Land onto it, through `refs/land/<ref>`.
    Land,
}

impl Action {
    /// The name a refusal's `details.action` gives it.
    fn as_str(self) -> &'static str {
        match self {
            Action::Read => "read",
            Action::Push => "push",
            Action::Force => "force",
            Action::Delete => "delete",
            Action::Land => "land",
        }
    }
}

/// A store's grants, as `access.toml` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Access {
    /// Every `[[grant]]`, in file order (order never matters: grants form a union).
    grants: Vec<Grant>,
    /// `[checks] retention_days`, or [`DEFAULT_RETENTION_DAYS`].
    retention_days: u32,
}

/// One `[[grant]]`: what the callers its `who` names may do.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Grant {
    /// The callers: identities, or `<family>/*`.
    who: Vec<Pattern>,
    /// Whether they may fetch, also implied by any of the three lists below.
    read: bool,
    /// The refs a push may create and fast-forward.
    push: Vec<Pattern>,
    /// Of the refs `push` covers, those a push may also move backwards or delete.
    force: Vec<Pattern>,
    /// The targets a push to `refs/land/<target>` may land onto.
    land: Vec<Pattern>,
    /// The check names whose results the callers may record (M32-8).
    check: Vec<Pattern>,
}

impl Grant {
    /// Whether the grant gives any reading at all: `read`, or a list that implies it.
    fn reads(&self) -> bool {
        self.read
            || !self.push.is_empty()
            || !self.force.is_empty()
            || !self.land.is_empty()
            || !self.check.is_empty()
    }
}

/// `access.toml` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: Spanned<i64>,
    #[serde(default)]
    grant: Vec<GrantFile>,
    checks: Option<ChecksFile>,
}

/// One `[[grant]]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantFile {
    who: Vec<Spanned<String>>,
    #[serde(default)]
    read: bool,
    #[serde(default)]
    push: Vec<Spanned<String>>,
    #[serde(default)]
    force: Vec<Spanned<String>>,
    #[serde(default)]
    land: Vec<Spanned<String>>,
    #[serde(default)]
    check: Vec<Spanned<String>>,
}

/// `[checks]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChecksFile {
    retention_days: Option<Spanned<i64>>,
}

impl Access {
    /// The grants of the store `ops` serves, read now: measured through the store's filesystem
    /// seam, its bytes read on a handle of its own, at most one past the limit. No file is `E_AUTH` `no_access_file`; a file this build does not read is
    /// `E_POLICY_DENIED` `access_file_invalid`, with its line and no path.
    pub fn load(ops: &LocalOps) -> Result<Access, OpError> {
        // 1. The bytes, bounded before and while they are read; no file grants nothing.
        let fs = ops.repo.store_fs();
        let path = fs.root().join(ACCESS_TOML);
        if !fs.exists(&path).map_err(io)? {
            return Err(no_access_file());
        }
        let len = fs.file_len(&path).map_err(io)?;
        if len > MAX_ACCESS_BYTES {
            return Err(too_large(len));
        }
        let Some(bytes) = read_capped(&fs, &path, &ACCESS_CAPPED)? else {
            return Err(no_access_file());
        };

        // 2. Text, then what it says.
        let text = String::from_utf8(bytes).map_err(|e| {
            let at = e.utf8_error().valid_up_to();
            invalid(line_of(e.as_bytes(), at), "is not UTF-8")
        })?;
        parse(&text)
    }

    /// Whether `who` may do `action` with the store ref `name`. `E_AUTH` if no grant names
    /// `who`; `E_POLICY_DENIED` `{identity, action, ref}` if the grants that do give no such
    /// right.
    pub fn check(&self, who: &Identity, action: Action, name: &str) -> Result<(), OpError> {
        // 1. The grants that name the caller.
        let agent = who.agent();
        let mine: Vec<&Grant> = (self.grants.iter())
            .filter(|grant| grant.who.iter().any(|p| p.matches(agent)))
            .collect();
        if mine.is_empty() {
            return Err(refused(
                ErrorCode::Auth,
                "unknown_identity",
                format!("no grant of access.toml names {agent}"),
            )
            .with_hint(ACCESS_HINT));
        }

        // 2. Their union: force only on refs a push covers, delete as force.
        let covers = |list: fn(&Grant) -> &[Pattern]| {
            (mine.iter()).any(|grant| list(grant).iter().any(|p| p.matches(name)))
        };
        let granted = match action {
            Action::Read => mine.iter().any(|grant| grant.reads()),
            Action::Push => covers(|g| &g.push),
            Action::Force | Action::Delete => covers(|g| &g.push) && covers(|g| &g.force),
            Action::Land => covers(|g| &g.land),
        };
        if granted {
            return Ok(());
        }
        let mut error = refused(
            ErrorCode::PolicyDenied,
            "not_granted",
            format!("{agent} may not {} {name}", action.as_str()),
        );
        error.details.insert("identity".to_owned(), agent.into());
        error
            .details
            .insert("action".to_owned(), action.as_str().into());
        error.details.insert("ref".to_owned(), name.into());
        Err(error)
    }

    /// Whether `who` may record a result for the check `name` (M32-8). `E_AUTH`
    /// `unknown_identity` if no grant names `who`; `E_POLICY_DENIED` `not_granted`
    /// `{identity, action: "check", check}` if the grants that do name no such check. The check
    /// name is judged as it is given: whether the check exists is not asked.
    pub fn check_record(&self, who: &Identity, name: &str) -> Result<(), OpError> {
        let agent = who.agent();
        let mut named = false;
        for grant in self.grants_of(agent) {
            named = true;
            if grant.check.iter().any(|p| p.matches(name)) {
                return Ok(());
            }
        }
        if !named {
            return Err(refused(
                ErrorCode::Auth,
                "unknown_identity",
                format!("no grant of access.toml names {agent}"),
            )
            .with_hint(ACCESS_HINT));
        }
        let mut error = refused(
            ErrorCode::PolicyDenied,
            "not_granted",
            format!("{agent} may not record check {name}"),
        );
        error.details.insert("identity".to_owned(), agent.into());
        error.details.insert("action".to_owned(), "check".into());
        error.details.insert("check".to_owned(), name.into());
        Err(error)
    }

    /// Whether a result of the check `name` recorded by `actor` counts: some grant names `actor`
    /// and lists `name` in `check`, in the file as it is now. An `actor` that is no identity
    /// (a word a later build or a hand-made record holds) counts for no grant, whatever the
    /// patterns say.
    pub fn grants_check(&self, actor: &str, name: &str) -> bool {
        let Ok(who) = Identity::parse(actor) else {
            return false;
        };
        (self.grants_of(who.agent())).any(|grant| grant.check.iter().any(|p| p.matches(name)))
    }

    /// `[checks] retention_days`: how many days results stay in the roll-ups, or
    /// [`DEFAULT_RETENTION_DAYS`].
    pub fn retention_days(&self) -> u32 {
        self.retention_days
    }

    /// The grants whose `who` names `agent`.
    fn grants_of<'a>(&'a self, agent: &'a str) -> impl Iterator<Item = &'a Grant> {
        (self.grants.iter()).filter(move |grant| grant.who.iter().any(|p| p.matches(agent)))
    }

    /// Whether `who` may upload objects over the native wire: a grant that names `who` gives
    /// `push` or `land` on some ref (the native sync design §1 N8). `E_AUTH` if no grant names
    /// `who`; `E_POLICY_DENIED` `{identity, action}` if none of them does.
    pub(crate) fn check_upload(&self, who: &Identity) -> Result<(), OpError> {
        let agent = who.agent();
        let mine = (self.grants.iter()).filter(|grant| grant.who.iter().any(|p| p.matches(agent)));
        let mut named = false;
        for grant in mine {
            if !grant.push.is_empty() || !grant.land.is_empty() {
                return Ok(());
            }
            named = true;
        }

        // No grant uploads: unnamed, as `check` says it, or named and not granted.
        if !named {
            return self.check(who, Action::Push, MAIN);
        }
        let mut error = refused(
            ErrorCode::PolicyDenied,
            "not_granted",
            format!("{agent} may not upload: no grant gives push or land"),
        );
        error.details.insert("identity".to_owned(), agent.into());
        error.details.insert("action".to_owned(), "upload".into());
        Err(error)
    }
}

/// The grants `text` gives, read as `access.toml`: its shape and version, then each grant's
/// patterns and `[checks]`. `E_POLICY_DENIED` `access_file_invalid`, with its line, otherwise.
/// [`Access::load`] reads the bytes (bounded) and calls this; nothing here touches a store.
pub(crate) fn parse(text: &str) -> Result<Access, OpError> {
    // 1. The shape and the version.
    let file: File = toml::from_str(text).map_err(|e| {
        let at = e.span().map_or(0, |span| span.start);
        invalid(line_of(text.as_bytes(), at), e.message())
    })?;
    if *file.version.get_ref() != VERSION {
        let line = line_of(text.as_bytes(), file.version.span().start);
        let found = file.version.get_ref();
        return Err(invalid(
            line,
            &format!("has version {found}, not {VERSION}"),
        ));
    }

    // 2. `[checks]`: how long results stay, in days, from 1 to the most.
    let retention_days = match file.checks.and_then(|checks| checks.retention_days) {
        None => DEFAULT_RETENTION_DAYS,
        Some(days) => u32::try_from(*days.get_ref())
            .ok()
            .filter(|days| (1..=MAX_RETENTION_DAYS).contains(days))
            .ok_or_else(|| {
                let line = line_of(text.as_bytes(), days.span().start);
                let found = days.get_ref();
                invalid(
                    line,
                    &format!("has retention_days {found}, not from 1 to {MAX_RETENTION_DAYS}"),
                )
            })?,
    };

    // 3. Each grant's patterns, and no force on main.
    let grants = (file.grant.into_iter())
        .map(|grant| grant_of(text, grant))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Access {
        grants,
        retention_days,
    })
}

/// The access file's reader for the fuzz target: the grants `bytes` give, or the refusal.
#[cfg(feature = "fuzzing")]
pub fn fuzz_access_file(bytes: &[u8]) -> Result<Access, OpError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| invalid(line_of(bytes, e.valid_up_to()), "is not UTF-8"))?;
    parse(text)
}

/// The grant `file` gives, its patterns checked against `text`'s lines.
fn grant_of(text: &str, file: GrantFile) -> Result<Grant, OpError> {
    let patterns = |list: Vec<Spanned<String>>| {
        (list.into_iter())
            .map(|item| {
                let line = line_of(text.as_bytes(), item.span().start);
                Pattern::parse(item.get_ref()).ok_or_else(|| {
                    invalid(line, &format!("has a bad pattern {:?}", item.get_ref()))
                })
            })
            .collect::<Result<Vec<_>, _>>()
    };

    // 1. A force that covers main is never valid.
    for item in &file.force {
        let covers_main = Pattern::parse(item.get_ref()).is_some_and(|p| p.matches(MAIN));
        if covers_main {
            let line = line_of(text.as_bytes(), item.span().start);
            return Err(invalid(
                line,
                &format!("has force {:?}, which covers main", item.get_ref()),
            ));
        }
    }

    // 2. Every pattern parsed.
    Ok(Grant {
        who: patterns(file.who)?,
        read: file.read,
        push: patterns(file.push)?,
        force: patterns(file.force)?,
        land: patterns(file.land)?,
        check: patterns(file.check)?,
    })
}

/// What a capped read of a file of the store's root needs to know about the file: its name for
/// the one refusal the read makes itself, the most bytes it may hold, and the refusal for a file
/// over them. `access.toml` and `signing.toml` each have one.
pub(crate) struct Capped {
    /// The file's name in the store's root.
    pub(crate) name: &'static str,
    /// The most bytes the file may hold.
    pub(crate) limit: u64,
    /// The error for a file of this many bytes, which is over `limit`.
    pub(crate) too_large: fn(u64) -> OpError,
}

/// What `access.toml` is read as.
const ACCESS_CAPPED: Capped = Capped {
    name: ACCESS_TOML,
    limit: MAX_ACCESS_BYTES,
    too_large,
};

/// The file `capped` names, at `path`: its bytes, or `None` if it is gone. Read on a handle of
/// its own, since the seam reads a file whole: a file that grew past `capped.limit` after it was
/// measured is refused once one byte past the limit is read, never held in full.
pub(crate) fn read_capped(
    fs: &StoreFs,
    path: &Utf8Path,
    capped: &Capped,
) -> Result<Option<Vec<u8>>, OpError> {
    let failed = |e: std::io::Error| io(fs.locate(FileOp::Fs(FsMethod::Read), path, e));

    // 1. A regular file only, as the seam reads: opening a FIFO would block.
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e)),
    };
    if !meta.is_file() {
        let what = format!("{} is not a regular file", capped.name);
        return Err(failed(std::io::Error::new(ErrorKind::InvalidData, what)));
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e)),
    };

    // 2. At most one byte past the limit, which tells a file over it.
    let bytes = take_capped(file, capped.limit).map_err(failed)?;
    let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if read > capped.limit {
        let now = std::fs::metadata(path).map_or(read, |meta| meta.len().max(read));
        return Err((capped.too_large)(now));
    }
    Ok(Some(bytes))
}

/// The file `capped` names, at `path`, for a reader a gate trusts: `None` only when nothing is at
/// `path` itself (`NotFound` of `symlink_metadata`, which does not follow a link). Whatever is
/// there must read as a regular file within the limit: a dangling symlink, a symlink loop, a
/// directory, a read error, or a file gone between the look and the read is the store's I/O
/// refusal, never "no file". `rules.toml` and `signing.toml` are both read through this.
pub(crate) fn read_present(
    fs: &StoreFs,
    path: &Utf8Path,
    capped: &Capped,
) -> Result<Option<Vec<u8>>, OpError> {
    let failed = |e: std::io::Error| io(fs.locate(FileOp::Fs(FsMethod::Read), path, e));
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e)),
    }
    let len = fs.file_len(path).map_err(io)?;
    if len > capped.limit {
        return Err((capped.too_large)(len));
    }
    let Some(bytes) = read_capped(fs, path, capped)? else {
        let what = format!("{} is there and cannot be read", capped.name);
        return Err(failed(std::io::Error::new(ErrorKind::NotFound, what)));
    };
    Ok(Some(bytes))
}

/// What `from` gives, up to `cap + 1` bytes: one more than `cap` says there is more.
fn take_capped(from: impl Read, cap: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// `E_AUTH` `no_access_file`: the store has no `access.toml`, so no caller may do anything.
fn no_access_file() -> OpError {
    refused(
        ErrorCode::Auth,
        "no_access_file",
        "the store has no access.toml: serve grants nothing without one",
    )
    .with_hint(ACCESS_HINT)
}

/// `E_POLICY_DENIED` `access_file_invalid`: `access.toml` `what`, at `line`.
fn invalid(line: u64, what: &str) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "access_file_invalid",
        error::one_line(format!("access.toml {what} (line {line})")),
    )
    .with_hint(ACCESS_HINT);
    error.details.insert("line".to_owned(), line.into());
    error
}

/// `E_POLICY_DENIED` `access_file_invalid` for a file of `len` bytes, over the limit. It is not
/// read, so it names the limit instead of a line.
fn too_large(len: u64) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "access_file_invalid",
        format!("access.toml is {len} bytes, more than {MAX_ACCESS_BYTES}"),
    )
    .with_hint(ACCESS_HINT);
    error.details.insert("bytes".to_owned(), len.into());
    error
        .details
        .insert("limit".to_owned(), MAX_ACCESS_BYTES.into());
    error
}

/// The operations-spec error for a filesystem failure on `access.toml`: its path relative to
/// the store's root.
fn io(e: IoFailure) -> OpError {
    error::op(RepoError::from(StoreError::from(e)))
}

/// The caller `source` names: `--as`'s identity, or `<family>/<remote_user>` under
/// `--user-family`. Naming none is `E_AUTH` `no_identity`.
pub fn resolve_identity(
    source: &IdentitySource,
    remote_user: Option<&str>,
) -> Result<Identity, OpError> {
    match source {
        IdentitySource::Fixed(who) => Ok(who.clone()),
        IdentitySource::UserFamily(family) => user_family(family, remote_user),
        IdentitySource::Absent => Err(refused(
            ErrorCode::Auth,
            "no_identity",
            "serve names no caller: --as is not given, and SWARMOPS_AGENT does not name one for \
             serve",
        )
        .with_hint(NO_IDENTITY_HINT)),
    }
}

/// `<family>/<remote_user>`: `E_AUTH` if the web server names no user, or one the instance
/// grammar refuses.
fn user_family(family: &str, remote_user: Option<&str>) -> Result<Identity, OpError> {
    let Some(user) = remote_user else {
        return Err(refused(
            ErrorCode::Auth,
            "no_remote_user",
            "serve --user-family names no caller: the web server sets no REMOTE_USER",
        )
        .with_hint("authenticate the request in the web server, which then sets REMOTE_USER"));
    };
    Identity::parse(&format!("{family}/{user}")).map_err(|_| {
        refused(
            ErrorCode::Auth,
            "remote_user_invalid",
            error::one_line(format!(
                "REMOTE_USER {user:?} is not an instance of family {family}"
            )),
        )
        .with_hint("instances are [A-Za-z0-9._-]+, not starting with '.'")
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use camino::Utf8PathBuf;
    use swarmops_api::{ErrorCode, Identity, OpError};
    use swarmops_testkit::fs::{Hook, RecordingFs, When};

    use super::{Access, Action, MAX_ACCESS_BYTES, resolve_identity, take_capped};
    use crate::LocalOps;
    use crate::serve::IdentitySource;

    /// The grant of the design's example: every rule of access.toml at once.
    const EXAMPLE: &str = r#"version = 1

[[grant]]
who = ["person/ada", "ci/*"]
read = true
push = ["release/*", "feature/**", "tags/**"]
force = ["feature/**"]
land = ["main", "release/*"]
"#;

    /// A fresh store, its root, and the directory that holds it.
    fn store() -> (tempfile::TempDir, Utf8PathBuf, LocalOps) {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&root, "test").unwrap();
        (dir, root, ops)
    }

    /// The grants of `text` as the store's access.toml.
    fn load(text: &str) -> Result<Access, OpError> {
        let (_dir, root, ops) = store();
        std::fs::write(root.join("access.toml"), text).unwrap();
        Access::load(&ops)
    }

    fn who(agent: &str) -> Identity {
        Identity::parse(agent).unwrap()
    }

    /// Whether `agent` may do `action` on `name` under `access`.
    fn may(access: &Access, agent: &str, action: Action, name: &str) -> bool {
        access.check(&who(agent), action, name).is_ok()
    }

    /// `error` is `access_file_invalid` at `line`, and names no host path.
    fn assert_invalid(error: &OpError, line: u64) {
        assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "access_file_invalid", "{error:?}");
        assert_eq!(error.details["line"], line, "{error:?}");
        assert_no_path(error);
    }

    /// Nothing `error` says holds a host path: an absolute one, or the temp directory's.
    fn assert_no_path(error: &OpError) {
        let text = serde_json::to_string(error).unwrap();
        let tmp = std::env::temp_dir();
        assert!(!text.contains(tmp.to_str().unwrap()), "{text}");
        assert!(!text.contains("/store"), "{text}");
    }

    /// An exact pattern matches its name alone.
    #[test]
    fn exact_name() {
        let access = load(EXAMPLE).unwrap();
        assert!(may(&access, "person/ada", Action::Land, "main"));
        assert!(!may(&access, "person/ada", Action::Land, "mainline"));
        assert!(!may(&access, "person/ada", Action::Land, "main/x"));
        assert!(!may(&access, "person/bob", Action::Read, "main"));
    }

    /// `*` matches one segment, a family's instances among them.
    #[test]
    fn star_is_one_segment() {
        let access = load(EXAMPLE).unwrap();
        assert!(may(&access, "person/ada", Action::Push, "release/2"));
        assert!(!may(&access, "person/ada", Action::Push, "release/2/x"));
        assert!(!may(&access, "person/ada", Action::Push, "release"));
        assert!(may(&access, "ci/runner-1", Action::Push, "release/2"));
    }

    /// A trailing `**` matches every depth below, not the name above it.
    #[test]
    fn trailing_double_star_is_every_depth() {
        let access = load(EXAMPLE).unwrap();
        assert!(may(&access, "person/ada", Action::Push, "feature/a"));
        assert!(may(&access, "person/ada", Action::Push, "feature/a/b/c"));
        assert!(!may(&access, "person/ada", Action::Push, "feature"));
        assert!(!may(&access, "person/ada", Action::Push, "features/a"));
    }

    /// A `**` before the end, and a `*` beside other bytes, make the file invalid.
    #[test]
    fn bad_patterns_are_invalid() {
        for pattern in ["a/**/b", "fe*", "a//b", ""] {
            let text =
                format!("version = 1\n[[grant]]\nwho = [\"person/ada\"]\npush = [{pattern:?}]\n");
            assert_invalid(&load(&text).unwrap_err(), 4);
        }
    }

    /// Grants form a union: what one grant gives, another does not take away.
    #[test]
    fn grants_form_a_union() {
        let text = r#"version = 1
[[grant]]
who = ["person/ada"]
push = ["a"]
[[grant]]
who = ["person/*"]
push = ["b"]
"#;
        let access = load(text).unwrap();
        assert!(may(&access, "person/ada", Action::Push, "a"));
        assert!(may(&access, "person/ada", Action::Push, "b"));
        assert!(!may(&access, "person/bob", Action::Push, "a"));
        assert!(may(&access, "person/bob", Action::Push, "b"));
    }

    /// `push`, `force` and `land` each imply `read`; a grant of none of them reads nothing.
    #[test]
    fn lists_imply_read() {
        for list in ["push", "force", "land"] {
            let text =
                format!("version = 1\n[[grant]]\nwho = [\"person/ada\"]\n{list} = [\"x\"]\n");
            let access = load(&text).unwrap();
            assert!(may(&access, "person/ada", Action::Read, "main"), "{list}");
        }
        let bare = load("version = 1\n[[grant]]\nwho = [\"person/ada\"]\n").unwrap();
        assert!(!may(&bare, "person/ada", Action::Read, "main"));
    }

    /// `force` acts only on refs `push` covers, and grants deletion there: alone it grants
    /// nothing but reading.
    #[test]
    fn force_needs_push() {
        let access = load(EXAMPLE).unwrap();
        for action in [Action::Force, Action::Delete] {
            assert!(
                may(&access, "person/ada", action, "feature/a"),
                "{action:?}"
            );
            assert!(
                !may(&access, "person/ada", action, "release/2"),
                "{action:?}"
            );
        }

        let alone = "version = 1\n[[grant]]\nwho = [\"person/ada\"]\nforce = [\"x\"]\n";
        let access = load(alone).unwrap();
        for action in [Action::Push, Action::Force, Action::Delete, Action::Land] {
            assert!(!may(&access, "person/ada", action, "x"), "{action:?}");
        }
    }

    /// No access.toml refuses every caller: `E_AUTH` `no_access_file`, with no path.
    #[test]
    fn no_file_is_e_auth() {
        let (_dir, _root, ops) = store();
        let error = Access::load(&ops).unwrap_err();
        assert_eq!(error.code, ErrorCode::Auth.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "no_access_file", "{error:?}");
        assert_no_path(&error);
    }

    /// An unknown key is invalid, at its line.
    #[test]
    fn unknown_key_is_invalid() {
        let top = "version = 1\nowner = \"x\"\n";
        assert_invalid(&load(top).unwrap_err(), 2);
        let grant = "version = 1\n[[grant]]\nwho = [\"person/ada\"]\ndelete = [\"x\"]\n";
        assert_invalid(&load(grant).unwrap_err(), 4);
    }

    /// A version other than 1 is invalid, at its line.
    #[test]
    fn version_2_is_invalid() {
        assert_invalid(&load("# grants\nversion = 2\n").unwrap_err(), 2);
    }

    /// A `force` that covers `main` is invalid, at its line, however it covers it.
    #[test]
    fn force_on_main_is_invalid() {
        for pattern in ["main", "*", "**"] {
            let text = format!(
                "version = 1\n[[grant]]\nwho = [\"person/ada\"]\npush = [\"**\"]\nforce = [{pattern:?}]\n"
            );
            assert_invalid(&load(&text).unwrap_err(), 5);
        }
    }

    /// One byte over `MAX_ACCESS_BYTES` is invalid, with no path; the limit itself is read.
    #[test]
    fn over_the_limit_is_invalid() {
        let limit = usize::try_from(MAX_ACCESS_BYTES).unwrap();
        let mut text = EXAMPLE.to_owned();
        text.push_str(&"#".repeat(limit - text.len()));
        assert!(load(&text).is_ok());

        text.push('#');
        let error = load(&text).unwrap_err();
        assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "access_file_invalid", "{error:?}");
        assert_eq!(error.details["limit"], MAX_ACCESS_BYTES, "{error:?}");
        assert_no_path(&error);
    }

    /// A file that grows past the limit after it is measured is refused, and never read whole:
    /// no read of the store's filesystem returns it, so at most one byte past the limit is held.
    #[test]
    fn a_file_grown_after_its_measure_is_not_read_whole() {
        // 1. A valid file that grows to four times the limit right after its length is taken.
        let (_dir, root, _ops) = store();
        let path = root.join("access.toml");
        std::fs::write(&path, EXAMPLE).unwrap();
        let grown = usize::try_from(4 * MAX_ACCESS_BYTES).unwrap();
        let grow = move || {
            let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
            file.write_all(&vec![b'#'; grown]).unwrap();
        };
        let hook: Hook = (
            "file_len access.toml".to_owned(),
            When::After,
            Box::new(grow),
        );
        let (fs, calls) = RecordingFs::new();
        let ops = LocalOps::open_on(&root, fs.with_hook(hook));
        calls();

        // 2. Refused as over the limit; the store's whole-file read never ran on it.
        let error = Access::load(&ops).unwrap_err();
        assert_eq!(error.details["reason"], "access_file_invalid", "{error:?}");
        assert_eq!(error.details["limit"], MAX_ACCESS_BYTES, "{error:?}");
        let calls = calls();
        assert!(!calls.contains(&"read access.toml".to_owned()), "{calls:?}");
    }

    /// An endless source gives one byte past the cap, then is read no further.
    #[test]
    fn a_capped_read_stops_one_byte_past_the_cap() {
        let bytes = take_capped(std::io::repeat(b'#'), MAX_ACCESS_BYTES).unwrap();
        let read = u64::try_from(bytes.len()).unwrap();
        assert_eq!(read, MAX_ACCESS_BYTES + 1, "one byte past the cap");
    }

    /// A caller no grant names is `E_AUTH`, whatever it asks.
    #[test]
    fn unnamed_caller_is_e_auth() {
        let access = load(EXAMPLE).unwrap();
        let error = (access.check(&who("person/bob"), Action::Read, "main")).unwrap_err();
        assert_eq!(error.code, ErrorCode::Auth.as_str(), "{error:?}");
    }

    /// A named caller without the action is `E_POLICY_DENIED`, `{identity, action, ref}`.
    #[test]
    fn named_caller_without_the_action_is_denied() {
        let access = load(EXAMPLE).unwrap();
        let error = (access.check(&who("ci/runner-1"), Action::Delete, "release/2")).unwrap_err();
        assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
        assert_eq!(error.details["identity"], "ci/runner-1", "{error:?}");
        assert_eq!(error.details["action"], "delete", "{error:?}");
        assert_eq!(error.details["ref"], "release/2", "{error:?}");
    }

    /// A grant of `who` for `check`, as a file.
    fn check_file(who: &str, check: &str) -> String {
        format!("version = 1\n[[grant]]\nwho = [{who:?}]\ncheck = [{check}]\n")
    }

    /// `check` lists names whole-segment by the pattern grammar, and implies `read` and nothing
    /// more: no push, force, delete, land or upload.
    #[test]
    fn check_grant_parses_and_implies_read() {
        let text = check_file("ci/*", "\"unit\", \"github/*\"");
        let access = load(&text).unwrap();
        assert!(access.check_record(&who("ci/a"), "unit").is_ok());
        assert!(access.grants_check("ci/a", "unit"));
        assert!(access.grants_check("ci/a", "github/lint"));
        assert!(!access.grants_check("ci/a", "github/lint/x"), "one segment");
        assert!(!access.grants_check("ci/a", "github"));
        assert!(!access.grants_check("ci/a", "unit2"));
        assert!(!access.grants_check("ci/a", "lint"));

        // 1. It implies read.
        assert!(may(&access, "ci/a", Action::Read, "main"));
        // 2. And nothing else.
        for action in [Action::Push, Action::Force, Action::Delete, Action::Land] {
            assert!(!may(&access, "ci/a", action, "main"), "{action:?}");
        }
        assert!(access.check_upload(&who("ci/a")).is_err());

        // 3. A grant of no check reads nothing, as before.
        let bare = load("version = 1\n[[grant]]\nwho = [\"ci/*\"]\ncheck = []\n").unwrap();
        assert!(!may(&bare, "ci/a", Action::Read, "main"));
    }

    /// A bad pattern of `check` is invalid, at its line, as the other lists' are.
    #[test]
    fn check_grant_bad_pattern_has_its_line() {
        for pattern in ["a/**/b", "fe*", "a//b", ""] {
            let text = check_file("ci/*", &format!("\"unit\", {pattern:?}"));
            assert_invalid(&load(&text).unwrap_err(), 4);
        }
    }

    /// `retention_days` is from 1 to 3,650: the ends are read, what is beyond them is invalid at
    /// its line.
    #[test]
    fn retention_days_out_of_range_is_invalid() {
        for days in ["0", "3651", "-1", "4294967297"] {
            let text = format!("version = 1\n[checks]\nretention_days = {days}\n");
            assert_invalid(&load(&text).unwrap_err(), 3);
        }
        for (days, read) in [("1", 1), ("3650", 3_650), ("30", 30)] {
            let text = format!("version = 1\n[checks]\nretention_days = {days}\n");
            assert_eq!(load(&text).unwrap().retention_days(), read);
        }
        let text = "version = 1\n[checks]\nretention_days = \"90\"\n";
        assert_invalid(&load(text).unwrap_err(), 3);
    }

    /// No `[checks]`, or one that names no `retention_days`, keeps results 90 days; a file
    /// without the new keys reads as it did.
    #[test]
    fn retention_days_defaults_to_90() {
        assert_eq!(load(EXAMPLE).unwrap().retention_days(), 90);
        assert_eq!(load("version = 1\n").unwrap().retention_days(), 90);
        assert_eq!(
            load("version = 1\n[checks]\n").unwrap().retention_days(),
            90
        );
        let access = load(EXAMPLE).unwrap();
        assert!(!access.grants_check("person/ada", "unit"), "no check list");
        assert!(access.check_record(&who("person/ada"), "unit").is_err());
    }

    /// An unknown key of `[checks]` is invalid, at its line.
    #[test]
    fn unknown_key_in_checks_is_invalid() {
        let text = "version = 1\n[checks]\nretention_days = 5\nmax_age = 1\n";
        assert_invalid(&load(text).unwrap_err(), 4);
        let table = "version = 1\nchecks = 7\n";
        assert_invalid(&load(table).unwrap_err(), 2);
    }

    /// A caller no grant names is `E_AUTH` `unknown_identity`; one a grant names that covers no
    /// such check is `E_POLICY_DENIED` `not_granted` with the check and the action.
    #[test]
    fn check_record_refusals_have_their_codes() {
        let access = load(&check_file("ci/*", "\"unit\"")).unwrap();

        let error = access.check_record(&who("person/bob"), "unit").unwrap_err();
        assert_eq!(error.code, ErrorCode::Auth.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "unknown_identity", "{error:?}");
        assert!(error.hint.as_deref().unwrap_or("").contains("check"));

        let error = access.check_record(&who("ci/a"), "lint").unwrap_err();
        assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "not_granted", "{error:?}");
        assert_eq!(error.details["identity"], "ci/a", "{error:?}");
        assert_eq!(error.details["action"], "check", "{error:?}");
        assert_eq!(error.details["check"], "lint", "{error:?}");
        assert_eq!(error.message, "ci/a may not record check lint");
    }

    /// Grants add up per name: a grant for one check does not let its holder record another,
    /// and one identity's grant is not another's.
    #[test]
    fn a_grant_for_one_check_is_not_another() {
        let text = "version = 1\n\
            [[grant]]\nwho = [\"ci/ada\"]\ncheck = [\"unit\"]\n\
            [[grant]]\nwho = [\"ci/*\"]\ncheck = [\"docs\"]\n\
            [[grant]]\nwho = [\"person/bob\"]\ncheck = [\"lint\"]\n";
        let access = load(text).unwrap();
        assert!(access.grants_check("ci/ada", "unit"));
        assert!(access.grants_check("ci/ada", "docs"));
        assert!(!access.grants_check("ci/ada", "lint"));
        assert!(!access.grants_check("ci/eve", "unit"));
        assert!(access.grants_check("ci/eve", "docs"));
        assert!(access.grants_check("person/bob", "lint"));
        assert!(!access.grants_check("person/bob", "unit"));
        assert!(!access.grants_check("cix/eve", "docs"), "a family is whole");
    }

    /// An actor that is no identity counts for no grant, whatever the patterns say.
    #[test]
    fn grants_check_refuses_an_unparseable_actor() {
        let access = load(&check_file("**", "\"*\"")).unwrap();
        assert!(access.grants_check("ci/a", "unit"), "a parsed identity");
        for actor in ["", "ci", "ci/", "/a", "ci/.a", "ci/a b", "CI/a", "a/b/c"] {
            assert!(!access.grants_check(actor, "unit"), "{actor:?}");
        }
    }

    /// `--user-family person` with the web server's user `ada` names `person/ada`.
    #[test]
    fn user_family_names_family_slash_user() {
        let source = IdentitySource::UserFamily("person".to_owned());
        assert_eq!(
            resolve_identity(&source, Some("ada")).unwrap(),
            who("person/ada")
        );
    }

    /// No REMOTE_USER, or one outside the instance grammar, names no caller: `E_AUTH`. The
    /// resolver takes no environment, so SWARMOPS_AGENT cannot stand in for it.
    #[test]
    fn user_family_without_a_usable_user_is_e_auth() {
        let source = IdentitySource::UserFamily("person".to_owned());
        for remote_user in [None, Some(""), Some(".hidden"), Some("a/b"), Some("a b")] {
            let error = resolve_identity(&source, remote_user).unwrap_err();
            assert_eq!(
                error.code,
                ErrorCode::Auth.as_str(),
                "{remote_user:?}: {error:?}"
            );
        }
    }

    /// No `--as` names no caller, whatever a web server's user is: `E_AUTH` `no_identity`.
    #[test]
    fn absent_is_e_auth_no_identity() {
        for remote_user in [None, Some("ada")] {
            let error = resolve_identity(&IdentitySource::Absent, remote_user).unwrap_err();
            assert_eq!(error.code, ErrorCode::Auth.as_str(), "{error:?}");
            assert_eq!(error.details["reason"], "no_identity", "{error:?}");
        }
    }

    /// `--as` names the caller, whatever a web server's user is.
    #[test]
    fn fixed_is_its_identity() {
        let who = Identity::parse("person/ada").unwrap();
        let source = IdentitySource::Fixed(who.clone());
        assert_eq!(resolve_identity(&source, None).unwrap(), who);
        assert_eq!(resolve_identity(&source, Some("bob")).unwrap(), who);
    }
}
