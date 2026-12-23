//! `check plan` (M30-4): which of a tree's checks a change needs, and why.
//!
//! ```text
//!   store:      head ─ land_check (one item) ─▶ onto, outcome, root, paths ─┐
//!   workspace:  its chain ─ land_check ─▶ the same, and its edits on disk ───┤
//!   directory:  DIR, and the changed paths the caller gives ─────────────────┤
//!                                                                            ▼
//!         the check file of the tree planned for ─ decide ─▶ per check: run | not_applicable,
//!                                                            with one reason
//! ```
//!
//! A plan never resolves a pattern against a tree: it matches the changed paths against each
//! check's `inputs` ([`mod@super::inputs`]). The first rule that holds decides a check:
//!
//! ```text
//!   1. its definition or stages differ from the target's      run  definition_changed
//!   2. the plan is widened (a cause it names), or a need of    run  widened
//!      the check is no check of the file or of the stage asked
//!   3. no inputs: a path changed / none                        run  whole_tree / not_applicable
//!   4. a changed path matches an input / none does             run  input_changed / not_applicable
//! ```
//!
//! Then each `not_applicable` check that a check that runs needs, transitively, is `run`,
//! `needed`, and `needed_by` names the first by name of the checks that run and need it
//! directly. A named check (`names`) brings the checks it needs, as `check run` selects them.
//!
//! A plan fails closed: whatever it cannot read or tell makes the checks `run`, never
//! `not_applicable`, and a file that does not read is an error, never an empty plan. The causes
//! are [`CheckPlanWidened`]'s, and the plan names the first of them in this order: `conflict`,
//! `definitions_merged`, `changes_unknown`, `changes_truncated`, `path_unreadable`,
//! `edits_outside`.
//!
//! The directory form's changed paths come from the caller, as [`Changed::from_parts`] reads
//! them: given as arguments, and read from a file of lines or of NUL-separated entries.

use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8Path;
use serde_json::json;
use swarmops_api::{
    CheckPlanCheckOut, CheckPlanReason, CheckPlanReq, CheckPlanResp, CheckPlanState,
    CheckPlanWidened, CheckStage, ErrorCode, ItemOutcome, LandCheckItemOut, LandCheckReq,
    LandItemIn, OpError, PathChange, Rev, ShowReq, StoreOps,
};
use swarmops_core::RepoPath;
use swarmops_ws::check::Edits;
use swarmops_ws::workspace::Locate;

use super::{
    CHECK_FILE, Check, LEGACY_FILE, MAX_CHECK_FILE_BYTES, MAX_LEGACY_BYTES, Opened, SWARMOPS_DIR,
    Sources, Src, host_failed, host_swarmops, inputs, open_bounded, read_dir, read_from, stored,
};
use crate::error;

/// The most changed paths a plan reads: more widen every check (`changes_truncated`).
pub const MAX_PLAN_CHANGED_PATHS: usize = 100_000;

/// The most bytes of a list of changed paths read from a file: 16 MiB. A file past it is read to
/// it and marked cut.
pub const MAX_PLAN_CHANGED_BYTES: u64 = 16 << 20;

/// The paths a change touched, as far as the plan could read them, and why it could not read
/// more.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Changed {
    /// The changed repository paths, sorted bytewise, each once; none when they are not known.
    pub paths: Option<Vec<String>>,
    /// Why the whole plan is widened, if it is: the first cause in the plan's order.
    pub widened: Option<CheckPlanWidened>,
}

impl Changed {
    /// Changed paths nobody gave: the plan is widened (`changes_unknown`).
    pub fn unknown() -> Changed {
        Changed {
            paths: None,
            widened: Some(CheckPlanWidened::ChangesUnknown),
        }
    }

    /// Exactly `paths`, sorted, each once, read in full: nothing widens the plan yet.
    pub fn known(paths: Vec<String>) -> Changed {
        let paths: BTreeSet<String> = paths.into_iter().collect();
        Changed {
            paths: Some(paths.into_iter().collect()),
            widened: None,
        }
    }

