//! `check run` (M31-1): the checks of one stage, one at a time, each after the checks it needs
//! (M30-7) and otherwise in name order, each with no shell and no stdin, in its own process
//! group, under its timeout, its output in a log of its own.
//!
//! ```text
//!   --dir DIR:  DIR's checks (check::list_dir) ─┐
//!   workspace:  held clean and locked ──────────┤  (swarmops_ws::check::hold_for_run), its
//!               checks read from the store at   │   lock held to the end; the store only read
//!               the changeset its files are ────┤
//!                                               ▼
//!   select the stage's (or the named, and what they need) ─▶ a need that names no check of
//!                         the stage refuses the run (E_CHECK_FILE, `need`) ─▶ the run order
//!                         ─▶ with --shadow, the plan, once (check::plan): each check's state and
//!                         reason, kept beside it; a plan that cannot be made is recorded and
//!                         every check runs, `run` and `widened`
//!                       ─▶ the run's directory, its lock, run.json (running),
//!                                        runs past the 20 kept removed
//!   each check, needs first: one whose need did not pass is `skipped`, not started, unless it
//!                        is `always`; else, if it names a group and its dir is one, the
//!                        group's lock on the host (check::group), waited for up to the
//!                        group's wait_s ─▶ its dir ─▶ its environment (check::env) ─▶ the
//!                        process runner, which gives the check's processes the lock's
//!                        descriptor too,
//!                        the output into its LineLog ─▶ its outcome ─▶ its group gone, its
//!                        report file and the reports it declares read (check::intake):
//!                        findings, within the run's bound; a declared report is looked at
//!                        before the check starts, so that one left from before is not read;
//!                        then its run line appended (check::lines), the group let go, and
//!                        run.json written again (running, the checks ended so far), before
//!                        the next starts
//!   run.json (ended), the lock let go ─▶ all passed: the result; else E_CHECK_FAILED{run}
//! ```
//!
//! In the directory form, a run also removes the runs of each other directory that is gone: a
//! key directory whose `dir` file names a path that is not there any more, none of whose runs
//! holds its lock. So the runs root does not grow with every throwaway directory checked.
//!
//! A run directory holds `run.json`, `lock` (held while the run runs), `logs/<check>.log` and
//! `checks/<check>/`, the paths each check's environment names. Nothing there is synced: they
//! are diagnostics, which nothing decides from. A set stop flag (a signal, in the CLI) kills the
//! running check's group: that check is `cancelled`, the ones after it `not_run`. A check
//! `skipped` has no process, no log and no run line, and counts among the checks that did not
//! pass. A shadow run (M31-20) runs every check as any run does: the plan changes no outcome,
//! no exit status and no check that starts; it is recorded in each check's result and line, the
//! checks it would have skipped are `would_skip`, those among them that failed are `misses`, and
//! the changed paths it knows are in `changed` in the run's directory. A check whose group stayed held for the whole of its wait is `not_started`, reason
//! `group`: no process and no log, a run line; the run goes on with the next check. A stop that
//! comes while a check waits leaves it and the later ones `not_run`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use swarmops_api::{
    CheckListReq, CheckListResp, CheckNotStarted, CheckOut, CheckOutcome, CheckPlanState,
    CheckRunOut, CheckRunReq, CheckRunResp, CheckStage, ErrorCode, OpError,
};
use swarmops_store::utf8_path;
use swarmops_ws::run::{self, Env, Measure, Output, Spec, Stream};
use swarmops_ws::workspace::Locate;

use super::env::{self, Pinned, REPORT_FILE};
use super::findings::Budget;
use super::group::{self, Guard, Taken};
use super::intake;
use super::lines::{self, Sink};
use super::log::{End, LineLog, Start, dir_key};
use super::plan::{self, Changed};
use super::selection::{self, Shadow};
use super::{CHECK_FILE, LEGACY_FILE, Reason, Refusal, list, list_dir};
use crate::error;

/// How many runs a directory or a workspace keeps: the newest 20, the one starting among them.
pub const KEPT_CHECK_RUNS: usize = 20;

/// Where a workspace keeps its runs, below its `.swarmws/`.
pub const WS_RUNS_DIR: &str = ".swarmws/check-runs";

/// The variable that names where a directory's runs go, else the state directory's
/// `swarmops/check-runs`.
pub const CHECK_RUNS_DIR_ENV: &str = "SWARMOPS_CHECK_RUNS_DIR";

/// The format of `run.json`.
pub const RUN_FILE_FORMAT: u32 = 1;

/// A run's record, in its directory.
pub const RUN_FILE: &str = "run.json";

/// The file a run's lock is held on, in its directory.
pub const RUN_LOCK: &str = "lock";

/// The mode of each directory a run makes: the runs root, a directory's key directory, a run's
/// directory and those in it, which only their owner reads, as `.swarmws/` is.
pub const RUNS_DIR_MODE: u32 = 0o700;

/// The file below a directory's runs that names the directory they are of.
const DIR_FILE: &str = "dir";

/// The file in a shadow run's directory that holds the changed paths its plan knows.
pub const CHANGED_FILE: &str = "changed";

/// What a run takes from its host, which no API type carries: the variables to pass, the stop
/// flag, the caller's environment, where a directory's runs go, and where the run lines go.
#[non_exhaustive]
pub struct RunOpts<'a> {
    /// The names of the caller's variables the checks also get (`--pass`).
    pub pass: Vec<String>,
    /// Set: the running check's group is killed, and no later check starts.
    pub stop: Option<&'a AtomicBool>,
    /// The caller's environment.
    pub lookup: &'a dyn Fn(&str) -> Option<OsString>,
    /// Where a directory's runs go (the directory form); none when the host gives no place.
    pub runs_root: Option<PathBuf>,
    /// The directory the caller named for the run lines ([`lines::named`]); none: beside the
    /// directory's runs, or in the workspace's.
    pub lines: Option<PathBuf>,
    /// The directory of the host's group locks ([`group::named`]); none when the caller names
    /// none, which refuses a run that has a check naming a group.
    pub group_locks: Option<PathBuf>,
    /// How a wait for a group pauses: `thread::sleep`; a seam, so that no test sleeps.
    pub(crate) pause: &'a dyn Fn(Duration),
    /// Run in shadow mode (`--shadow`), in the directory form: the workspace form's is
    /// `CheckRunReq::shadow`.
    pub shadow: bool,
    /// The changed paths the plan of a shadow run is made from, in the directory form: unknown
    /// unless the caller gave them.
    pub changed: Changed,
    /// Why the caller's changed paths could not be read, in the directory form: a shadow run
    /// records it as its plan's error and runs every check.
    pub changed_error: Option<OpError>,
}

