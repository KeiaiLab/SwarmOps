//! The `check` commands (M30, M31): a tree's checks, and a run of one stage of them.
//!
//! `check list` reads a tree of the store at a changeset through `dyn StoreOps`, as
//! `swarmops mcp`'s `check_list` does; `check list --dir` reads the files below a directory of
//! the caller's host and opens no store, so `--repo`, `SWARMOPS_REPO` and `--as` are read and not
//! used, and its envelope has no `meta.repo`.
//!
//! `check run` runs one stage's checks: of the workspace `--ws`, `--ws-path` or the working
//! directory names, through the `ws` commands' own store opening, or of a directory with
//! `--dir`, which opens no store. Before the first check starts it makes SIGINT, SIGTERM and
//! SIGHUP set one flag, and nothing else: each check runs in a process group of its own, which
//! the terminal's signal never reaches, so the runner kills the running check's group when the
//! flag is set and the run ends with its outcomes (`cancelled`, then `not_run`; a check whose
//! need did not pass is `skipped`, which no signal causes).
//!
//! ```text
//! so check plan HEAD [--base --target --key] ─▶ check::plan::plan (the store, through StoreOps)
//! so check plan [--ws N | --ws-path DIR]     ─▶ ws::on_named ─▶ check::plan::plan_ws
//! so check plan --dir DIR [--changed PATH…] [--changed-from FILE [--nul]]
//!                                            ─▶ check::plan::plan_dir (no store opened);
//!                          the list in FILE (`-` is stdin, read here, bounded) is read by
//!                          check::plan::Changed::from_parts
//! so check run [NAME…] --dir DIR ─▶ check::run::run_dir(DIR, stage, names, opts)
//! so check run [NAME…] [--ws N]  ─▶ ws::on_named ─▶ check::run::run_ws(&WsCtx, req, opts)
//!                          opts: --pass names, the stop flag, the environment, the runs root,
//!                                the directory named for the run lines (context::run_lines_dir)
//! so check runs --dir DIR | [--ws N] | --run-lines DIR ─▶ check::runs::runs_dir | runs_at
//!                          (no store opened): a page of the run lines, filtered, newest first
//! so check log CHECK --dir DIR | [--ws N] ─▶ the runs found (no store opened)
//!                                         ─▶ check::follow::Follower: its last lines, and
//!                                            with --follow one envelope a line as they come
//! so check log --failed …                 ─▶ check::follow::failed_logs: the logs of the run's
//!                                            checks that did not pass, in one envelope
//! so check log … --run R --run-lines DIR  ─▶ check::follow::run_through_lines: the runs found
//!                                            by the run's line, in place of --dir or --ws
//! so check record REV|--tree T CHECK …    ─▶ the identity, --state's word, the --report file
//!                                            (measured, then check::record::parse_report)
//!                                            ─▶ StoreOps::check_record ─▶ queue status's nudge:
//!                                            a detached runner for each target with work
//! so check status [REV] [--tree --git-commit --stage --target --check] ─▶ StoreOps::check_status
//! so check wait [REV] [… as status] [--timeout --stall] ─▶ check::wait::wait(RealClock), a look
//!                          at StoreOps::check_status every 2 s until the roll-up is final
//! ```
//!
//! `check log --follow` prints more than one envelope: the first with the last `--tail` lines,
//! then one for each look that found whole lines, flushed at once as `derive --follow` writes its
//! envelopes, the last the one that holds the log's end, exit 0. With `--human` it prints the
//! lines as the log holds them, control characters escaped, and nothing else; of several failed
//! checks' logs, a line `==> NAME <==` before each.

use std::collections::BTreeMap;
use std::io::{self, Read as _, Write as _};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;
use swarmops_api::{
    CheckLintReq, CheckListReq, CheckLogLineOut, CheckLogResp, CheckLogStream, CheckPlanReq,
    CheckRecordReq, CheckRecordResp, CheckRecordState, CheckReportBlob, CheckRunReq, CheckRunsReq,
    CheckRunsResp, CheckStatusReq, CheckWaitReq, ErrorCode, Identity, OpError, Rev, StoreOps,
};
use swarmops_ops::check::MAX_CHECK_REPORT_BLOB_BYTES;
use swarmops_ops::check::follow::{self, Follower};
use swarmops_ops::check::lines as check_lines;
use swarmops_ops::check::plan::{self, Changed, ChangedFile};
use swarmops_ops::check::record::parse_report;
use swarmops_ops::check::run::{self as check_run, RunOpts, WS_RUNS_DIR};
use swarmops_ops::check::runs;
use swarmops_ops::check::wait::{self as check_wait, RealClock};
use swarmops_ws::RealFs;
use swarmops_ws::registry::Registry;
use swarmops_ws::workspace::{self, Locate};