    /// Widens the plan by `cause`, unless a cause that comes first in the plan's order is named
    /// already.
    pub fn widen(&mut self, cause: CheckPlanWidened) {
        if self.widened.is_none_or(|have| rank(cause) < rank(have)) {
            self.widened = Some(cause);
        }
    }

    /// Whether a changed path is one of those that hold the tree's check definitions: the check
    /// file, the legacy file or `.swarmops` itself.
    pub fn touches_definitions(&self) -> bool {
        let holds =
            |path: &String| [SWARMOPS_DIR, CHECK_FILE, LEGACY_FILE].contains(&path.as_str());
        self.paths
            .as_ref()
            .is_some_and(|paths| paths.iter().any(holds))
    }

    /// The paths of the directory form, from what the caller gave: `listed`, and the entries of
    /// `file`, one list. Nothing given at all is [`Changed::unknown`]; a list given and empty is
    /// no change. An entry that is no repository path, holds a control character, is not UTF-8
    /// or (in a list of lines) starts with a quote, as git quotes a path it cannot print, is
    /// left out and widens the plan (`path_unreadable`); more than [`MAX_PLAN_CHANGED_PATHS`]
    /// paths, and a file marked cut, widen it as `changes_truncated`. The fuzz target's entry.
    pub fn from_parts(listed: &[String], file: Option<ChangedFile<'_>>) -> Changed {
        // 1. Nothing given: not known.
        if listed.is_empty() && file.is_none() {
            return Changed::unknown();
        }

        // 2. The arguments, then the file's entries, the last one dropped if it is empty.
        let mut taken = Taken::default();
        for entry in listed {
            taken.add(entry);
        }
        let mut cut = false;
        if let Some(file) = file {
            cut = file.cut;
            let separator = if file.nul { 0 } else { b'\n' };
            let mut parts = file.bytes.split(|byte| *byte == separator).peekable();
            while let Some(entry) = parts.next() {
                if entry.is_empty() && parts.peek().is_none() {
                    break;
                }
                match std::str::from_utf8(entry) {
                    Ok(text) if file.nul || !text.starts_with('"') => taken.add(text),
                    _ => taken.unreadable = true,
                }
            }
        }

        // 3. Known, widened by what could not be read in full.
        let mut changed = Changed::known(taken.paths.into_iter().collect());
        if taken.over || cut {
            changed.widen(CheckPlanWidened::ChangesTruncated);
        }
        if taken.unreadable {
            changed.widen(CheckPlanWidened::PathUnreadable);
        }
        changed
    }
}

/// A list of changed paths read from a file.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct ChangedFile<'a> {
    /// The file's bytes, at most [`MAX_PLAN_CHANGED_BYTES`] of them.
    pub bytes: &'a [u8],
    /// Whether its entries are separated by NUL (`git diff --name-only -z`), not by a newline.
    pub nul: bool,
    /// Whether the file held more than `bytes` does.
    pub cut: bool,
}

