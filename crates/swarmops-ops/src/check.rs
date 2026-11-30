//! A tree's checks (M30): `check list`, from the store at a changeset or from a directory the
//! caller names.
//!
//! ```text
//!   store:  rev ─ resolve once ─ show: root tree ─ read_file .swarmops/checks.toml
//!   --dir:  DIR ─ <DIR>/.swarmops/checks.toml (no link followed) ───────┤
//!                                                                       ▼
//!          the file ─▶ file::parse: version 1, [check.<name>] ─▶ sorted, each digested,
//!                                                              of the stage asked for
//!          no file  ─▶ .swarmops/workspaces.json ─▶ file::parse_legacy: check.argv as default
//!          neither  ─▶ no check; `.swarmops` a symbolic link ─▶ not_a_file, in both forms
//! ```
//!
//! Both forms answer [`CheckListResp`]: the store's `vouched: false` at its `tree`, a
//! directory's `vouched: true`, since only the caller stands behind what it holds. A file that
//! does not read is `E_CHECK_FILE` ([`Refusal::into_error`]). Listing runs no check and writes
//! nothing.
//!
//! A check may declare what it reads: the path patterns of its `inputs` ([`mod@inputs`], M30-3),
//! which resolve against a tree to the entries they match. A check that declares none reads the
//! whole tree.
//!
//! `check lint` (M30-16, [`mod@lint`]) reads the same file and says what it names that cannot
//! work: a need that names no check, an input pattern that matches no path, a directory the
//! tree lacks. It runs nothing.
//!
//! `check run --shadow` (M31-20, [`mod@selection`]) makes a plan, runs every check whatever it says,
//! and records beside each what the plan said and whether it was wrong.
//!
//! A check may name a group ([`mod@group`], M31-8): only one check of a group runs on a host at a
//! time. `check run` takes the group's lock, a file in the directory the operator names, before
//! the check starts and holds it until the check has ended; the check's processes hold it too.
//!
//! `check run` (M31, [`mod@run`]) runs one stage's checks of a directory or of a workspace held
//! clean, each with the environment of [`mod@env`], its output in a log of [`mod@log`]'s format.
//! Once a check has ended, what it reported is read as findings (`intake`): its report file
//! ([`mod@findings`]) and the JUnit and SARIF reports it declares ([`mod@junit`], [`mod@sarif`]).
//! Each check reached then leaves one run line of diagnostics ([`mod@lines`]):
//!
//! ```text
//!   check run ─ each check reached ─▶ lines::Sink ─▶ <dir>/run-lines.jsonl (rotating, unsynced)
//! ```

mod digest;
pub mod env;
mod file;
pub mod findings;
pub mod follow;
pub mod group;
pub mod inputs;
mod intake;
pub mod junit;
mod key;
pub mod lines;
pub mod lint;
pub mod log;
pub mod plan;
pub mod record;
#[allow(dead_code, reason = "check status reads the rules in the next commit")]
pub(crate) mod rules;
pub mod run;
pub mod runs;
pub mod sarif;
pub mod selection;
pub mod status;
pub mod wait;

use std::fs::OpenOptions;
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use camino::Utf8Path;
use serde_json::Value;
use swarmops_api::{
    CheckListReq, CheckListResp, CheckStage, ContentEncoding, ErrorCode, FileKind, OpError,
    ReadFileReq, ResolveRevReq, ShowReq, StoreOps,
};

pub use self::file::{Check, CheckFile, Group, LEGACY_CHECK, ROOT_DIR, Reason, Refusal, Report};
pub use self::file::{parse, parse_legacy};
pub use self::intake::REPORT_FRESH_SLACK;
use crate::error;

/// The check file, at a tree's root.
pub const CHECK_FILE: &str = ".swarmops/checks.toml";

/// The workspaces' settings, whose `check.argv` is the one check of a tree without
/// [`CHECK_FILE`].
pub const LEGACY_FILE: &str = ".swarmops/workspaces.json";

/// The only `version` of [`CHECK_FILE`] this build reads.
pub const CHECK_FILE_VERSION: u32 = 1;