impl<'a> RunOpts<'a> {
    /// A run that passes nothing more, with no stop flag, no runs root, no directory named for
    /// its lines and none for the group locks, reading the caller's environment through
    /// `lookup`.
    pub fn new(lookup: &'a dyn Fn(&str) -> Option<OsString>) -> RunOpts<'a> {
        RunOpts {
            pass: Vec::new(),
            stop: None,
            lookup,
            runs_root: None,
            lines: None,
            group_locks: None,
            pause: &thread::sleep,
            shadow: false,
            changed: Changed::unknown(),
            changed_error: None,
        }
    }

    /// Whether the stop flag is set.
    fn stopped(&self) -> bool {
        self.stop.is_some_and(|stop| stop.load(Ordering::SeqCst))
    }
}

/// `check run --dir`: the checks of `stage` (those of `names`, if any) of the directory `dir`,
/// as `check::list_dir` reads them, run there. `vouched`: only the caller stands behind the
/// files. The runs go below `opts.runs_root`, keyed by the directory's canonical path.
pub fn run_dir(
    dir: &Path,
    stage: CheckStage,
    names: &[String],
    opts: &RunOpts<'_>,
) -> Result<CheckRunResp, OpError> {
    // 1. The request, then the checks, read from the directory.
    env::check_pass(&opts.pass)?;
    let listed = list_dir(dir, None).map_err(rehint_dir)?;
    let selected = select(
        &listed,
        stage,
        names,
        utf8_path::text(dir),
        &format!("--dir {dir}", dir = dir.display()),
    )?;
    group::preflight(opts.group_locks.as_deref(), &selected)?;
    let root = canonical(dir)?;
    let shadow = opts.shadow.then(|| {
        let planned = match &opts.changed_error {
            Some(e) => Err(e.clone()),
            None => plan::plan_dir(dir, &opts.changed, Some(stage), names)
                .map(|resp| (resp, opts.changed.clone())),
        };
        selection::shadow_of(planned, &names_of(&selected))
    });

    // 2. Where its runs go: below the runs root, by the directory's key.
    let Some(runs_root) = &opts.runs_root else {
        let mut error = error::error(
            ErrorCode::InvalidArg,
            format!(
                "this host gives no place for check runs: set {CHECK_RUNS_DIR_ENV} to an \
                 absolute directory"
            ),
        );
        error.details.insert("reason".to_owned(), "runs_dir".into());
        return Err(error);
    };
    let runs = runs_root.join(dir_key(&root));
    make_dir(&runs)?;
    let which = runs.join(DIR_FILE);
    if !which.exists() {
        std::fs::write(&which, format!("{root}\n", root = root.display()))
            .map_err(|e| io_failed(&which, &e))?;
    }

    // 3. The runs of directories that are gone, then the run.
    forget_gone(runs_root, &runs);
    let mut subject = Subject::new(true, root, stage, runs);
    subject.shadow = shadow;
    subject.hint_at = format!("--dir {dir}", dir = dir.display());
    run_checks(&subject, &listed, &selected, opts)
}

/// `check_run`: the checks of `req.stage` (those of `req.checks`, if any) of workspace
/// `req.workspace`, held clean and locked for the run, read from the store at the changeset its
/// files stand for, run in its directory. Not `vouched`: the files are that changeset's tree.
/// The store is only read. It needs no identity: it writes no store, only its run's files in the
/// workspace.
pub fn run_ws(
    ctx: &swarmops_ws::Ctx<'_>,
    req: CheckRunReq,
    opts: &RunOpts<'_>,
) -> Result<CheckRunResp, OpError> {
    // 1. The request, then the workspace held, then its checks, read from the store there.
    let CheckRunReq {
        workspace,
        stage,
        checks,
        shadow,
        ..
    } = req;
    env::check_pass(&opts.pass)?;
    let at = Locate::Name(workspace);
    let held = swarmops_ws::check::hold_for_run(ctx, &at)?;
    let listed = list(ctx.store, CheckListReq::new(held.changeset.as_str()))?;
    let selected = select(&listed, stage, &checks, &held.name, &held.changeset)?;
    group::preflight(opts.group_locks.as_deref(), &selected)?;
    // The plan of a shadow run, made under the workspace's lock (the planner takes none), and
    // never stopping the run.
    let shadow = shadow.then(|| {
        let planned = plan::planned_ws(ctx, &at, Some(stage), &checks);
        selection::shadow_of(planned, &names_of(&selected))
    });

    // 2. The run, in the workspace's private state, the lock held throughout.
    let runs = held.dir.join(WS_RUNS_DIR);
    make_dir(&runs)?;
    let mut subject = Subject::new(false, held.dir.clone(), stage, runs);
    subject.workspace = Some(held.name.clone());
    subject.changeset = Some(held.changeset.clone());
    subject.tree = Some(held.tree.clone());
    subject.shadow = shadow;
    subject.hint_at = format!("--ws {}", held.name);
    let ran = run_checks(&subject, &listed, &selected, opts);
    drop(held);
    ran
}

/// What a run runs on: its form, its root, its stage, where its runs go.
struct Subject {
    /// Whether only the caller stands behind the files.
    vouched: bool,
    /// The directory the checks' `dir`s are below.
    root: PathBuf,
    /// The stage run.
    stage: CheckStage,
    /// The directory the run's own goes in, beside the runs kept.
    runs: PathBuf,
    /// The workspace's name, in the workspace form.
    workspace: Option<String>,
    /// The changeset its files stand for, in the workspace form.
    changeset: Option<String>,
    /// That changeset's root tree, in the workspace form.
    tree: Option<String>,
    /// How a hint names this form: `--dir DIR` or `--ws NAME`.
    hint_at: String,
    /// What the plan said, in a shadow run.
    shadow: Option<Shadow>,
}

impl Subject {
    /// A run of `stage` on `root`, kept below `runs`.
    fn new(vouched: bool, root: PathBuf, stage: CheckStage, runs: PathBuf) -> Subject {
        Subject {
            vouched,
            root,
            stage,
            runs,
            workspace: None,
            changeset: None,
            tree: None,
            hint_at: String::new(),
            shadow: None,
        }
    }
}

/// The names of `checks`, in their order.
fn names_of(checks: &[CheckOut]) -> Vec<String> {
    checks.iter().map(|check| check.name.clone()).collect()
}

/// `out`, with what the plan of a shadow run said of it (none outside one).
fn planned(mut out: CheckRunOut, shadow: Option<&Shadow>) -> CheckRunOut {
    if let Some(shadow) = shadow {
        let (state, reason) = shadow.of(&out.name);
        out.plan = Some(state);
        out.plan_reason = Some(reason);
    }
    out
}

/// The checks of `listed` to run, in the order to run them: those of `stage`, or of them those
/// `names` names (each once) and, transitively, the checks they need; each after the checks it
/// needs, and otherwise by name. `E_INVALID_ARG` for a name the file does not define (`check`),
/// one not of the stage (`stage`), or nothing selected (`no_checks`); `E_CHECK_FILE` (`need`)
/// for a need of a selected check that is no check of the file or not of the stage, for the
/// first dependant by name and its first such need; `at` names the directory or workspace, and
/// `list_at` is what `check list` takes to list the same file: `--dir DIR`, or the changeset.
fn select(
    listed: &CheckListResp,
    stage: CheckStage,
    names: &[String],
    at: &str,
    list_at: &str,
) -> Result<Vec<CheckOut>, OpError> {
    // 1. Each name, defined and of the stage.
    let wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    for name in &wanted {
        let Some(check) = listed.checks.iter().find(|c| c.name == *name) else {
            let mut error = invalid(format!("no check is named {name:?} in {at}"), "check");
            error.details.insert("check".to_owned(), (*name).into());
            return Err(error.with_hint(format!("swarmops check list {list_at} --stage {stage}")));
        };
        if !check.stages.contains(&stage) {
            let mut error = invalid(
                format!("the check {name} is not of the stage {stage}"),
                "stage",
            );
            error.details.insert("check".to_owned(), (*name).into());
            error
                .details
                .insert("stages".to_owned(), json!(check.stages));
            return Err(error.with_hint(format!(
                "give the check's stage: --stage {}",
                check.stages[0]
            )));
        }
    }

    // 2. The stage's checks, those named if any and what they need, in name order.
    let in_stage: Vec<&CheckOut> = (listed.checks.iter())
        .filter(|c| c.stages.contains(&stage))
        .collect();
    let mut chosen: BTreeSet<&str> = if wanted.is_empty() {
        in_stage.iter().map(|c| c.name.as_str()).collect()
    } else {
        wanted.clone()
    };
    let mut todo: Vec<&str> = chosen.iter().copied().collect();
    while let Some(name) = todo.pop() {
        let Some(check) = in_stage.iter().find(|c| c.name == name) else {
            continue;
        };
        for need in &check.needs {
            if in_stage.iter().any(|c| c.name == *need) && chosen.insert(need.as_str()) {
                todo.push(need.as_str());
            }
        }
    }
    let selected: Vec<&CheckOut> = (in_stage.iter().copied())
        .filter(|c| chosen.contains(c.name.as_str()))
        .collect();

    // 3. Each need, of the stage.
    for check in &selected {
        for need in &check.needs {
            if !selected.iter().any(|c| c.name == *need) {
                return Err(need_refused(listed, check, need, stage));
            }
        }
    }
    let selected: Vec<CheckOut> = in_order(&selected).into_iter().cloned().collect();
    if selected.is_empty() {
        let what = match &listed.file {
            Some(file) => format!("{file} of {at} names no check of the stage {stage}"),
            None => {
                format!("{at} has no .swarmops/checks.toml, and no check.argv in {LEGACY_FILE}")
            }
        };
        let mut error = invalid(format!("{what}: nothing to run"), "no_checks");
        error
            .details
            .insert("stage".to_owned(), stage.as_str().into());
        if let Some(file) = &listed.file {
            error
                .details
                .insert("file".to_owned(), file.as_str().into());
        }
        return Err(error.with_hint(format!(
            "swarmops check list {list_at} shows each check's stages"
        )));
    }
    Ok(selected)
}

/// `selected` in the order to run it: of the checks all of whose needs have been placed, the
/// first by name, and again. `selected` is by name and its needs are all in it; a cycle, which
/// the file's reader refuses, would leave the rest in name order.
fn in_order<'c>(selected: &[&'c CheckOut]) -> Vec<&'c CheckOut> {
    let mut placed: BTreeSet<&str> = BTreeSet::new();
    let mut order: Vec<&CheckOut> = Vec::with_capacity(selected.len());
    let mut left: Vec<&CheckOut> = selected.to_vec();
    while !left.is_empty() {
        let at = (left.iter())
            .position(|c| c.needs.iter().all(|need| placed.contains(need.as_str())))
            .unwrap_or(0);
        let next = left.remove(at);
        placed.insert(next.name.as_str());
        order.push(next);
    }
    order
}