impl<'a> ChangedFile<'a> {
    /// The file `bytes`, whole, of lines.
    pub fn new(bytes: &'a [u8]) -> ChangedFile<'a> {
        ChangedFile {
            bytes,
            nul: false,
            cut: false,
        }
    }
}

/// The paths a list gave, and what it gave that could not be read.
#[derive(Default)]
struct Taken {
    /// The readable paths, at most [`MAX_PLAN_CHANGED_PATHS`].
    paths: BTreeSet<String>,
    /// Whether an entry could not be read.
    unreadable: bool,
    /// Whether more paths were given than are kept.
    over: bool,
}

impl Taken {
    /// Takes `entry` if it is a repository path with no control character.
    fn add(&mut self, entry: &str) {
        if entry.chars().any(char::is_control) || RepoPath::new(entry).is_err() {
            self.unreadable = true;
        } else if self.paths.len() >= MAX_PLAN_CHANGED_PATHS && !self.paths.contains(entry) {
            self.over = true;
        } else {
            self.paths.insert(entry.to_owned());
        }
    }
}

/// Where `cause` stands in the order the plan names a widening in.
fn rank(cause: CheckPlanWidened) -> u8 {
    match cause {
        CheckPlanWidened::Conflict => 0,
        CheckPlanWidened::DefinitionsMerged => 1,
        CheckPlanWidened::ChangesUnknown => 2,
        CheckPlanWidened::ChangesTruncated => 3,
        CheckPlanWidened::PathUnreadable => 4,
        CheckPlanWidened::EditsOutside => 5,
        _ => 6,
    }
}

/// The list of changed paths in the file at `path`, read on a handle of its own that follows no
/// link and does not wait on a FIFO, and whether the file held more than
/// [`MAX_PLAN_CHANGED_BYTES`] (the bytes are cut to it). `E_INVALID_ARG` (`reason`
/// `changed_from`) for nothing there, or no regular file.
pub fn changed_file(path: &Utf8Path) -> Result<(Vec<u8>, bool), OpError> {
    match open_bounded(path, MAX_PLAN_CHANGED_BYTES) {
        Ok(Opened::File { mut bytes, .. }) => {
            let cut = u64::try_from(bytes.len()).is_ok_and(|read| read > MAX_PLAN_CHANGED_BYTES);
            if cut {
                bytes.truncate(usize::try_from(MAX_PLAN_CHANGED_BYTES).unwrap_or(usize::MAX));
            }
            Ok((bytes, cut))
        }
        Ok(Opened::Missing | Opened::NotAFile) => {
            let mut error = error::error(
                ErrorCode::InvalidArg,
                error::one_line(format!(
                    "--changed-from {:?} is no file to read",
                    path.as_str()
                )),
            )
            .with_hint("name a file of changed paths, one a line (--nul: separated by NUL)");
            error
                .details
                .insert("reason".to_owned(), "changed_from".into());
            Err(error)
        }
        Err(e) => Err(host_failed(path.as_str(), &e)),
    }
}

/// What the plan holds the target's definitions to.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum Target<'a> {
    /// There is no target to compare with (the directory form): no definition is changed.
    Unchecked,
    /// The target's file does not read, or the definitions are too unknown to compare: every
    /// check's definition is changed.
    Unreadable,
    /// The checks the target's file defines, sorted by name.
    Checks(&'a [Check]),
}

/// What [`decide`] makes of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Decided {
    /// Each selected check, sorted by name.
    pub checks: Vec<CheckPlanCheckOut>,
    /// The checks the target defines (of the stage) that the candidate does not.
    pub removed: Vec<String>,
}

/// The plan: each check of `candidate` of `stage` (every stage when none), those `names` names if
/// any and the checks they need, `run` or `not_applicable` as the first rule that holds says,
/// against `target`'s definitions and the `changed` paths, and then `run` for what a check that
/// runs needs; and the checks `target` defines of the stage that `candidate` does not. The names
/// must be those of checks of the file: [`check_names`] says. Pure.
pub fn decide(
    target: Target<'_>,
    candidate: &[Check],
    changed: &Changed,
    stage: Option<CheckStage>,
    names: &[String],
) -> Decided {
    // 1. The checks asked for, each judged.
    let of_stage = |check: &&Check| stage.is_none_or(|stage| check.is_of(stage));
    let wanted = with_needs(candidate, stage, names);
    let mut checks: Vec<CheckPlanCheckOut> = (candidate.iter())
        .filter(of_stage)
        .filter(|check| wanted.is_empty() || wanted.contains(check.name.as_str()))
        .map(|check| {
            let (mark, why) = judge(target, candidate, check, changed, stage);
            let digest = check.definition_digest();
            let mut out = CheckPlanCheckOut::new(check.name.clone(), mark, why, digest);
            out.stages.clone_from(&check.stages);
            out.needs.clone_from(&check.needs);
            out.labels.clone_from(&check.labels);
            out.size_hint.clone_from(&check.size_hint);
            out
        })
        .collect();
    checks.sort_by(|a, b| a.name.cmp(&b.name));
    bring_needed(&mut checks);

    // 2. What the target defines of the stage and the candidate no longer does.
    let mut removed: Vec<String> = match target {
        Target::Checks(old) => (old.iter())
            .filter(of_stage)
            .filter(|old| {
                !candidate
                    .iter()
                    .filter(of_stage)
                    .any(|c| c.name == old.name)
            })
            .map(|old| old.name.clone())
            .collect(),
        _ => Vec::new(),
    };
    removed.sort();
    Decided { checks, removed }
}