/// The most bytes [`CHECK_FILE`] may hold: 1 MiB.
pub const MAX_CHECK_FILE_BYTES: u64 = 1 << 20;

/// The most checks [`CHECK_FILE`] may hold.
pub const MAX_CHECKS: usize = 1_000;

/// The most bytes of a check's name.
pub const MAX_CHECK_NAME_BYTES: usize = 64;

/// The most strings of a check's `argv`.
pub const MAX_ARGV_ITEMS: usize = 1_024;

/// The most bytes of a check's `argv`, its strings together: 64 KiB.
pub const MAX_ARGV_BYTES: u64 = 64 * 1024;

/// The most reports a check's `reports` may declare.
pub const MAX_CHECK_REPORTS: usize = 16;

/// The most path patterns a check's `inputs` may declare.
pub const MAX_CHECK_INPUTS: usize = 256;

/// The most checks a check's `needs` may name.
pub const MAX_CHECK_NEEDS: usize = 32;

/// The most bytes of one pattern of a check's `inputs`: 4 KiB.
pub const MAX_INPUT_PATTERN_BYTES: usize = 4 * 1024;

/// The most seconds a check's `timeout_s` may give: 24 hours.
pub const MAX_CHECK_TIMEOUT_S: u64 = 86_400;

/// The seconds a check waits for its group when its `group` names no `wait_s`: 15 minutes.
pub const DEFAULT_GROUP_WAIT_S: u64 = 900;

/// The most seconds a group's `wait_s` may give: 24 hours.
pub const MAX_GROUP_WAIT_S: u64 = 86_400;

/// How long `check run` pauses between two tries of a group's lock that another holds: 250 ms.
/// The wait's bound is counted in these pauses.
pub const GROUP_LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// The variable that names the directory of the host's group locks, when `--group-locks` does
/// not: an absolute directory, which the operator makes. It has no default.
pub const GROUP_LOCKS_DIR_ENV: &str = "SWARMOPS_CHECK_GROUP_LOCKS_DIR";

/// The most findings a run of `check run` returns, its checks' together; the rest are counted.
pub const MAX_RUN_FINDINGS: usize = 10_000;

/// The most bytes of the findings' text a run returns (their titles, groups, messages and
/// paths together): 4 MiB. The findings past it are counted.
pub const MAX_RUN_FINDING_BYTES: u64 = 4 << 20;

/// The most bytes of a report read: 64 MiB. A check's report file past it is read to it, its last
/// partial line left out.
pub const MAX_REPORT_BYTES: u64 = 64 << 20;

/// The most a JUnit or SARIF report may nest its elements, or its arrays and objects.
pub const MAX_REPORT_DEPTH: usize = 64;

/// The most bytes of a line of a check's report file: 64 KiB. A longer line is invalid.
pub const MAX_FINDING_LINE_BYTES: usize = 64 * 1024;

/// The most bytes of a finding's title: longer ones are cut with `…`.
pub const MAX_FINDING_TITLE_BYTES: usize = 200;

/// The most bytes of a finding's group: longer ones are cut with `…`.
pub const MAX_FINDING_GROUP_BYTES: usize = 200;

/// The most bytes of a finding's message: 4 KiB; longer ones are cut with `…`.
pub const MAX_FINDING_MESSAGE_BYTES: usize = 4 * 1024;

/// The most bytes of a finding's path: 4 KiB.
pub const MAX_FINDING_PATH_BYTES: usize = 4 * 1024;

/// The most bytes of a check record's summary (M32-2): one line, at least one byte.
pub const MAX_CHECK_SUMMARY_BYTES: usize = 255;

/// The most bytes of a check record's report blob, encoded: 1 MiB. A report file is measured
/// against it before it is read.
pub const MAX_CHECK_REPORT_BLOB_BYTES: u64 = 1 << 20;

/// The most days `[checks] retention_days` of the access file may name (M32-8): ten years.
pub const MAX_RETENTION_DAYS: u32 = 3_650;

/// The days results stay in the roll-ups when the access file names no `retention_days`.
pub const DEFAULT_RETENTION_DAYS: u32 = 90;