/// `E_CHECK_FILE`, `reason` `need`: `check` of the stage `stage` names `need`, which `listed`'s
/// file does not define, or defines but not of that stage.
fn need_refused(
    listed: &CheckListResp,
    check: &CheckOut,
    need: &str,
    stage: CheckStage,
) -> OpError {
    let key = format!("check.{}.needs", check.name);
    let defined = listed.checks.iter().any(|c| c.name == need);
    let what = if defined {
        format!("has {key} {need:?}, which is not of the stage {stage}")
    } else {
        format!("has {key} {need:?}, which is no check of the file")
    };
    let mut refusal = Refusal::new(CHECK_FILE, Reason::Need, what).key(key);
    if let Some(line) = check.line {
        refusal = refusal.at(line);
    }
    let mut error = refusal.into_error(listed.vouched);
    error
        .details
        .insert("check".to_owned(), check.name.as_str().into());
    error.details.insert("need".to_owned(), need.into());
    error
        .details
        .insert("stage".to_owned(), stage.as_str().into());
    error
}

/// The result of `check`, which was not started because its need `need` did not pass.
fn skipped(check: &CheckOut, need: String) -> CheckRunOut {
    let mut out = CheckRunOut::new(
        &check.name,
        CheckOutcome::Skipped,
        &check.definition_digest,
        check.timeout_s,
    );
    out.need = Some(need);
    out
}

/// The first by name of the checks `check` needs that did not end `passed`, among the `selected`
/// checks and their results `so_far` (the same length, in the same order); none when every need
/// passed.
fn unmet(check: &CheckOut, selected: &[CheckOut], so_far: &[CheckRunOut]) -> Option<String> {
    let at: BTreeMap<&str, usize> = (selected.iter().enumerate())
        .map(|(at, c)| (c.name.as_str(), at))
        .collect();
    (check.needs.iter())
        .find(|need| {
            at.get(need.as_str())
                .is_some_and(|at| so_far[*at].outcome != CheckOutcome::Passed)
        })
        .cloned()
}