use super::{Ctx, run as commands_run, ws};
use crate::cli::{
    ChangedArgs, CheckCommand, OutcomeArg, PlanArgs, RunsArgs, SelectionArg, StageArg, WsAt,
};
use crate::context;
use crate::output::{self, Format, Printed};

/// Runs `check`'s `command`, which names operation `op`.
pub(super) fn run(ctx: &Ctx<'_>, op: &'static str, command: CheckCommand) -> Printed {
    match command {
        CheckCommand::List {
            dir: Some(dir),
            stage,
            ..
        } => {
            let no_store = (None, BTreeMap::new(), None);
            let stage = stage.map(StageArg::stage);
            ctx.finish(op, no_store, swarmops_ops::check::list_dir(&dir, stage))
        }
        CheckCommand::List {
            rev,
            dir: None,
            stage,
        } => ctx.on_store(
            op,
            || {
                let mut req = rev.map_or_else(CheckListReq::default, |rev| {
                    CheckListReq::new(Rev::from(rev))
                });
                req.stage = stage.map(StageArg::stage);
                Ok(req)
            },
            |ops, req| swarmops_ops::check::list(ops, req),
        ),
        CheckCommand::Lint { dir: Some(dir), .. } => {
            let no_store = (None, BTreeMap::new(), None);
            ctx.finish(op, no_store, swarmops_ops::check::lint::lint_dir(&dir))
        }
        CheckCommand::Lint { rev, dir: None } => ctx.on_store(
            op,
            || {
                Ok(rev.map_or_else(CheckLintReq::default, |rev| {
                    CheckLintReq::new(Rev::from(rev))
                }))
            },
            |ops, req| swarmops_ops::check::lint::lint(ops, req),
        ),
        plan @ CheckCommand::Plan(_) => plan_checks(ctx, op, plan),
        run @ CheckCommand::Run { .. } => run_checks(ctx, op, run),
        runs @ CheckCommand::Runs(_) => list_runs(ctx, op, runs),
        log @ CheckCommand::Log { .. } => read_log(ctx, op, log),
        record @ CheckCommand::Record { .. } => record_check(ctx, op, record),
        CheckCommand::Status {
            rev,
            tree,
            git_commit,
            stage,
            target,
            checks,
        } => ctx.on_store(
            op,
            || {
                let mut req = CheckStatusReq::new();
                req.rev = rev.map(Rev::from);
                req.tree = tree;
                req.git_commit = git_commit;
                req.stage = stage.map(StageArg::stage);
                req.target = target;
                req.checks = checks;
                Ok(req)
            },
            |ops, req| ops.check_status(req),
        ),
        CheckCommand::Wait {
            rev,
            tree,
            git_commit,
            stage,
            target,
            checks,
            timeout,
            stall,
        } => ctx.on_store(
            op,
            || {
                let mut req = CheckWaitReq::new();
                req.rev = rev.map(Rev::from);
                req.tree = tree;
                req.git_commit = git_commit;
                req.stage = stage.map(StageArg::stage);
                req.target = target;
                req.checks = checks;
                req.timeout_s = timeout;
                req.stall_s = stall;
                Ok(req)
            },
            |ops, req| check_wait::wait(ops, req, &RealClock::new()),
        ),
    }
}