/// The most findings a check record's report lists.
pub const MAX_RECORD_FINDINGS: usize = 1_000;

/// The most seconds a check's `max_age_s` may give (M32-9): 365 days.
pub const MAX_CHECK_MAX_AGE_S: u64 = 31_536_000;

/// How far past the clock a check record's time may be before `check status` reads its result as
/// `expired` by `clock` (M32-9): 5 minutes, for the clocks of hosts that differ a little.
pub const CLOCK_SKEW_S: i64 = 300;

/// The seconds `check wait` waits when the request names no timeout (M32-4): an hour. Over MCP
/// the server's own default, 60, is given first.
pub const CHECK_WAIT_DEFAULT_S: u64 = 3_600;

/// The most seconds a `check wait` may name for its timeout or its stall (M32-4): a day.
pub const CHECK_WAIT_MAX_S: u64 = 86_400;

/// The seconds without a change in any required check's result after which `check wait` gives up
/// when the request names no stall (M32-4): ten minutes.
pub const CHECK_STALL_DEFAULT_S: u64 = 600;

/// The milliseconds between two looks of `check wait` (M32-4).
pub const CHECK_WAIT_POLL_MS: u64 = 2_000;

/// The most checks `check wait` lists by name in the details of `E_CHECK_FAILED` or
/// `E_CHECK_PENDING` (M32-4); the rest are counted in `failed_omitted` or `waiting_omitted`.
pub const MAX_WAIT_LISTED: usize = 32;

/// The most results under names no check file defines that `check status` lists (M32-3); the
/// rest are counted in `outside_omitted`.
pub const MAX_STATUS_OUTSIDE: usize = 100;

/// The most bytes of `rules.toml` (M32-15): a longer one is invalid, `E_POLICY_DENIED`.
pub const MAX_RULES_BYTES: u64 = 1 << 20;

/// The most ref patterns one `[[target]]` of `rules.toml` may name.
pub const MAX_RULE_REFS: usize = 64;

/// The most check names one `[[target]]` of `rules.toml` may require.
pub const MAX_RULE_REQUIRE: usize = 64;

/// The most bytes of a required check's name in `rules.toml`.
pub const MAX_RULE_NAME_BYTES: usize = 128;

/// The most bytes of [`LEGACY_FILE`] read, as a workspace reads it.
pub(crate) const MAX_LEGACY_BYTES: u64 = 64 * 1024;

/// The directory the check files are in, below a tree's root.
const SWARMOPS_DIR: &str = ".swarmops";

/// `check list`: the checks the tree of `req.rev` describes, read from the store, those of
/// `req.stage` only when it names one. The revision is resolved once, and both files are read
/// at that changeset.
pub fn list(store: &dyn StoreOps, req: CheckListReq) -> Result<CheckListResp, OpError> {
    // 1. The changeset, once, and its root tree.
    let id = store.resolve_rev(ResolveRevReq::new(req.rev))?.id;
    let mut show = ShowReq::new(id.as_str());
    show.max_changes = 1;
    let tree = store.show(show)?.root;

    // 2. The check file, or else the legacy one, both at that changeset.
    let (file, version, checks) = read_from(&Sources::at(store, &id))?;
    let mut resp = answer(false, file, version, &checks, req.stage);
    resp.tree = Some(tree);
    Ok(resp)
}

/// `check list --dir`: the checks the files below `dir`, a directory of the caller's host,
/// describe, those of `stage` only when it is given. The answer is `vouched`: only the caller
/// stands behind them. Neither `.swarmops` nor a file in it is followed if it is a symbolic
/// link.
pub fn list_dir(dir: &Utf8Path, stage: Option<CheckStage>) -> Result<CheckListResp, OpError> {
    let (file, version, checks) = read_dir(dir)?;
    Ok(answer(true, file, version, &checks, stage))
}