/// The run of `selected`, of `listed`'s file, on `subject`: its directory made and locked, each
/// check run in turn, its record written at the start, after each check and at the end. Every
/// check passed: the
/// result; else `E_CHECK_FAILED` with the result in `details.run`.
fn run_checks(
    subject: &Subject,
    listed: &CheckListResp,
    selected: &[CheckOut],
    opts: &RunOpts<'_>,
) -> Result<CheckRunResp, OpError> {
    // 1. The run's directory, its lock, its record, and the runs past the kept count gone.
    let id = uuid::Uuid::now_v7().to_string();
    let dir = subject.runs.join(&id);
    make_dir(&dir.join("logs"))?;
    let lock_path = dir.join(RUN_LOCK);
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| io_failed(&lock_path, &e))?;
    lock.lock().map_err(|e| io_failed(&lock_path, &e))?;
    let file = listed.file.clone().unwrap_or_default();
    let mut resp = new_resp(subject, listed, selected, (id.as_str(), dir.as_path()));
    let shadow = subject.shadow.as_ref();

    // 2. What the checks inherit: the legacy check its caller's whole environment.
    let legacy = file == LEGACY_FILE;
    let inherited = if legacy {
        Vec::new()
    } else {
        env::inherited(&opts.pass, opts.lookup)
    };
    resp.inherited_all = legacy;
    resp.inherited_env = inherited.iter().map(|(name, _)| name.clone()).collect();
    write_record(&dir, "running", &resp).map_err(|e| record_failed(e, &resp))?;
    prune(&subject.runs, &id);
    if let Some(shadow) = shadow {
        start_shadow(shadow, &dir);
    }

    // 3. Each check in turn, until the run is stopped. It was stopped only if that cancelled a
    //    check or left one not run: a stop once the last check has exited changes nothing. A
    //    check reached leaves its run line before the next starts: diagnostics, whose failure
    //    is a warning and changes nothing here.
    let started = Instant::now();
    let mut budget = Budget::new();
    let mut sink = Sink::resolve(opts.lines.as_deref(), &subject.runs);
    let of = lines::Of {
        run: &id,
        stage: subject.stage,
        vouched: subject.vouched,
        shadow: shadow.is_some(),
        tree: subject.tree.as_deref(),
        workspace: subject.workspace.as_deref(),
        run_dir: &dir,
    };
    for (at, check) in selected.iter().enumerate() {
        if opts.stopped() {
            break;
        }
        // A check whose need did not pass is not started, unless it is `always`: no process, no
        // log, no run line.
        if !check.always
            && let Some(need) = unmet(check, selected, &resp.checks)
        {
            resp.checks[at] = planned(skipped(check, need), shadow);
            let _ = write_record(&dir, "running", &resp);
            continue;
        }
        // A stop that comes while it waits for its group ends the run.
        let at_ctx = (id.as_str(), dir.as_path());
        let Some(Reached {
            guard,
            ran,
            cwd,
            before,
        }) = reach(subject, at_ctx, check, (inherited.as_slice(), legacy), opts)
        else {
            break;
        };
        let mut out = planned(ran.out, shadow);
        take_findings(&mut out, &dir, check, (&cwd, &before), &mut budget);
        let times = lines::Times {
            at_ms: ran.at_ms,
            wait_ms: millis(ran.started.saturating_duration_since(started)),
            peak_rss_kib: ran.peak_rss_kib,
        };
        if let Some(warning) = sink.append(&lines::line_of(&of, &out, &times)) {
            let _ = writeln!(io::stderr(), "warning: run lines: {warning}");
        }
        drop(guard);
        let cancelled = out.outcome == CheckOutcome::Cancelled;
        resp.checks[at] = out;
        // The record so far, for a reader of a run that still runs; diagnostics, as the lines.
        let _ = write_record(&dir, "running", &resp);
        if cancelled {
            break;
        }
    }
    conclude(&mut resp, started, &budget);

    // 4. The record of the end, the lock let go; the answer.
    let recorded = write_record(&dir, "ended", &resp);
    let _ = lock.unlock();
    drop(lock);
    recorded.map_err(|e| record_failed(e, &resp))?;
    if resp.failed.is_empty() {
        return Ok(resp);
    }
    Err(failed(&resp, &subject.hint_at))
}

/// The result of the run `id` in `dir` before any check has run: every check `not_run`, and in a
/// shadow run what the plan said of each, and the error that kept a plan from being made.
fn new_resp(
    subject: &Subject,
    listed: &CheckListResp,
    selected: &[CheckOut],
    (id, dir): (&str, &Path),
) -> CheckRunResp {
    let file = listed.file.clone().unwrap_or_default();
    let mut resp = CheckRunResp::new(
        subject.vouched,
        id,
        subject.stage,
        &file,
        utf8_path::text(dir),
    );
    resp.workspace.clone_from(&subject.workspace);
    resp.changeset.clone_from(&subject.changeset);
    resp.tree.clone_from(&subject.tree);
    resp.version = listed.version;
    let shadow = subject.shadow.as_ref();
    resp.shadow = shadow.is_some();
    resp.plan_error = shadow.and_then(|shadow| shadow.error.clone());
    resp.checks = (selected.iter())
        .map(|c| {
            let out = CheckRunOut::new(
                &c.name,
                CheckOutcome::NotRun,
                &c.definition_digest,
                c.timeout_s,
            );
            planned(out, shadow)
        })
        .collect();
    resp
}

/// What a shadow run does before its first check: the warning that its plan could not be made,
/// on stderr, once, and the changed paths the plan knows written to `changed` in the run's `dir`,
/// sorted, one a line, which each check's `SWARMOPS_CHECK_CHANGED` names. A file that cannot be
/// written is left out, and the variable stays empty: a diagnostic, as the run lines.
fn start_shadow(shadow: &Shadow, dir: &Path) {
    if let Some(error) = &shadow.error {
        let _ = writeln!(io::stderr(), "warning: shadow plan: {}", error.message);
    }
    let Some(paths) = &shadow.changed.paths else {
        return;
    };
    let mut text = String::new();
    for path in paths {
        text.push_str(path);
        text.push('\n');
    }
    let _ = std::fs::write(dir.join(CHANGED_FILE), text);
}