/// The names a plan covers: those of `names` and, transitively, the checks they need that are
/// checks of `candidate` of `stage` (every stage when none); none when no name is given, which
/// covers every check. A need that is no such check is left out: its dependant is widened.
fn with_needs<'c>(
    candidate: &'c [Check],
    stage: Option<CheckStage>,
    names: &'c [String],
) -> BTreeSet<&'c str> {
    let mut wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    let mut todo: Vec<&str> = wanted.iter().copied().collect();
    while let Some(name) = todo.pop() {
        let Some(check) = candidate.iter().find(|check| check.name == name) else {
            continue;
        };
        for need in &check.needs {
            let known = candidate.iter().find(|c| c.name == *need);
            if known.is_some_and(|c| stage.is_none_or(|stage| c.is_of(stage)))
                && wanted.insert(need.as_str())
            {
                todo.push(need.as_str());
            }
        }
    }
    wanted
}

/// Makes `run` for `needed` each `not_applicable` check of `checks` that a check that runs needs,
/// transitively (a check made to run counts), with `needed_by` the first by name of the checks
/// that run and need it directly. Each need of each check that runs is followed once, from where
/// each name stands, read once: the work is the checks times their needs, whatever the file.
fn bring_needed(checks: &mut [CheckPlanCheckOut]) {
    let mut at: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (n, check) in checks.iter().enumerate() {
        at.entry(check.name.clone()).or_default().push(n);
    }
    let needed = |checks: &[CheckPlanCheckOut], d: usize| -> Vec<usize> {
        (checks[d].needs.iter())
            .flat_map(|need| {
                tally(1);
                at.get(need).into_iter().flatten().copied()
            })
            .collect()
    };

    // 1. From each check that runs, what it needs, each check made to run followed in turn.
    let mut todo: Vec<usize> = (0..checks.len())
        .filter(|&n| checks[n].state == CheckPlanState::Run)
        .collect();
    while let Some(d) = todo.pop() {
        for n in needed(checks, d) {
            if checks[n].state == CheckPlanState::NotApplicable {
                checks[n].state = CheckPlanState::Run;
                checks[n].reason = CheckPlanReason::Needed;
                todo.push(n);
            }
        }
    }

    // 2. Who needs each, by name: the smallest of the checks that run and need it directly.
    let mut first: Vec<Option<usize>> = vec![None; checks.len()];
    for d in 0..checks.len() {
        if checks[d].state != CheckPlanState::Run {
            continue;
        }
        for n in needed(checks, d) {
            let smaller = first[n].is_none_or(|by| checks[d].name < checks[by].name);
            if checks[n].reason == CheckPlanReason::Needed && smaller {
                first[n] = Some(d);
            }
        }
    }
    for (n, by) in first.into_iter().enumerate() {
        if let Some(by) = by {
            checks[n].needed_by = Some(checks[by].name.clone());
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The steps [`bring_needed`] took on this thread: its tests bound its work by them.
    static STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `n` steps of [`bring_needed`], which its tests read.
#[cfg(test)]
fn tally(n: u64) {
    STEPS.with(|steps| steps.set(steps.get() + n));
}

/// Nothing: steps are counted in tests only.
#[cfg(not(test))]
fn tally(_: u64) {}

/// The state and the reason of `check`: the first rule that holds.
fn judge(
    target: Target<'_>,
    candidate: &[Check],
    check: &Check,
    changed: &Changed,
    stage: Option<CheckStage>,
) -> (CheckPlanState, CheckPlanReason) {
    use CheckPlanReason as Why;
    use CheckPlanState::{NotApplicable, Run};

    // 1. A definition that is not the target's.
    if definition_changed(target, check, stage) {
        return (Run, Why::DefinitionChanged);
    }

    // 2. A plan that could not tell, or a need that is no check of the file or of the stage
    //    asked: what the check waits for is not known.
    let (Some(paths), None) = (&changed.paths, changed.widened) else {
        return (Run, Why::Widened);
    };
    let resolved = |need: &String| {
        (candidate.iter()).any(|c| c.name == *need && stage.is_none_or(|stage| c.is_of(stage)))
    };
    if !check.needs.iter().all(resolved) {
        return (Run, Why::Widened);
    }

    // 3. No inputs: the whole tree is the input.
    if check.inputs.is_empty() {
        return if paths.is_empty() {
            (NotApplicable, Why::NoInputChanged)
        } else {
            (Run, Why::WholeTree)
        };
    }

    // 4. Declared inputs: one of them matches a changed path. A pattern that does not read
    //    cannot be, since the file did; if one did not, the check runs.
    let Ok(inputs) = inputs::parse(&check.inputs) else {
        return (Run, Why::Widened);
    };
    if paths.iter().any(|path| inputs.matches(path)) {
        (Run, Why::InputChanged)
    } else {
        (NotApplicable, Why::NoInputChanged)
    }
}

/// Whether `check`'s definition, or the stages that matter, are not the `target`'s: the target
/// has no check of the name, its digest differs, or, with a stage asked, the stage is not among
/// its stages, else its stage set is not the check's.
fn definition_changed(target: Target<'_>, check: &Check, stage: Option<CheckStage>) -> bool {
    match target {
        Target::Unchecked => false,
        Target::Checks(old) => {
            let Some(old) = old.iter().find(|old| old.name == check.name) else {
                return true;
            };
            let stages_differ = match stage {
                Some(stage) => !old.is_of(stage),
                None => old.stages != check.stages,
            };
            stages_differ || old.definition_digest() != check.definition_digest()
        }
        Target::Unreadable => true,
    }
}

/// Whether every name of `names` is a check of `checks` and, when a stage is asked, of it:
/// `E_INVALID_ARG`, `details.reason` `check` or `stage`, naming the first that is not (by name
/// order), as `check run` refuses it. `at` names what the file belongs to.
pub fn check_names(
    checks: &[Check],
    stage: Option<CheckStage>,
    names: &[String],
    at: &str,
) -> Result<(), OpError> {
    let wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    for name in wanted {
        let Some(check) = checks.iter().find(|check| check.name == name) else {
            let mut error = invalid(format!("no check is named {name:?} in {at}"), "check");
            error.details.insert("check".to_owned(), name.into());
            return Err(error.with_hint("swarmops check list shows each check and its stages"));
        };
        if let Some(stage) = stage
            && !check.is_of(stage)
        {
            let mut error = invalid(
                format!("the check {name} is not of the stage {stage}"),
                "stage",
            );
            error.details.insert("check".to_owned(), name.into());
            error
                .details
                .insert("stages".to_owned(), json!(check.stages));
            return Err(error.with_hint(format!(
                "give the check's stage: --stage {}",
                check.stages[0]
            )));
        }
    }
    Ok(())
}

/// `E_INVALID_ARG` with `details.reason` `reason`.
fn invalid(what: String, reason: &str) -> OpError {
    let mut error = error::error(ErrorCode::InvalidArg, error::one_line(what));
    error.details.insert("reason".to_owned(), reason.into());
    error
}

/// `check plan HEAD`: the plan of landing `req.head` onto `req.target`, as `land_check` plans
/// one change. The store is only read, and no lock is taken: a change another process lands
/// meanwhile is not in the plan, which names the target's head it was made on (`onto`).
pub fn plan(store: &dyn StoreOps, req: CheckPlanReq) -> Result<CheckPlanResp, OpError> {
    // 1. The change, planned by the landing's own check.
    let CheckPlanReq {
        head,
        base,
        target,
        idempotency_key,
        stage,
        checks,
        ..
    } = req;
    let mut item = LandItemIn::new(head);
    item.base = base;
    item.idempotency_key = idempotency_key;
    let mut land = LandCheckReq::new(vec![item]);
    land.target.clone_from(&target);
    let landed = store.land_check(land)?;
    let Some(item) = landed.items.first() else {
        return Err(error::error(
            ErrorCode::Internal,
            "land_check answered no item for the one change asked",
        ));
    };

    // 2. The plan of what it lands.
    let (resp, _) = planned(store, &landed.onto, &target, item, None, stage, &checks)?;
    Ok(resp)
}

/// `check plan --ws`: the plan of the workspace `at` names: landing its chain onto its target,
/// and what is edited in its files. The workspace is read as `ws status` reads it (settled, not
/// stale, a materialisation a crash left finished) and left as it was; the store is only read.
/// Edits make the answer `vouched`, since no changeset holds them.
pub fn plan_ws(
    ctx: &swarmops_ws::Ctx<'_>,
    at: &Locate,
    stage: Option<CheckStage>,
    names: &[String],
) -> Result<CheckPlanResp, OpError> {
    let (resp, _) = planned_ws(ctx, at, stage, names)?;
    Ok(resp)
}

/// [`plan_ws`], and the changed paths the plan was made from, which its answer holds only the
/// count of: what `check run --shadow` gives each check. The workspace is read as `plan_ws` reads
/// it, and no lock is taken.
pub fn planned_ws(
    ctx: &swarmops_ws::Ctx<'_>,
    at: &Locate,
    stage: Option<CheckStage>,
    names: &[String],
) -> Result<(CheckPlanResp, Changed), OpError> {
    // 1. Its chain and its edits.
    let edits = swarmops_ws::check::edits(ctx, at, MAX_PLAN_CHANGED_PATHS)?;

    // 2. The chain planned as a land of it would be, then its edits added.
    let mut item = LandItemIn::new(edits.head.as_str());
    item.base = Some(Rev::from(edits.base.as_str()));
    let mut land = LandCheckReq::new(vec![item]);
    land.target.clone_from(&edits.target);
    let landed = ctx.store.land_check(land)?;
    let Some(item) = landed.items.first() else {
        return Err(error::error(
            ErrorCode::Internal,
            "land_check answered no item for the workspace's chain",
        ));
    };
    planned(
        ctx.store,
        &landed.onto,
        &edits.target,
        item,
        Some(&edits),
        stage,
        names,
    )
}

/// `check plan --dir`: the plan of the files below `dir`, a directory of the caller's host, for
/// the `changed` paths the caller gave. No store is opened; the answer is `vouched`.
pub fn plan_dir(
    dir: &Utf8Path,
    changed: &Changed,
    stage: Option<CheckStage>,
    names: &[String],
) -> Result<CheckPlanResp, OpError> {
    let (file, version, checks) = read_dir(dir)?;
    check_names(&checks, stage, names, "the directory")?;
    // There is no target tree to compare with: a changed definition is every check's.
    let target = if changed.touches_definitions() {
        Target::Unreadable
    } else {
        Target::Unchecked
    };
    let decided = decide(target, &checks, changed, stage, names);
    let mut resp = CheckPlanResp::new(true, decided.checks);
    resp.file = file.map(str::to_owned);
    resp.version = version;
    resp.stage = stage;
    resp.changed = count(changed);
    resp.widened_by = changed.widened;
    Ok(resp)
}

/// The plan of `item`, a land check of a change onto `target`, whose head was `onto`; with the
/// `edits` of a workspace, if it is one.
fn planned(
    store: &dyn StoreOps,
    onto: &str,
    target: &str,
    item: &LandCheckItemOut,
    edits: Option<&Edits>,
    stage: Option<CheckStage>,
    names: &[String],
) -> Result<(CheckPlanResp, Changed), OpError> {
    // 1. The files the checks are read from: those of the tree the change lands, each from where
    //    it is, and an edited one from the workspace.
    let (sources, mut merged) = sources(store, item, onto);
    let sources = match edits {
        Some(edits) => {
            let (sources, edited) = overlay(store, onto, sources, edits)?;
            merged |= edited;
            sources
        }
        None => sources,
    };
    let (file, version, checks) = read_from(&sources)?;
    check_names(&checks, stage, names, "the tree of the change")?;

    // 2. The changed paths, and what keeps them from being read in full.
    let mut changed = changed_of(item, edits);
    if merged {
        changed.widen(CheckPlanWidened::DefinitionsMerged);
    }

    // 3. The definitions at the target's head, which each check's is compared with: a file that
    //    does not read there leaves nothing to compare, and every definition is changed.
    let at_target = match read_from(&Sources::at(store, onto)) {
        Ok((_, _, defined)) => Some(defined),
        Err(e) if e.code == ErrorCode::CheckFile.as_str() => None,
        Err(e) => return Err(e),
    };
    let against = at_target
        .as_deref()
        .map_or(Target::Unreadable, Target::Checks);
    let decided = decide(against, &checks, &changed, stage, names);

    // 4. The answer: vouched for only when the workspace holds edits no changeset records.
    let dirty = edits.is_some_and(|edits| !edits.paths.is_empty() || edits.outside);
    let tree = match item.outcome {
        ItemOutcome::Clean if !dirty => item.root.clone(),
        ItemOutcome::NothingToLand | ItemOutcome::Replayed if !dirty => {
            let mut show = ShowReq::new(onto);
            show.max_changes = 1;
            Some(store.show(show)?.root)
        }
        _ => None,
    };
    let mut resp = CheckPlanResp::new(dirty, decided.checks);
    resp.file = file.map(str::to_owned);
    resp.version = version;
    resp.stage = stage;
    resp.target = Some(target.to_owned());
    resp.onto = Some(onto.to_owned());
    resp.head = Some(item.head.clone());
    resp.workspace = edits.map(|edits| edits.name.clone());
    resp.outcome = Some(item.outcome);
    resp.tree = tree;
    resp.changed = count(&changed);
    resp.widened_by = changed.widened;
    resp.removed = decided.removed;
    Ok((resp, changed))
}

/// How many paths `changed` holds, if they are known.
fn count(changed: &Changed) -> Option<u64> {
    (changed.paths.as_ref()).map(|paths| u64::try_from(paths.len()).unwrap_or(u64::MAX))
}

/// The paths `item` changes, and those a workspace's `edits` add. A change that conflicts has
/// none that are known; a list that could not be read in full widens the plan.
fn changed_of(item: &LandCheckItemOut, edits: Option<&Edits>) -> Changed {
    let mut paths: BTreeSet<String> = (item.paths.iter())
        .map(|summary| summary.path.clone())
        .collect();
    if let Some(edits) = edits {
        paths.extend(edits.paths.iter().cloned());
    }
    let over = paths.len() > MAX_PLAN_CHANGED_PATHS;
    let clean = matches!(
        item.outcome,
        ItemOutcome::Clean | ItemOutcome::NothingToLand | ItemOutcome::Replayed
    );
    let mut changed = if clean {
        Changed::known(paths.into_iter().take(MAX_PLAN_CHANGED_PATHS).collect())
    } else {
        Changed {
            paths: None,
            widened: Some(CheckPlanWidened::Conflict),
        }
    };
    if over || item.paths_truncated || edits.is_some_and(|edits| edits.truncated) {
        changed.widen(CheckPlanWidened::ChangesTruncated);
    }
    if edits.is_some_and(|edits| edits.outside) {
        changed.widen(CheckPlanWidened::EditsOutside);
    }
    changed
}

/// Where each file the checks are read from is, for the tree the change `item` lands onto `onto`:
/// the landed tree is the target's with the listed paths changed, so each path of
/// the check file, the legacy file and `.swarmops` is read from the changeset that holds what the
/// landed tree holds there. The flag says that one of them is merged from both sides, whose
/// bytes no changeset holds.
///
/// ```text
///   not listed        the target's entry         at onto
///   added, modified   the head's entry           at head
///   deleted           nothing                    absent
///   merged            neither side's bytes       at head, flagged
///   (paths cut)       a path before the last one listed is complete: not listed, at onto;
///                     one after it is unknown: at head
///   conflict          all three at head          nothing to land, replayed: all at onto
/// ```
fn sources<'a>(
    store: &'a dyn StoreOps,
    item: &'a LandCheckItemOut,
    onto: &'a str,
) -> (Sources<'a>, bool) {
    let head = item.head.as_str();
    let mut merged = false;
    let mut at = |path: &str| -> Src<'a> {
        let (src, flagged) = source_of(store, item, onto, head, path);
        merged |= flagged;
        src
    };
    let sources = Sources {
        dir: at(SWARMOPS_DIR),
        file: at(CHECK_FILE),
        legacy: at(LEGACY_FILE),
    };
    (sources, merged)
}

/// Where `path` is read from, as [`sources`] says, and whether it is merged.
fn source_of<'a>(
    store: &'a dyn StoreOps,
    item: &LandCheckItemOut,
    onto: &'a str,
    head: &'a str,
    path: &str,
) -> (Src<'a>, bool) {
    match item.outcome {
        ItemOutcome::NothingToLand | ItemOutcome::Replayed => (Src::At(store, onto), false),
        ItemOutcome::Clean => clean_source(store, item, onto, head, path),
        _ => (Src::At(store, head), false),
    }
}