/// `check record`, which names operation `op`: the identity, the arguments and the report file
/// read here, then `check_record` on the store.
fn record_check(ctx: &Ctx<'_>, op: &'static str, command: CheckCommand) -> Printed {
    let CheckCommand::Record {
        targets,
        tree,
        state: word,
        summary,
        stage,
        report,
        expect_key,
        completed_at,
    } = command
    else {
        unreachable!("record_check runs check record only");
    };
    let agent = ctx.global.agent.as_deref();
    let envelope = ctx.envelope_at_root(
        op,
        || {
            // 1. Who records, then REV and CHECK, or CHECK alone with --tree.
            let who = context::mutator(agent, ctx.env)?;
            let (rev, check) = match (tree.is_some(), targets.as_slice()) {
                (false, [rev, check]) => (Some(Rev::from(rev.clone())), check.clone()),
                (true, [check]) => (None, check.clone()),
                _ => {
                    return Err(invalid_arg(
                        "target",
                        "give REV CHECK, or --tree TREE CHECK".to_owned(),
                    ));
                }
            };

            // 2. The state's word, then the request; the report file read last.
            let parsed = CheckRecordState::parse(&word).ok_or_else(|| {
                invalid_arg(
                    "state",
                    format!(
                        "--state {word:?} is none of pending, passed, failed, timed_out, \
                         cancelled, error, neutral"
                    ),
                )
            })?;
            let mut req = CheckRecordReq::new(Rev::from(String::new()), check, parsed, summary);
            req.rev = rev;
            req.tree = tree;
            req.stage = stage;
            req.expect_key = expect_key;
            req.completed_at = completed_at.unwrap_or(0);
            req.report = report.as_deref().map(read_report).transpose()?;
            Ok((who, req))
        },
        |ops, root, (who, req)| record(&ops, root, &who, req),
    );
    output::render(&envelope, ctx.format)
}

/// `check_record` as `who` on the store at `root`, then the queue's runner started for each
/// target the store's rules mark that has open entries and no runner
/// ([`super::queue::nudge_marked`]): a result recorded for an attempt's tree can land its entry
/// with no other call. An unmarked target's runner, which runs checks, is not started. The
/// runner is a detached process, so nothing here waits on it or holds a lock while it works,
/// and its start is best effort: the answer is the record's, whatever the start came to.
pub(crate) fn record(
    ops: &dyn StoreOps,
    root: &Utf8Path,
    who: &Identity,
    req: CheckRecordReq,
) -> Result<CheckRecordResp, OpError> {
    let done = ops.check_record(who, req)?;
    super::queue::nudge_marked(ops, root);
    Ok(done)
}