/// The totals of the run `resp`, whose checks have all been reached or left: whether a stop cut
/// it short, its duration since `started`, the findings its `budget` left out, and the checks
/// that did not pass.
fn conclude(resp: &mut CheckRunResp, started: Instant, budget: &Budget) {
    for check in &resp.checks {
        let plan = check.plan.map(CheckPlanState::as_str);
        let not_started = check.not_started.map(CheckNotStarted::as_str);
        if selection::would_skip(plan) {
            resp.would_skip.push(check.name.clone());
        }
        if selection::is_miss(plan, check.outcome, not_started) {
            resp.misses.push(check.name.clone());
        }
    }
    resp.cancelled = (resp.checks.iter())
        .any(|c| matches!(c.outcome, CheckOutcome::Cancelled | CheckOutcome::NotRun));
    resp.duration_ms = millis(started.elapsed());
    resp.findings_omitted = budget.omitted();
    resp.failed = (resp.checks.iter())
        .filter(|c| c.outcome != CheckOutcome::Passed)
        .map(|c| c.name.clone())
        .collect();
}

/// A check reached by its run: its group taken (the guard lets it go), the check run, and what
/// the intake of its reports needs.
struct Reached {
    /// The lock of its group, if it names one and holds it.
    guard: Option<Guard>,
    /// The check as it ran.
    ran: Ran,
    /// The directory it ran in.
    cwd: PathBuf,
    /// Its declared reports as they were before it started.
    before: intake::Before,
}

/// Reaches `check` of the run whose id and directory are `at`: its group, if it names one and its
/// directory is one (else it does not start, and waits for nothing), taken before its reports are
/// looked at and held until the guard is dropped; then the check run, or not started because
/// its group stayed held. None when a stop came while it waited.
fn reach(
    subject: &Subject,
    (id, dir): (&str, &Path),
    check: &CheckOut,
    (inherited, legacy): (&[(String, OsString)], bool),
    opts: &RunOpts<'_>,
) -> Option<Reached> {
    let cwd = cwd_of(subject, check);
    let (guard, taken, refused) = match wait_for_group(check, &cwd, opts) {
        Waited::Held(guard, taken) => (Some(guard), Some(taken), None),
        Waited::Free(taken) => (None, taken, None),
        Waited::Refused(taken, message) => (None, Some(taken), Some(message)),
        Waited::Stopped => return None,
    };
    let before = intake::Before::look(&cwd, &check.reports);
    let ran = match refused {
        Some(message) => group_not_started(check, taken.as_ref(), message),
        None => run_one(
            subject,
            id,
            dir,
            check,
            (inherited, taken.as_ref(), guard.as_ref()),
            legacy,
            opts,
        ),
    };
    Some(Reached {
        guard,
        ran,
        cwd,
        before,
    })
}

/// The group a check names, as the run waited for it.
struct GroupTaken {
    /// The group's name.
    name: String,
    /// The milliseconds waited for it: a whole number of pauses.
    wait_ms: u64,
}

/// How a check's wait for its group ended.
enum Waited {
    /// The group is held; the guard lets it go.
    Held(Guard, GroupTaken),
    /// No lock is held and none is needed: the check names no group (none), or its directory is
    /// missing, so that it does not start and waits for nothing.
    Free(Option<GroupTaken>),
    /// The check cannot start: its wait ran out, or its lock could not be opened or tried. The
    /// message says why, in one line.
    Refused(GroupTaken, String),
    /// A stop came while the wait went on: no check starts any more.
    Stopped,
}

/// Takes the group `check` names, if it names one and its directory `cwd` is a directory: the
/// lock's file opened afresh, then waited for as [`group::acquire`] says.
fn wait_for_group(check: &CheckOut, cwd: &Path, opts: &RunOpts<'_>) -> Waited {
    let Some(named) = &check.group else {
        return Waited::Free(None);
    };
    let mut group = GroupTaken {
        name: named.name.clone(),
        wait_ms: 0,
    };
    if !std::fs::metadata(cwd).is_ok_and(|meta| meta.is_dir()) {
        return Waited::Free(Some(group));
    }
    let file = match opts.group_locks.as_deref() {
        Some(dir) => group::open(dir, &named.name),
        None => Err(error::error(
            ErrorCode::InvalidArg,
            "no directory for the group locks",
        )),
    };
    let file = match file {
        Ok(file) => file,
        Err(e) => return Waited::Refused(group, error::one_line(e.message)),
    };
    match group::acquire(file, named.wait_s, opts.stop, opts.pause) {
        Taken::Held(guard, pauses) => {
            let poll = super::GROUP_LOCK_POLL.as_millis();
            group.wait_ms = millis_of(u128::from(pauses).saturating_mul(poll));
            Waited::Held(guard, group)
        }
        Taken::TimedOut => {
            group.wait_ms = named.wait_s.saturating_mul(1_000);
            let why = format!(
                "the group {} stayed held for {} s",
                named.name, named.wait_s
            );
            Waited::Refused(group, why)
        }
        Taken::Stopped => Waited::Stopped,
        Taken::Failed(e) => {
            let why = format!("the group {} cannot be locked: {}", named.name, e.kind());
            Waited::Refused(group, why)
        }
    }
}

/// `millis` as a `u64`, the most it holds if it is more.
fn millis_of(millis: u128) -> u64 {
    u64::try_from(millis).unwrap_or(u64::MAX)
}

/// The result of `check` as it begins: `not_started`, with the group it names and the time it
/// waited for it, if it names one.
fn not_started_out(check: &CheckOut, group: Option<&GroupTaken>) -> CheckRunOut {
    let mut out = CheckRunOut::new(
        &check.name,
        CheckOutcome::NotStarted,
        &check.definition_digest,
        check.timeout_s,
    );
    if let Some(group) = group {
        out.group = Some(group.name.clone());
        out.group_wait_ms = Some(group.wait_ms);
    }
    out
}

/// The result of `check`, which did not start because its group could not be taken, `message`
/// saying why: no process and no log.
fn group_not_started(check: &CheckOut, group: Option<&GroupTaken>, message: String) -> Ran {
    let (at_ms, started) = (now_ms(), Instant::now());
    let mut out = not_started_out(check, group);
    out.not_started = Some(CheckNotStarted::Group);
    out.message = Some(message);
    Ran {
        out,
        at_ms,
        started,
        peak_rss_kib: None,
    }
}