/// Where `path` is read from when the change lands clean: by the table of [`sources`].
fn clean_source<'a>(
    store: &'a dyn StoreOps,
    item: &LandCheckItemOut,
    onto: &'a str,
    head: &'a str,
    path: &str,
) -> (Src<'a>, bool) {
    // 1. Listed: the change's entry, or nothing, or bytes of neither side.
    if let Some(listed) = item.paths.iter().find(|listed| listed.path == path) {
        return match listed.change {
            PathChange::Added | PathChange::Modified => (Src::At(store, head), false),
            PathChange::Deleted => (Src::Absent, false),
            _ => (Src::At(store, head), true),
        };
    }

    // 2. Not listed: the target's, unless the list was cut before this path.
    let complete = (item.paths.last()).is_some_and(|last| last.path.as_str() > path);
    if item.paths_truncated && !complete {
        (Src::At(store, head), false)
    } else {
        (Src::At(store, onto), false)
    }
}

/// `sources`, with the files a workspace edited read from the workspace's directory instead: the
/// check file and the legacy file by their own edit, all three by an edit of `.swarmops`. The
/// flag says that the edit and the target's own change would merge into bytes no changeset
/// holds: the target changed the file since the workspace's base (a read that fails counts as a
/// change), or `.swarmops` itself was edited.
fn overlay<'a>(
    store: &dyn StoreOps,
    onto: &str,
    mut sources: Sources<'a>,
    edits: &'a Edits,
) -> Result<(Sources<'a>, bool), OpError> {
    let edited = |path: &str| edits.paths.iter().any(|edit| edit == path);
    let dir = edits.dir.as_path();
    if edited(SWARMOPS_DIR) {
        let src = if host_swarmops(dir)? {
            Src::Host(dir)
        } else {
            Src::Absent
        };
        let sources = Sources {
            dir: Src::Absent,
            file: src,
            legacy: src,
        };
        return Ok((sources, true));
    }
    let mut merged = false;
    if edited(CHECK_FILE) {
        sources.file = Src::Host(dir);
        merged |= target_moved(store, onto, &edits.base, CHECK_FILE, MAX_CHECK_FILE_BYTES);
    }
    if edited(LEGACY_FILE) {
        sources.legacy = Src::Host(dir);
        merged |= target_moved(store, onto, &edits.base, LEGACY_FILE, MAX_LEGACY_BYTES);
    }
    Ok((sources, merged))
}

/// Whether the target's head `onto` holds other bytes at `path` than the workspace's `base`
/// does, or nothing in one and something in the other; a read that fails counts as other bytes.
fn target_moved(
    store: &dyn StoreOps,
    onto: &str,
    base: &str,
    path: &'static str,
    limit: u64,
) -> bool {
    match (
        stored(store, onto, path, limit),
        stored(store, base, path, limit),
    ) {
        (Ok(at_onto), Ok(at_base)) => at_onto != at_base,
        _ => true,
    }
}

#[cfg(test)]
mod tests;