/// The report file at `path`, as `check record --report` takes it: measured before it is read
/// (at most [`MAX_CHECK_REPORT_BLOB_BYTES`]), then read as a version 1 report.
/// `E_INVALID_ARG`, `report`, for a file that is none.
fn read_report(path: &Utf8Path) -> Result<CheckReportBlob, OpError> {
    let failed = |e: &io::Error| invalid_arg("report", format!("--report {path:?}: {e}"));
    let len = std::fs::metadata(path).map_err(|e| failed(&e))?.len();
    if len > MAX_CHECK_REPORT_BLOB_BYTES {
        return Err(invalid_arg(
            "report",
            format!("--report {path:?} holds {len} bytes: at most {MAX_CHECK_REPORT_BLOB_BYTES}"),
        ));
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(|e| failed(&e))?;
    file.take(MAX_CHECK_REPORT_BLOB_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| failed(&e))?;
    parse_report(&bytes)
}

/// `E_INVALID_ARG` with `details.reason` `reason`.
fn invalid_arg(reason: &str, message: String) -> OpError {
    let mut err = OpError::new(ErrorCode::InvalidArg, message);
    err.details.insert("reason".to_owned(), reason.into());
    err
}

/// `check plan`, which names operation `op`: the plan of a change in the store, of a workspace
/// through the `ws` commands' store opening, or of a directory, with no store.
fn plan_checks(ctx: &Ctx<'_>, op: &'static str, command: CheckCommand) -> Printed {
    let CheckCommand::Plan(args) = command else {
        unreachable!("run passes check plan its own command alone");
    };
    let PlanArgs {
        head,
        at,
        dir,
        base,
        target,
        key,
        stage,
        checks,
        changed,
    } = *args;
    let stage = stage.map(StageArg::stage);
    if dir.is_none() && changed.given() {
        let what = "--changed, --changed-from and --nul name the changed paths of a directory: \
                    give --dir";
        let mut error = OpError::new(ErrorCode::InvalidArg, what);
        error
            .details
            .insert("reason".to_owned(), Value::from("dir"));
        return ctx.finish(op, ctx.used.meta(), Err::<(), _>(error));
    }

    // 1. A directory: no store, and the changed paths from the caller.
    if let Some(dir) = dir {
        let planned =
            changed_of(&changed).and_then(|changed| plan::plan_dir(&dir, &changed, stage, &checks));
        return ctx.finish(op, (None, BTreeMap::new(), None), planned);
    }

    // 2. A change in the store, by its head.
    if let Some(head) = head {
        return ctx.on_store(
            op,
            || {
                let mut req = CheckPlanReq::new(Rev::from(head));
                req.base = base.map(Rev::from);
                if let Some(target) = target {
                    req.target = target;
                }
                req.idempotency_key = key;
                req.stage = stage;
                req.checks = checks;
                Ok(req)
            },
            |ops, req| plan::plan(ops, req),
        );
    }

    // 3. A workspace: its store, as the `ws` commands open it.
    ws::on_named(
        ctx,
        op,
        at,
        |name| name,
        |wctx, name| plan::plan_ws(wctx, &Locate::Name(name), stage, &checks),
    )
}

/// The changed paths `args` gives: those listed, and the file `--changed-from` names, `-` being
/// standard input, read as `--nul` says. `E_INVALID_ARG` for a file that is none.
fn changed_of(args: &ChangedArgs) -> Result<Changed, OpError> {
    let (listed, from, nul) = (&args.changed, args.changed_from.as_deref(), args.nul);
    let Some(from) = from else {
        return Ok(Changed::from_parts(listed, None));
    };
    let (bytes, cut) = if from == "-" {
        read_stdin()?
    } else {
        plan::changed_file(Utf8Path::new(from))?
    };
    let mut file = ChangedFile::new(&bytes);
    file.nul = nul;
    file.cut = cut;
    Ok(Changed::from_parts(listed, Some(file)))
}

/// Standard input, at most [`plan::MAX_PLAN_CHANGED_BYTES`] of it, and whether it held more.
fn read_stdin() -> Result<(Vec<u8>, bool), OpError> {
    let limit = plan::MAX_PLAN_CHANGED_BYTES;
    let mut bytes = Vec::new();
    let stdin = io::stdin();
    if let Err(e) = stdin
        .lock()
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
    {
        return Err(OpError::new(
            ErrorCode::Io,
            format!("cannot read the changed paths from standard input: {e}"),
        ));
    }
    let cut = u64::try_from(bytes.len()).is_ok_and(|read| read > limit);
    if cut {
        bytes.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    Ok((bytes, cut))
}

/// `check run`, which names operation `op`: the checks of a directory, with no store, or of a
/// workspace, through the `ws` commands' store opening.
fn run_checks(ctx: &Ctx<'_>, op: &'static str, command: CheckCommand) -> Printed {
    let CheckCommand::Run {
        at,
        dir,
        stage,
        pass,
        run_lines,
        group_locks,
        shadow,
        changed,
        names,
    } = command
    else {
        unreachable!("run passes check run its own command alone");
    };
    if !shadow && changed.given() {
        return ctx.finish(op, ctx.used.meta(), Err::<(), _>(changed_without_shadow()));
    }

    // 1. Where the run lines go, if the caller says; then the flag the signals set, before any
    //    check starts.
    let lines = context::run_lines_dir(run_lines.as_deref(), ctx.env);
    let (lines, stop) = match lines.and_then(|lines| Ok((lines, stop_on_signals()?))) {
        Ok(ready) => ready,
        Err(e) => return ctx.finish(op, ctx.used.meta(), Err::<(), _>(e)),
    };
    let stage = stage.stage();
    let group_locks = context::group_locks_dir(group_locks.as_deref(), ctx.env);

    // 2. A directory: no store.
    if let Some(dir) = dir {
        let ran = context::check_runs_root(ctx.env).and_then(|runs_root| {
            let mut opts = RunOpts::new(ctx.env);
            opts.pass = pass;
            opts.stop = Some(&stop);
            opts.runs_root = runs_root;
            opts.lines = lines;
            opts.group_locks = group_locks;
            opts.shadow = shadow;
            if shadow {
                match changed_of(&changed) {
                    Ok(changed) => opts.changed = changed,
                    Err(e) => opts.changed_error = Some(e),
                }
            }
            check_run::run_dir(&dir, stage, &names, &opts)
        });
        return ctx.finish(op, (None, BTreeMap::new(), None), ran);
    }

    // 3. A workspace: its store, as the `ws` commands open it.
    ws::on_named(
        ctx,
        op,
        at,
        |workspace| {
            let mut req = CheckRunReq::new(workspace);
            req.stage = stage;
            req.checks = names;
            req.shadow = shadow;
            req
        },
        |wctx, req| {
            let mut opts = RunOpts::new(ctx.env);
            opts.pass = pass;
            opts.stop = Some(&stop);
            opts.lines = lines;
            opts.group_locks = group_locks;
            check_run::run_ws(wctx, req, &opts)
        },
    )
}

/// `E_INVALID_ARG`, `reason` `shadow`: `check run` was given changed paths and no `--shadow`, and
/// plans nothing without it.
fn changed_without_shadow() -> OpError {
    let mut error = OpError::new(
        ErrorCode::InvalidArg,
        "--changed, --changed-from and --nul take effect only with --shadow: check run makes no \
         plan without it",
    )
    .with_hint("add --shadow, or leave the changed paths out");
    error
        .details
        .insert("reason".to_owned(), Value::from("shadow"));
    error
}

/// `check runs`, which names operation `op`: a page of the run lines of a directory, of a
/// workspace, or of the directory the caller names. No store is opened.
fn list_runs(ctx: &Ctx<'_>, op: &'static str, command: CheckCommand) -> Printed {
    let CheckCommand::Runs(args) = command else {
        unreachable!("run passes check runs its own command alone");
    };
    let RunsArgs {
        at,
        dir,
        run_lines,
        checks,
        tree,
        outcomes,
        run,
        since,
        until,
        selection,
        limit,
        cursor,
    } = *args;

    // 1. The request: the filters and the page, as the tool takes them. The workspace's name
    //    is not read here: the lines' directory is found below.
    let mut req = CheckRunsReq::new(at.name.clone().unwrap_or_default());
    req.checks = checks;
    req.tree = tree;
    req.outcomes = outcomes.into_iter().map(OutcomeArg::outcome).collect();
    req.run = run;
    req.since = since;
    req.until = until;
    req.selection = selection.map(SelectionArg::selection);
    req.limit = limit;
    req.cursor = cursor;

    // 2. The lines: where the caller says, else beside the directory's runs, else in the
    //    workspace's state.
    let page = context::run_lines_dir(run_lines.as_deref(), ctx.env)
        .and_then(|named| lines_page(ctx, &at, dir.as_deref(), named.as_deref(), &req));
    let meta = match dir {
        Some(_) => (None, BTreeMap::new(), None),
        None => ctx.used.meta(),
    };
    ctx.finish(op, meta, page)
}

/// The page `req` asks of the run lines in the directory `named`, if the caller named one;
/// else of those beside the runs of `dir`; else of those of the workspace `at` names.
fn lines_page(
    ctx: &Ctx<'_>,
    at: &WsAt,
    dir: Option<&Utf8Path>,
    named: Option<&Utf8Path>,
    req: &CheckRunsReq,
) -> Result<CheckRunsResp, OpError> {
    match (dir, named) {
        (Some(dir), _) => {
            let root = context::check_runs_root(ctx.env)?;
            runs::runs_dir(dir, root.as_deref(), named, req)
        }
        (None, Some(named)) => runs::runs_at(named, true, req),
        (None, None) => runs::runs_at(&ws_runs(ctx, at)?, false, req),
    }
}

/// `check log`, which names operation `op`: a check's log of a run, once or followed, or the
/// logs of the run's checks that did not pass.
fn read_log(ctx: &Ctx<'_>, op: &'static str, command: CheckCommand) -> Printed {
    let CheckCommand::Log {
        at,
        dir,
        check,
        failed,
        run_lines,
        run,
        tail,
        follow,
        interval_ms,
    } = command
    else {
        unreachable!("run passes check log its own command alone");
    };

    // 1. The runs: found through the run's line, or of the directory, or of the workspace.
    let through = run_lines.as_deref().zip(run.as_deref());
    let (runs, named) = match (through, &dir) {
        (Some((lines_dir, run)), _) => {
            let found = check_lines::named(Some(lines_dir), None)
                .and_then(|lines_dir| lines_dir.ok_or_else(no_lines_dir))
                .and_then(|lines_dir| follow::run_through_lines(&lines_dir, run));
            (found, format!("--run-lines {lines_dir}"))
        }
        (None, Some(dir)) => {
            let found = context::check_runs_root(ctx.env)
                .and_then(|root| follow::dir_runs(dir, root.as_deref()));
            (found, named_at(Some(dir), &at))
        }
        (None, None) => (ws_runs(ctx, &at), named_at(None, &at)),
    };

    // 2. The failed checks' logs, in one envelope.
    let Some(check) = check.filter(|_| !failed) else {
        let logs = runs.and_then(|runs| follow::failed_logs(&runs, &named, run.as_deref(), tail));
        return log_printed(ctx, op, logs);
    };

    // 3. The check's log: its last lines; with --follow, the rest as it comes.
    let started =
        runs.and_then(|runs| Follower::start(&runs, &named, &check, run.as_deref(), tail, follow));
    let (follower, first) = match started {
        Ok(started) => started,
        Err(e) => return ctx.finish(op, ctx.used.meta(), Err::<(), _>(e)),
    };
    if !follow || first.ended {
        return log_printed(ctx, op, Ok(first));
    }
    follow_log(
        ctx,
        op,
        follower,
        &first,
        Duration::from_millis(interval_ms),
    )
}

/// How the command line named the runs' directory or workspace, as `check run` takes it: `--dir
/// DIR`, `--ws NAME`, `--ws-path DIR`, or nothing for the workspace around the working directory.
fn named_at(dir: Option<&Utf8Path>, at: &WsAt) -> String {
    match (dir, &at.name, &at.ws_path) {
        (Some(dir), _, _) => format!("--dir {dir}"),
        (None, Some(name), _) => format!("--ws {name}"),
        (None, None, Some(path)) => format!("--ws-path {path}"),
        (None, None, None) => String::new(),
    }
}

/// The runs of the workspace `at` names, found as the `ws` commands find it: by name through
/// the registry beside the store named, or by its directory. No store is opened.
fn ws_runs(ctx: &Ctx<'_>, at: &WsAt) -> Result<Utf8PathBuf, OpError> {
    let start = ws::lookup_of(at)?;
    let store = context::store_for(ctx.global.repo.as_deref(), ctx.env, start.as_ref())?;
    if let Some(store) = &store {
        ctx.used.repo.replace(Some(store.clone()));
    }
    let locate = match (&at.name, start) {
        (Some(name), _) => Locate::Name(name.clone()),
        (None, Some(start)) => start,
        (None, None) => {
            return Err(OpError::new(
                ErrorCode::InvalidArg,
                "the working directory is not UTF-8: name the workspace with --ws or --ws-path",
            ));
        }
    };
    let fs = Arc::new(RealFs::new());
    let registry = store.map(|store| Registry::open(Utf8Path::new(&store), fs.clone()));
    let found = workspace::find(&locate, registry.as_ref(), fs.as_ref())?;
    Ok(found.dir.join(WS_RUNS_DIR))
}

/// `check log --follow`: `first`, printed at once, then each look's lines as they come, every
/// `interval` while there is nothing new, until the envelope that holds the log's end, exit 0.
/// A look that fails ends it with its envelope; output that cannot be written ends it with exit
/// code 1, said on stderr.
fn follow_log(
    ctx: &Ctx<'_>,
    op: &str,
    mut follower: Follower,
    first: &CheckLogResp,
    interval: Duration,
) -> Printed {
    let mut next = Some(first.clone());
    loop {
        // 1. What the last look found, at once.
        if let Some(resp) = next.take() {
            let ended = resp.ended;
            let printed = log_printed(ctx, op, Ok(resp));
            if let Err(e) = commands_run::write_now(&printed.stdout) {
                let _ = writeln!(io::stderr(), "swarmops: cannot write the envelope: {e}");
                return Printed {
                    stdout: String::new(),
                    exit: 1,
                };
            }
            if ended {
                return Printed {
                    stdout: String::new(),
                    exit: 0,
                };
            }
        }

        // 2. The next look, after a wait when there was nothing new.
        match follower.look() {
            Ok(Some(resp)) => next = Some(resp),
            Ok(None) => std::thread::sleep(interval),
            Err(e) => return ctx.finish(op, ctx.used.meta(), Err::<(), _>(e)),
        }
    }
}

/// The answer of `check log`, printed: in the human format the log's lines as the log holds
/// them, each control character escaped (`output::printable`, so that what a check printed cannot
/// drive the terminal), and nothing else; else its envelope. Several failed checks' logs come
/// one after another, a line `==> NAME <==` before each; one log comes with no such line.
fn log_printed(ctx: &Ctx<'_>, op: &str, resp: Result<CheckLogResp, OpError>) -> Printed {
    let resp = match (ctx.format, resp) {
        (Format::Human, Ok(resp)) => resp,
        (_, resp) => return ctx.finish(op, ctx.used.meta(), resp),
    };
    let printed = |lines: &[CheckLogLineOut]| -> String {
        (lines.iter())
            .map(|line| output::printable(&as_logged(line)) + "\n")
            .collect()
    };
    let mut stdout = String::new();
    if resp.more.is_empty() {
        stdout.push_str(&printed(&resp.lines));
    } else {
        let logs = std::iter::once((&resp.check, &resp.lines))
            .chain(resp.more.iter().map(|log| (&log.check, &log.lines)));
        for (check, lines) in logs {
            let heading = output::printable(&format!("==> {check} <=="));
            stdout.push_str(&heading);
            stdout.push('\n');
            stdout.push_str(&printed(lines));
        }
    }
    Printed { stdout, exit: 0 }
}

/// `E_INVALID_ARG` for a `--run-lines` that named no directory.
fn no_lines_dir() -> OpError {
    OpError::new(ErrorCode::InvalidArg, "--run-lines names no directory")
}

/// `line` as the log holds it: its time, its stream and its text; a line of `other` as it is.
fn as_logged(line: &CheckLogLineOut) -> String {
    let kind = match line.stream {
        CheckLogStream::Out => "out",
        CheckLogStream::Err => "err",
        CheckLogStream::Run => "run",
        _ => return line.text.clone(),
    };
    let ms = line.at_ms.unwrap_or_default();
    format!("{:>5}.{:03} {kind} {}", ms / 1_000, ms % 1_000, line.text)
}

/// A flag that SIGINT, SIGTERM and SIGHUP set, and nothing else: from now on none of them ends
/// the process, and a second changes nothing. `E_IO` when one cannot be registered.
fn stop_on_signals() -> Result<Arc<AtomicBool>, OpError> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&stop)).map_err(|e| {
            let mut error = OpError::new(
                ErrorCode::Io,
                format!("cannot catch signal {signal} for the run: {e}"),
            );
            error
                .details
                .insert("signal".to_owned(), Value::from(signal));
            error
        })?;
    }
    Ok(stop)
}