/// The check file of the directory `dir` of the caller's host, or else the legacy one, read as
/// `check list --dir` reads them.
pub(crate) fn read_dir(dir: &Utf8Path) -> Result<Listed, OpError> {
    // 1. A directory.
    if !std::fs::metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        let mut error = error::error(
            ErrorCode::InvalidArg,
            error::one_line(format!("--dir {:?} names no directory", dir.as_str())),
        )
        .with_hint("name the directory whose .swarmops/checks.toml to list: --dir .");
        error.details.insert("reason".to_owned(), "dir".into());
        error.details.insert("dir".to_owned(), dir.as_str().into());
        return Err(error);
    }

    // 2. `.swarmops`, never through a link; then the check file, or else the legacy one.
    let held = host_swarmops(dir)?;
    read_from(&Sources::host(dir, held))
}

/// Whether `.swarmops` below `dir`, a directory of the caller's host, is a directory; a symbolic
/// link there is refused (`E_CHECK_FILE`, `not_a_file`), since a file below it would be read
/// through it.
pub(crate) fn host_swarmops(dir: &Utf8Path) -> Result<bool, OpError> {
    match std::fs::symlink_metadata(dir.join(SWARMOPS_DIR)) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(Refusal::linked_dir(CHECK_FILE).into_error(true))
        }
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(host_failed(SWARMOPS_DIR, &e)),
    }
}

/// Where each file the checks are read from is: the check file, the legacy file, and the
/// directory `.swarmops` that holds them, each of its own, since a plan reads the tree it plans
/// for from the places that hold each of them.
#[derive(Clone, Copy)]
pub(crate) struct Sources<'a> {
    /// `.swarmops`: only a link there is looked for, and only in a store.
    pub(crate) dir: Src<'a>,
    /// [`CHECK_FILE`].
    pub(crate) file: Src<'a>,
    /// [`LEGACY_FILE`].
    pub(crate) legacy: Src<'a>,
}

