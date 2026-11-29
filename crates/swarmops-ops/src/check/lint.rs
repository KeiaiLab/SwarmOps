//! `check lint` (M30-16): what the check file of a tree names that cannot work, found without
//! running anything.
//!
//! ```text
//!   store:  rev ─ resolve once ─ show: root tree ─ the file, as `check list` reads it ─┐
//!   --dir:  DIR ─ <DIR>/.swarmops/checks.toml (no link followed) ──────────────────────┤
//!                                                                                      ▼
//!   each check, by name:  its needs        ─▶ one that is no check of the file, or not of every
//!                                             stage the check is of
//!                         each input       ─▶ a pattern that matches no entry of the tree
//!                                             (inputs::resolve_one, the first match only)
//!                         its dir          ─▶ a directory the tree does not hold
//!   no fault ─▶ the answer; any ─▶ E_CHECK_FILE, reason `lint`, details.lint the whole answer
//! ```
//!
//! A file that does not read is refused as `check list` refuses it, and so are checks that need
//! one another in a circle. The faults are ordered by check name, then by kind (the order of
//! [`CheckLintKind`]), then by value; at most [`MAX_LINT_FAULTS`] are returned and the rest
//! counted. The store form reads the tree through the store, the directory form the files below
//! the directory, following no link; neither runs a check or writes anything.

use std::fmt::Write as _;

use camino::Utf8Path;
use serde_json::Value;
use swarmops_api::{
    CheckLintFaultOut, CheckLintKind, CheckLintReq, CheckLintResp, EntryKindOut, OpError,
    ResolveRevReq, ShowReq, StoreOps,
};

use super::file::quoted;
use super::inputs::{self, HostTree, Resolved, StoreTree, Tree};
use super::{CHECK_FILE, Check, ROOT_DIR, Reason, Refusal, Sources, read_dir, read_from};

/// The most faults one answer returns: the rest are counted in `faults_omitted`.
pub const MAX_LINT_FAULTS: usize = 1_000;

/// `check lint`: the faults of the check file of the tree `req.rev` names, read from the store.
/// The revision is resolved once, and the file and the tree are read at that changeset.
///
/// # Errors
///
/// `E_CHECK_FILE` for a file that does not read, as `check list` gives it, and, for one that
/// reads and holds a fault, with `details.reason` `lint` and the whole answer in
/// `details.lint`; the store's own errors for a revision it does not find.
pub fn lint(store: &dyn StoreOps, req: CheckLintReq) -> Result<CheckLintResp, OpError> {
    // 1. The changeset, once, and its root tree.
    let id = store.resolve_rev(ResolveRevReq::new(req.rev))?.id;
    let mut show = ShowReq::new(id.as_str());
    show.max_changes = 1;
    let root = store.show(show)?.root;

    // 2. The file at that changeset, judged against the tree at that changeset.
    let (file, version, checks) = read_from(&Sources::at(store, &id))?;
    let tree = StoreTree::new(store, id.as_str());
    let mut resp = judge(false, &tree, &checks)?;
    resp.tree = Some(root);
    resp.file = file.map(str::to_owned);
    resp.version = version;
    answer(resp, file)
}

/// `check lint --dir`: the faults of the check file of the directory `dir` of the caller's host,
/// judged against the files below it. The answer is `vouched`: only the caller stands behind
/// them. Neither `.swarmops` nor a file in it is followed if it is a symbolic link, nor is any
/// other.
///
/// # Errors
///
/// As [`lint`]; `E_INVALID_ARG` (`reason` `dir`) for a `dir` that is no directory.
pub fn lint_dir(dir: &Utf8Path) -> Result<CheckLintResp, OpError> {
    let (file, version, checks) = read_dir(dir)?;
    let mut resp = judge(true, &HostTree::new(dir), &checks)?;
    resp.file = file.map(str::to_owned);
    resp.version = version;
    answer(resp, file)
}

/// `resp` as the answer: itself with no fault, else the error that carries it.
fn answer(resp: CheckLintResp, file: Option<&'static str>) -> Result<CheckLintResp, OpError> {
    if resp.faults.is_empty() {
        return Ok(resp);
    }
    Err(refused(&resp, file.unwrap_or(CHECK_FILE)))
}