/// One check as [`run_one`] ran it: its result, and what its run line holds beside it.
struct Ran {
    /// The check's result.
    out: CheckRunOut,
    /// When it started, or was tried: Unix milliseconds, its log's `started_at_ms`.
    at_ms: u64,
    /// The same moment on the monotonic clock.
    started: Instant,
    /// The peak of its group's sampled resident memory, in KiB.
    peak_rss_kib: Option<u64>,
}

/// Runs `check` of run `id`, its log and own directory in the run's `dir`, with what it
/// `inherited` of the caller's environment (or the whole of it, for the `legacy` check), its
/// group's memory sampled. `held` is what the check's wait for its group made: its environment,
/// the group it names and the lock held, whose descriptor the check's processes inherit.
///
/// A log that cannot be written is the check's outcome, never the run's error: before the
/// program starts, `not_started: log`; once it ran, `failed`, its exit code and tails kept, the
/// reason in `message`. The run goes on with the next check, as after any outcome.
fn run_one(
    subject: &Subject,
    id: &str,
    dir: &Path,
    check: &CheckOut,
    held: (&[(String, OsString)], Option<&GroupTaken>, Option<&Guard>),
    legacy: bool,
    opts: &RunOpts<'_>,
) -> Ran {
    let (inherited, group, guard) = held;
    // 1. Its start, on both clocks; its log, started; its own directory and its environment.
    let (at_ms, started) = (now_ms(), Instant::now());
    let ran = |out: CheckRunOut, peak_rss_kib: Option<u64>| Ran {
        out,
        at_ms,
        started,
        peak_rss_kib,
    };
    let mut out = not_started_out(check, group);
    let log_path = dir.join("logs").join(format!("{}.log", check.name));
    out.log = Some(log_path.display().to_string());
    let own = dir.join("checks").join(&check.name);
    let log = match start_log(subject, id, check, (&log_path, at_ms, group), &own) {
        Ok(log) => log,
        Err((path, e)) => {
            out.not_started = Some(CheckNotStarted::Log);
            out.message = Some(unwritten(&path, &e));
            return ran(out, None);
        }
    };
    let changed = (subject.shadow.as_ref())
        .map(|_| dir.join(CHANGED_FILE))
        .filter(|path| path.is_file());
    let pinned = Pinned::new(
        &check.name,
        subject.stage.as_str(),
        subject.tree.as_deref(),
        id,
        &own,
        (subject.workspace.as_deref(), changed.as_deref()),
    );

    // 2. Its directory, which must be one.
    let cwd = cwd_of(subject, check);
    if !std::fs::metadata(&cwd).is_ok_and(|meta| meta.is_dir()) {
        out.not_started = Some(CheckNotStarted::Dir);
        out.message = Some(format!(
            "the check's directory {} is not a directory here",
            check.dir
        ));
        let _ = log.finish(End::new(CheckOutcome::NotStarted));
        return ran(out, None);
    }

    // 3. The process runner, its output into the log, its group's memory sampled.
    let only = env::only(inherited, &pinned);
    let pairs = pinned.pairs();
    let mut spec = Spec::new(Duration::from_secs(check.timeout_s));
    spec.env = if legacy {
        Env::Inherit(&pairs)
    } else {
        Env::Only(&only)
    };
    spec.stop = opts.stop;
    spec.measure = Measure::GroupRss;
    spec.inherit = guard.map(Guard::file);
    let (done, log, failed) = Slot::run(&check.argv, &cwd, &spec, log, &log_path);

    // 4. Its outcome, and the log's end. The output is the slot's, whose writes never fail:
    //    the runner refuses a program that did not start, or fails waiting for one (`failed`).
    let done = match done {
        Ok(done) => done,
        Err(e) => {
            let program = e.details.contains_key("program");
            let outcome = if program {
                out.not_started = Some(CheckNotStarted::Program);
                CheckOutcome::NotStarted
            } else {
                out.outcome = CheckOutcome::Failed;
                CheckOutcome::Failed
            };
            out.message = Some(error::one_line(e.message));
            if let Some(log) = log {
                let _ = log.finish(End::new(outcome));
            }
            return ran(out, None);
        }
    };
    let outcome = match (done.stopped, done.timed_out, done.exit_code) {
        (true, _, _) => CheckOutcome::Cancelled,
        (_, true, _) => CheckOutcome::TimedOut,
        (_, _, Some(0)) => CheckOutcome::Passed,
        _ => CheckOutcome::Failed,
    };
    let mut end = End::new(outcome);
    end.exit_code = done.exit_code;
    end.signal = done.signal;
    out.outcome = outcome;
    out.exit_code = done.exit_code;
    out.signal = done.signal;
    match finish(log, failed, end) {
        Ok(summary) => {
            out.duration_ms = summary.duration_ms;
            out.sections = summary.sections;
            out.dropped_bytes = summary.dropped_bytes;
        }
        // 5. A log that could not be written whole: the check fails, whatever it did.
        Err(e) => {
            out.outcome = CheckOutcome::Failed;
            out.message = Some(unwritten(&log_path, &e));
        }
    }
    if out.outcome != CheckOutcome::Passed {
        out.stdout_tail = Some(done.stdout_tail);
        out.stderr_tail = Some(done.stderr_tail);
    }
    ran(out, done.peak_rss_kib)
}

/// The directory `check` runs in: its `dir` below `subject`'s root.
fn cwd_of(subject: &Subject, check: &CheckOut) -> PathBuf {
    if check.dir == super::ROOT_DIR {
        subject.root.clone()
    } else {
        subject.root.join(&check.dir)
    }
}

/// Takes in the findings of `out`, the result of `check` of the run in `dir` that has ended and
/// whose process group is gone, through the run's `budget`: its report file, then the reports it
/// declares below the directory it ran in, as they were `before` it started. For `passed`,
/// `failed` and `timed_out`; not for a check a stop cut short, whose reports are partial, nor
/// one that never ran.
fn take_findings(
    out: &mut CheckRunOut,
    dir: &Path,
    check: &CheckOut,
    (cwd, before): (&Path, &intake::Before),
    budget: &mut Budget,
) {
    let ended = [
        CheckOutcome::Passed,
        CheckOutcome::Failed,
        CheckOutcome::TimedOut,
    ];
    if !ended.contains(&out.outcome) {
        return;
    }
    let report = dir.join("checks").join(&out.name).join(REPORT_FILE);
    let mut taken = intake::take_in(&report, budget);
    intake::take_declared(&mut taken, cwd, &check.dir, &check.reports, before, budget);
    out.findings = taken.findings;
    out.findings_total = taken.total;
    out.reports = taken.reports;
}