/// Where one file is read from.
#[derive(Clone, Copy)]
pub(crate) enum Src<'a> {
    /// A changeset of a store, by its full id.
    At(&'a dyn StoreOps, &'a str),
    /// The files below a directory of the caller's host, `.swarmops` of it already looked at.
    Host(&'a Utf8Path),
    /// A tree of a store, by the tree's own id.
    Tree(&'a dyn TreeFiles),
    /// Nothing: the path is not there.
    Absent,
}

/// The files of a tree that a store holds, read by the tree's id rather than a changeset's.
pub(crate) trait TreeFiles {
    /// The bytes of the file `path`, at most `limit` of them; none when the tree holds no such
    /// path. A link or a directory there is `not_a_file`, a file over `limit` `too_large`.
    fn file(&self, path: &'static str, limit: u64) -> Result<Option<Vec<u8>>, OpError>;

    /// Whether `path` is a symbolic link in the tree.
    fn linked(&self, path: &'static str) -> Result<bool, OpError>;
}

impl<'a> Sources<'a> {
    /// Every file of a tree that `tree` reads.
    pub(crate) fn tree(tree: &'a dyn TreeFiles) -> Sources<'a> {
        let src = Src::Tree(tree);
        Sources {
            dir: src,
            file: src,
            legacy: src,
        }
    }

    /// Every file at changeset `id` of `store`.
    pub(crate) fn at(store: &'a dyn StoreOps, id: &'a str) -> Sources<'a> {
        let src = Src::At(store, id);
        Sources {
            dir: src,
            file: src,
            legacy: src,
        }
    }

    /// Every file below `dir` on the host: `held` says whether `.swarmops` is a directory there,
    /// and no file is when it is not.
    pub(crate) fn host(dir: &'a Utf8Path, held: bool) -> Sources<'a> {
        let src = if held { Src::Host(dir) } else { Src::Absent };
        Sources {
            dir: Src::Absent,
            file: src,
            legacy: src,
        }
    }
}

impl Src<'_> {
    /// Whether only the caller stands behind what is read from here.
    fn vouched(&self) -> bool {
        matches!(self, Src::Host(_))
    }

    /// The bytes of `name`, at most `limit` of them; none when nothing is there.
    fn read(&self, name: &'static str, limit: u64) -> Result<Option<Vec<u8>>, OpError> {
        match *self {
            Src::At(store, id) => stored(store, id, name, limit),
            Src::Host(dir) => on_host(dir, name, limit),
            Src::Tree(tree) => tree.file(name, limit),
            Src::Absent => Ok(None),
        }
    }
}

/// The check file of `sources`, or else the legacy one; with neither, a `.swarmops` that is a
/// link in a store, through which neither path is found, is refused as the directory form
/// refuses it. A file that does not read is `E_CHECK_FILE`.
pub(crate) fn read_from(sources: &Sources<'_>) -> Result<Listed, OpError> {
    match sources.file.read(CHECK_FILE, MAX_CHECK_FILE_BYTES)? {
        Some(bytes) => {
            let vouched = sources.file.vouched();
            let read = parse(&bytes).map_err(|refusal| refusal.into_error(vouched))?;
            Ok((Some(CHECK_FILE), Some(read.version), read.checks))
        }
        None => match sources.legacy.read(LEGACY_FILE, MAX_LEGACY_BYTES)? {
            Some(bytes) => legacy(&bytes, sources.legacy.vouched()),
            None => match sources.dir {
                Src::At(store, id) if linked_in_store(store, id)? => {
                    Err(Refusal::linked_dir(CHECK_FILE).into_error(false))
                }
                Src::Tree(tree) if tree.linked(SWARMOPS_DIR)? => {
                    Err(Refusal::linked_dir(CHECK_FILE).into_error(false))
                }
                _ => Ok((None, None, Vec::new())),
            },
        },
    }
}

/// What a file and its version gave: the file's name, its version, its checks.
pub(crate) type Listed = (Option<&'static str>, Option<u32>, Vec<Check>);

/// The legacy file's `bytes`, read: its one check, or none.
fn legacy(bytes: &[u8], vouched: bool) -> Result<Listed, OpError> {
    let check = parse_legacy(bytes).map_err(|refusal| refusal.into_error(vouched))?;
    Ok(match check {
        Some(check) => (Some(LEGACY_FILE), None, vec![check]),
        None => (None, None, Vec::new()),
    })
}

/// The answer: `checks` from `file` at `version`, each with its digest; those of `stage` only
/// when it is given.
fn answer(
    vouched: bool,
    file: Option<&str>,
    version: Option<u32>,
    checks: &[Check],
    stage: Option<CheckStage>,
) -> CheckListResp {
    let of_stage = (checks.iter()).filter(|check| stage.is_none_or(|stage| check.is_of(stage)));
    let mut resp = CheckListResp::new(vouched, of_stage.map(Check::out).collect());
    resp.file = file.map(str::to_owned);
    resp.version = version;
    resp.stage = stage;
    resp
}

/// Whether `.swarmops` at changeset `id` is a symbolic link: a path below it reads as missing
/// then, since the store follows no link.
fn linked_in_store(store: &dyn StoreOps, id: &str) -> Result<bool, OpError> {
    let mut req = ReadFileReq::new(id, SWARMOPS_DIR);
    req.max_bytes = 1;
    match store.read_file(req) {
        Ok(read) => Ok(read.kind == FileKind::Symlink),
        Err(e)
            if e.code == ErrorCode::PathNotFound.as_str()
                || e.code == ErrorCode::IsDir.as_str() =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The bytes of `path` at changeset `id`, at most `limit` of them; none when the tree holds no
/// such path. A link or a directory there is `not_a_file`, a file over `limit` `too_large`.
fn stored(
    store: &dyn StoreOps,
    id: &str,
    path: &'static str,
    limit: u64,
) -> Result<Option<Vec<u8>>, OpError> {
    // 1. At most the limit, so that a larger file is never read whole.
    let mut req = ReadFileReq::new(id, path);
    req.max_bytes = limit;
    let read = match store.read_file(req) {
        Ok(read) => read,
        Err(e) if e.code == ErrorCode::PathNotFound.as_str() => return Ok(None),
        Err(e) if e.code == ErrorCode::IsDir.as_str() => {
            return Err(Refusal::not_a_file(path).into_error(false));
        }
        Err(e) => return Err(e),
    };

    // 2. A file of the limit or fewer bytes, as its bytes.
    if read.kind == FileKind::Symlink {
        return Err(Refusal::not_a_file(path).into_error(false));
    }
    if read.size > limit || read.truncated {
        return Err(Refusal::too_large(path, read.size, limit).into_error(false));
    }
    match read.encoding {
        ContentEncoding::Base64 => STANDARD.decode(read.content).map(Some).map_err(|e| {
            error::error(
                ErrorCode::Internal,
                format!("{path} came back as base64 that does not decode: {e}"),
            )
        }),
        _ => Ok(Some(read.content.into_bytes())),
    }
}

/// The bytes of `<dir>/<name>`, at most `limit` of them, read on a handle of its own
/// ([`open_bounded`]); none when nothing is there. A link, a directory or anything but a file
/// there is `not_a_file`, a file over `limit` `too_large`.
fn on_host(dir: &Utf8Path, name: &'static str, limit: u64) -> Result<Option<Vec<u8>>, OpError> {
    match open_bounded(&dir.join(name), limit) {
        Ok(Opened::Missing) => Ok(None),
        Ok(Opened::NotAFile) => Err(Refusal::not_a_file(name).into_error(true)),
        Ok(Opened::File { bytes, size }) => {
            let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            if read > limit {
                return Err(Refusal::too_large(name, size.max(read), limit).into_error(true));
            }
            Ok(Some(bytes))
        }
        Err(e) => Err(host_failed(name, &e)),
    }
}

/// What [`open_bounded`] found at a path.
#[derive(Debug)]
pub(crate) enum Opened {
    /// Nothing.
    Missing,
    /// A symbolic link, a directory, a FIFO or another kind of entry: nothing behind it read.
    NotAFile,
    /// A regular file: its first bytes, at most one past the limit (so that more than the limit
    /// tells a file over it), and its size as opened.
    File {
        /// Its bytes, from the start.
        bytes: Vec<u8>,
        /// Its size when it was opened.
        size: u64,
    },
}

/// Opens the file at `path` and reads at most one byte past `limit` of it, on a handle of its
/// own. The check file and a check's report file are opened this way.
pub(crate) fn open_bounded(path: &Utf8Path, limit: u64) -> std::io::Result<Opened> {
    // 1. A file, not followed if it is a link.
    let seen = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return Ok(Opened::NotAFile),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Opened::Missing),
        Err(e) => return Err(e),
    };

    // 2. The same file opened: a link put there since fails the open (`O_NOFOLLOW`), a FIFO
    //    does not block it (`O_NONBLOCK`, which a regular file's reads ignore), and anything else
    //    is refused by what was opened.
    let file = match (OpenOptions::new().read(true))
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Ok(Opened::NotAFile),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Opened::Missing),
        Err(e) => return Err(e),
    };
    let opened = file.metadata()?;
    if !opened.is_file() || (opened.dev(), opened.ino()) != (seen.dev(), seen.ino()) {
        return Ok(Opened::NotAFile);
    }

    // 3. At most one byte past the limit, which tells a file over it.
    let mut bytes = Vec::new();
    (file.take(limit.saturating_add(1))).read_to_end(&mut bytes)?;
    Ok(Opened::File {
        bytes,
        size: opened.len(),
    })
}

/// `E_IO` for `name`, below the directory the caller named, that could not be read: the
/// message names it relative to that directory, never by the host's whole path, and
/// `details.vouched` is `true`, as in every answer about a directory's files.
fn host_failed(name: &str, e: &std::io::Error) -> OpError {
    let mut error = error::error(
        ErrorCode::Io,
        error::one_line(format!("{name} cannot be read: {}", e.kind())),
    );
    error.details.insert("path".to_owned(), Value::from(name));
    error
        .details
        .insert("vouched".to_owned(), Value::from(true));
    error
}

/// The reader of `rules.toml` for the fuzz target: for each `[[target]]` the number of its ref
/// patterns, its stage and its required names, or the refusal.
#[cfg(feature = "fuzzing")]
pub fn fuzz_rules_file(bytes: &[u8]) -> Result<Vec<(usize, CheckStage, Vec<String>)>, OpError> {
    let rules = rules::parse(bytes)?;
    Ok(rules.summary())
}

#[cfg(test)]
mod tests;