/// The faults of `checks` (sorted by name) against `tree`.
fn judge(vouched: bool, tree: &dyn Tree, checks: &[Check]) -> Result<CheckLintResp, OpError> {
    let mut resp = CheckLintResp::new(vouched, u64::try_from(checks.len()).unwrap_or(u64::MAX));
    let mut omitted: u64 = 0;
    for check in checks {
        let mut found = faults_of(tree, checks, check)?;
        found.sort_by(|a, b| (a.kind, &a.value).cmp(&(b.kind, &b.value)));
        for fault in found {
            if resp.faults.len() < MAX_LINT_FAULTS {
                resp.faults.push(fault);
            } else {
                omitted += 1;
            }
        }
    }
    resp.faults_omitted = omitted;
    Ok(resp)
}

/// The faults of `check`, in no order: each need that is no check of `checks` or not of every
/// stage `check` is of, each input pattern that matches nothing in `tree`, and its `dir` when
/// the tree holds no directory there.
fn faults_of(
    tree: &dyn Tree,
    checks: &[Check],
    check: &Check,
) -> Result<Vec<CheckLintFaultOut>, OpError> {
    let fault = |kind, field: &str, value: &str| {
        let key = format!("check.{}.{field}", check.name);
        let mut fault = CheckLintFaultOut::new(check.name.as_str(), kind, key, value);
        fault.line = check.line;
        fault
    };
    let mut found = Vec::new();

    // 1. Its needs.
    for need in &check.needs {
        match checks.iter().find(|other| other.name == *need) {
            None => found.push(fault(CheckLintKind::NeedUndefined, "needs", need)),
            Some(other) if !check.stages.iter().all(|stage| other.is_of(*stage)) => {
                found.push(fault(CheckLintKind::NeedOffStage, "needs", need));
            }
            Some(_) => {}
        }
    }

    // 2. Its inputs, each pattern for its first match alone.
    if !check.inputs.is_empty()
        && let Ok(read) = inputs::parse(&check.inputs)
    {
        for (at, pattern) in check.inputs.iter().enumerate() {
            let matched = inputs::resolve_one(tree, &read, at, 1)?;
            if matches!(&matched, Resolved::Entries { entries, .. } if entries.is_empty()) {
                found.push(fault(CheckLintKind::InputMatchesNothing, "inputs", pattern));
            }
        }
    }

    // 3. Its directory.
    if check.dir != ROOT_DIR && !holds_dir(tree, &check.dir)? {
        found.push(fault(CheckLintKind::DirMissing, "dir", &check.dir));
    }
    Ok(found)
}

/// Whether `tree` holds the directory `dir`, a repository path: a directory is no link, and
/// nothing is a directory below one that is not.
fn holds_dir(tree: &dyn Tree, dir: &str) -> Result<bool, OpError> {
    let parent = dir.rsplit_once('/').map(|(parent, _)| parent);
    let entries = tree.list(parent)?;
    Ok(entries
        .iter()
        .any(|entry| entry.path == dir && entry.kind == EntryKindOut::Dir))
}

/// `E_CHECK_FILE`, `reason` `lint`, for `resp`, which holds at least one fault: the first fault's
/// line and key, a message that counts the faults and names the first three, and the whole
/// answer in `details.lint`.
fn refused(resp: &CheckLintResp, file: &'static str) -> OpError {
    let first = &resp.faults[0];
    let total = u64::try_from(resp.faults.len()).unwrap_or(u64::MAX) + resp.faults_omitted;
    let named: Vec<String> = resp.faults.iter().take(3).map(describe).collect();
    let (many, more) = (total != 1, total.saturating_sub(3));
    let mut what = format!(
        "has {total} definition{} that cannot work: {}",
        if many { "s" } else { "" },
        named.join("; ")
    );
    if more > 0 {
        let _ = write!(what, "; and {more} more");
    }
    let mut refusal = Refusal::new(file, Reason::Lint, what).key(first.key.clone());
    if let Some(line) = first.line {
        refusal = refusal.at(line);
    }
    let lint = serde_json::to_value(resp).unwrap_or(Value::Null);
    let mut error = refusal.into_error(resp.vouched);
    error.details.insert("lint".to_owned(), lint);
    error
}

/// What a fault says, in a few words: its key and what is wrong with it.
fn describe(fault: &CheckLintFaultOut) -> String {
    let (key, value) = (&fault.key, quoted(&fault.value));
    match fault.kind {
        CheckLintKind::NeedUndefined => format!("{key} names no check {value}"),
        CheckLintKind::NeedOffStage => {
            format!("{key} {value} is not of every stage of {}", fault.check)
        }
        CheckLintKind::InputMatchesNothing => format!("{key} {value} matches no path"),
        CheckLintKind::DirMissing => format!("{key} {value} is no directory"),
        _ => format!("{key} {value} cannot work"),
    }
}

#[cfg(test)]
mod tests;