/// The log at `path` of `check` of run `id` on `subject`, its `start` line written as of
/// `at_ms`, and the check's own directory `own` with its `artifacts`; else the path that could
/// not be written, and why.
fn start_log(
    subject: &Subject,
    id: &str,
    check: &CheckOut,
    (path, at_ms, group): (&Path, u64, Option<&GroupTaken>),
    own: &Path,
) -> Result<LineLog<File>, (PathBuf, io::Error)> {
    let mut start = Start::new(&check.name, id, subject.stage.as_str());
    if let Some(group) = group {
        start.group = Some(group.name.clone());
        start.group_wait_ms = Some(group.wait_ms);
    }
    start.tree.clone_from(&subject.tree);
    start.argv.clone_from(&check.argv);
    start.dir.clone_from(&check.dir);
    start.timeout_s = check.timeout_s;
    let log = (File::create(path))
        .and_then(|file| LineLog::start(file, &start, at_ms))
        .map_err(|e| (path.to_owned(), e))?;
    let artifacts = own.join("artifacts");
    private_dirs(&artifacts).map_err(|e| (artifacts, e))?;
    Ok(log)
}

/// Ends `log` as `end`, unless a write to it `failed` during the run: what it says, or the first
/// write that failed.
fn finish(
    log: Option<LineLog<File>>,
    failed: Option<io::Error>,
    end: End,
) -> io::Result<super::log::Summary> {
    match (log, failed) {
        (_, Some(e)) => Err(e),
        (Some(log), None) => log.finish(end).map(|(_, summary)| summary),
        (None, None) => Err(io::Error::other("the log went missing during the run")),
    }
}

/// The log a check's run writes into, which the caller takes back once the run is over, and the
/// first write to it that failed. A write never fails to the runner: once one has, the rest of
/// the output goes only to the tails, and the check keeps running to its end.
struct Slot {
    /// The log; none once taken back.
    log: Option<LineLog<File>>,
    /// The first write that failed.
    failed: Option<io::Error>,
}

impl Slot {
    /// Runs `argv` in `cwd` as `spec` says, its output into `log` at `path`: what the runner
    /// says, the log back, and the first write to it that failed.
    fn run(
        argv: &[String],
        cwd: &Path,
        spec: &Spec<'_>,
        log: LineLog<File>,
        path: &Path,
    ) -> (
        Result<run::Run, OpError>,
        Option<LineLog<File>>,
        Option<io::Error>,
    ) {
        let slot = Arc::new(Mutex::new(Slot {
            log: Some(log),
            failed: None,
        }));
        let output: Arc<Mutex<dyn Output>> = slot.clone();
        let ran = run::run_with(argv, cwd, spec, &output, path);
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        (ran, slot.log.take(), slot.failed.take())
    }
}

impl Output for Slot {
    fn write(&mut self, stream: Stream, bytes: &[u8]) -> io::Result<()> {
        if self.failed.is_some() {
            return Ok(());
        }
        if let Some(log) = &mut self.log
            && let Err(e) = log.write(stream, bytes)
        {
            self.failed = Some(e);
        }
        Ok(())
    }
}

/// Why a check's log at `path` could not be written: `e`, in one line.
fn unwritten(path: &Path, e: &io::Error) -> String {
    error::one_line(format!(
        "its log could not be written: {path}: {e}",
        path = path.display()
    ))
}

/// `e`, an `E_IO` writing the record of the run `resp`, with the run in `details.run` and a hint:
/// the checks' outcomes are not lost with the record.
fn record_failed(mut e: OpError, resp: &CheckRunResp) -> OpError {
    let run = serde_json::to_value(resp).unwrap_or(Value::Null);
    e.details.insert("run".to_owned(), run);
    e.with_hint(format!(
        "the run's directory {} could not be written: make room there (or set \
         {CHECK_RUNS_DIR_ENV} elsewhere, for --dir), then run the checks again",
        resp.dir
    ))
}

/// `E_CHECK_FAILED` for the run `resp`: one line naming each check that did not pass, its
/// details the whole result, its hint `check log` for the first, or `check log --failed` when
/// two or more have a log to read, in the run's form `at`.
fn failed(resp: &CheckRunResp, at: &str) -> OpError {
    // 1. One line.
    let not_passed: Vec<&CheckRunOut> = (resp.checks.iter())
        .filter(|c| c.outcome != CheckOutcome::Passed)
        .collect();
    let message = if resp.cancelled {
        let cancelled: Vec<&str> = (not_passed.iter())
            .filter(|c| c.outcome == CheckOutcome::Cancelled)
            .map(|c| c.name.as_str())
            .collect();
        let not_run = not_passed
            .iter()
            .filter(|c| c.outcome == CheckOutcome::NotRun)
            .count();
        let mut parts = Vec::new();
        if !cancelled.is_empty() {
            parts.push(format!("{} cancelled", cancelled.join(", ")));
        }
        parts.push(format!("{not_run} not run"));
        format!("the run was stopped: {}", parts.join(", "))
    } else {
        let each: Vec<String> = not_passed.iter().map(|c| why(c)).collect();
        format!(
            "{} of {} checks did not pass: {}",
            not_passed.len(),
            resp.checks.len(),
            each.join(", ")
        )
    };

    // 2. The details: the run; the hint: the first check's findings, if it has any, and its
    //    log, or the logs of all that did not pass when they are two or more.
    let mut error = error::error(ErrorCode::CheckFailed, error::one_line(message));
    let run = serde_json::to_value(resp).unwrap_or(Value::Null);
    error.details.insert("run".to_owned(), run);
    let mut logged = (resp.checks.iter().enumerate())
        .filter(|(_, c)| c.outcome != CheckOutcome::Passed && c.log.is_some());
    let (first, several) = (logged.next(), logged.next().is_some());
    let together = format!("swarmops check log --failed {at} --run {}", resp.run);
    match first {
        Some((i, check)) if several && !check.findings.is_empty() => error.with_hint(format!(
            "read its findings in details.run.checks[{i}].findings, then the logs: {together}"
        )),
        Some(_) if several => error.with_hint(format!("read their logs: {together}")),
        Some((i, check)) if !check.findings.is_empty() => error.with_hint(format!(
            "read its findings in details.run.checks[{i}].findings, then its log: swarmops \
             check log {} {at} --run {}",
            check.name, resp.run
        )),
        Some((_, check)) => error.with_hint(format!(
            "read its log: swarmops check log {} {at} --run {}",
            check.name, resp.run
        )),
        None => error.with_hint("run the checks again: none of them started"),
    }
}