#[cfg(test)]
mod tests {
    use swarmops_ops::LocalOps;

    use super::*;
    use crate::commands::queue::started;

    /// M22-C3: `check record` starts the queue's runner itself, only for a target the rules mark
    /// that has open entries (`main`, not the unmarked `other` nor the empty `idle`), recorded by
    /// the seam rather than started: no process, no clock.
    #[test]
    fn a_check_record_nudges_the_queue() {
        let (_dir, root, head, recorder) = started::store();
        let ops = LocalOps::open(&root).expect("open");
        let who = Identity::parse(&recorder).expect("an identity");
        let req = CheckRecordReq::new(head.as_str(), "tests", CheckRecordState::Passed, "ok");

        let mut done = None;
        let (nudged, reads) =
            started::recording_reads(|| done = Some(record(&ops, &root, &who, req)));

        let done = done.expect("recorded").expect("the record");
        assert!(!done.record.is_empty(), "{done:?}");
        assert_eq!(nudged, ["main"]);
        assert_eq!(reads, 1, "every queue read once");
    }

    /// A store whose rules mark nothing (no `rules.toml`) starts no runner on a `check record`,
    /// and reads no queue to look for one.
    #[test]
    fn a_check_record_without_rules_reads_no_queue() {
        let (_dir, root, head, recorder) = started::store();
        std::fs::remove_file(root.join("rules.toml")).expect("remove rules.toml");
        let ops = LocalOps::open(&root).expect("open");
        let who = Identity::parse(&recorder).expect("an identity");
        let req = CheckRecordReq::new(head.as_str(), "tests", CheckRecordState::Passed, "ok");

        let mut done = None;
        let (nudged, reads) =
            started::recording_reads(|| done = Some(record(&ops, &root, &who, req)));

        done.expect("recorded").expect("the record");
        assert_eq!(nudged, Vec::<String>::new());
        assert_eq!(reads, 0, "no queue read");
    }
}