/// Why `check` did not pass, in a few words, with the count of its findings when it has any.
fn why(check: &CheckRunOut) -> String {
    let name = &check.name;
    let found = match check.findings_total {
        0 => String::new(),
        1 => ", 1 finding".to_owned(),
        n => format!(", {n} findings"),
    };
    match (check.outcome, check.exit_code, check.signal) {
        (CheckOutcome::Failed, _, _) if let Some(message) = &check.message => {
            format!("{name} failed ({message}{found})")
        }
        (CheckOutcome::Failed, Some(code), _) => format!("{name} failed (exit {code}{found})"),
        (CheckOutcome::Failed, _, Some(signal)) => {
            format!("{name} failed (signal {signal}{found})")
        }
        (CheckOutcome::TimedOut, _, _) => {
            format!("{name} timed out ({} s{found})", check.timeout_s)
        }
        (CheckOutcome::NotStarted, _, _) => format!("{name} did not start"),
        (CheckOutcome::Skipped, _, _) => match &check.need {
            Some(need) => format!("{name} skipped (need {need})"),
            None => format!("{name} skipped"),
        },
        (outcome, _, _) => format!("{name} {}", outcome.as_str().replace('_', " ")),
    }
}

/// Replaces `run.json` of the run in `dir` with `resp` in `state`: written beside it, then
/// renamed over it. Not synced: a diagnostic.
fn write_record(dir: &Path, state: &str, resp: &CheckRunResp) -> Result<(), OpError> {
    let record = json!({"format": RUN_FILE_FORMAT, "state": state, "result": resp});
    let path = dir.join(RUN_FILE);
    let next = dir.join(format!("{RUN_FILE}.next"));
    let mut text = serde_json::to_vec_pretty(&record).unwrap_or_default();
    text.push(b'\n');
    let written = File::create(&next).and_then(|mut file| file.write_all(&text));
    written.map_err(|e| io_failed(&next, &e))?;
    std::fs::rename(&next, &path).map_err(|e| io_failed(&path, &e))
}

/// Removes the runs in `runs` past the newest [`KEPT_CHECK_RUNS`], counting `current`, which
/// stays; a run whose lock is held stays too. A removal that fails is passed over.
fn prune(runs: &Path, current: &str) {
    let Ok(entries) = utf8_path::read_dir(runs) else {
        return;
    };
    let mut names: Vec<String> = (entries.flatten())
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.file_name().to_owned())
        .filter(|name| name != current && uuid::Uuid::try_parse(name).is_ok())
        .collect();
    names.sort();
    let keep = KEPT_CHECK_RUNS.saturating_sub(1);
    let gone = names.len().saturating_sub(keep);
    for name in &names[..gone] {
        let dir = runs.join(name);
        if held(&dir.join(RUN_LOCK)) {
            continue;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Removes the key directories of `root`, but `current`, whose `dir` file names a directory that
/// is not there any more and none of whose runs may hold its lock ([`held`]). One whose `dir`
/// file does not read, or whose directory cannot be looked at, stays; a removal that fails is
/// passed over.
fn forget_gone(root: &Path, current: &Path) {
    let Ok(entries) = utf8_path::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        // 1. Another key directory, naming a directory that is gone.
        let key = entry.path();
        if key == current || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(named) = std::fs::read_to_string(key.join(DIR_FILE)) else {
            continue;
        };
        let named = named.strip_suffix('\n').unwrap_or(&named);
        let gone =
            std::fs::symlink_metadata(named).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
        if named.is_empty() || !gone {
            continue;
        }

        // 2. None of its runs running: it goes.
        let Ok(runs) = utf8_path::read_dir(key) else {
            continue;
        };
        let running = (runs.flatten())
            .filter(|run| run.file_type().is_ok_and(|t| t.is_dir()))
            .any(|run| held(&run.path().join(RUN_LOCK)));
        if !running {
            let _ = std::fs::remove_dir_all(key);
        }
    }
}

/// Whether the lock on `path` may be held by a running run: false only when it is not there or
/// is taken and let go at once. It is opened to read, which a lock needs no more than (the
/// file may be another account's, or read-only); a lock that cannot be opened or tried is
/// taken as held, so that a follower keeps following and the run is never pruned.
pub(crate) fn held(path: &Path) -> bool {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock | TryLockError::Error(_)) => true,
    }
}

/// `dir`, canonical: links resolved, absolute.
fn canonical(dir: &Path) -> Result<PathBuf, OpError> {
    let real = std::fs::canonicalize(dir).map_err(|e| io_failed(dir, &e))?;
    utf8_path::from_path_buf(real).map_err(|path| {
        invalid(
            format!("the directory {} is not UTF-8", path.display()),
            "dir",
        )
    })
}

/// Makes `dir` and its parents ([`private_dirs`]), or `E_IO`.
fn make_dir(dir: &Path) -> Result<(), OpError> {
    private_dirs(dir).map_err(|e| io_failed(dir, &e))
}

/// Makes `dir` and its parents, each made here readable by its owner alone ([`RUNS_DIR_MODE`]):
/// a check's log can hold whatever it printed, secrets among them.
fn private_dirs(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    (std::fs::DirBuilder::new()
        .recursive(true)
        .mode(RUNS_DIR_MODE))
    .create(dir)
}

/// `E_INVALID_ARG` saying `what`, with `details.reason`.
fn invalid(what: String, reason: &str) -> OpError {
    let mut error = error::error(ErrorCode::InvalidArg, error::one_line(what));
    error.details.insert("reason".to_owned(), reason.into());
    error
}

/// `list_dir`'s refusal of a `--dir` that names no directory, with `check run`'s hint.
fn rehint_dir(e: OpError) -> OpError {
    if e.details.get("reason").and_then(Value::as_str) == Some("dir") {
        return e.with_hint("name the directory whose checks to run: --dir .");
    }
    e
}

/// `E_IO` for `path`, which failed with `e`.
fn io_failed(path: &Path, e: &io::Error) -> OpError {
    let mut error = error::error(
        ErrorCode::Io,
        error::one_line(format!("{path}: {}", e.kind(), path = path.display())),
    );
    error
        .details
        .insert("path".to_owned(), utf8_path::text(path).into());
    error
}

/// The wall clock, in Unix milliseconds.
fn now_ms() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    millis(since)
}

/// `elapsed` in whole milliseconds.
fn millis(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
