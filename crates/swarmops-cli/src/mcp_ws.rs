//! The workspace tools of `swarmops mcp` (M5): fifteen tools, one per workspace operation but
//! `ws_delete`, which removes a directory tree (an agent ends its own workspace by landing it, and
//! the hook adapter removes it), and `check_run`, `check_log` and `check_runs` (M31), which run
//! the checks of a stage of a clean workspace, read a check's log of a run, and list the run
//! lines its checks left. Each names its workspace by
//! `workspace`, a registry name, and runs the function of its name on the store the server opens
//! for the call.
//!
//! A child of `mcp`, since the tool table's machinery (`Operate`, `Refuse`, `Named`) is private
//! there. The tools have a table of their own, [`WS_TOOLS`], with their own annotations, so that
//! the store's `Tool` and its hints keep the store's operations only.
//!
//! ```text
//! tools/call ─▶ WS_TOOLS ─▶ operate_ws ─▶ Operate::workspace ─▶ (store, root, who?)
//!                                                  │
//!                                                  ▼
//!                                  swarmops_ws::<op>(&WsCtx, req)
//! ```
//!
//! The M5 plan's task W1 froze the table and the arms; task W8 writes the descriptions the
//! tests ask for. Until the `swarmops_ws` bodies land, each tool answers `E_INVALID_ARG` naming
//! the task that builds it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use camino::Utf8Path;
use serde_json::{Value, json};
use swarmops_api::{
    CheckLogReq, CheckRunReq, CheckRunsReq, Identity, StoreOps, WsCommitReq, WsCreateReq,
    WsDiffReq, WsDiscardReq, WsInfoReq, WsLandReq, WsListReq, WsMaterializeReq, WsRebaseReq,
    WsResolveReq, WsSnapshotReq, WsStatusReq,
};
use swarmops_ws::Ctx as WsCtx;

use swarmops_ops::check::run::RunOpts;

use super::{Named, Operate, Refuse};
use crate::commands::ws;

/// The workspace tools, in the order `tools/list` gives them, after the store's.
pub(super) static WS_TOOLS: [WsSpec; 15] = [
    WsSpec {
        tool: WsTool::Create,
        name: "ws_create",
        request: "WsCreateReq",
        title: "Create a workspace",
        description: "Makes a workspace: a directory holding a sparse copy of a changeset's tree \
                      (base, main by default) under the prefixes given, for building and testing \
                      a change on disk. The same call again is the same workspace (created \
                      false). A new workspace gets the files .worktreeinclude lists in `from` \
                      and runs the repository's bootstrap command (.swarmops/workspaces.json).",
    },
    WsSpec {
        tool: WsTool::Status,
        name: "ws_status",
        request: "WsStatusReq",
        title: "Show a workspace's status",
        description: "What changed in a workspace against its head, a page at a time, and how \
                      far its target has moved since its base; pass a limit of 100 or less.",
    },
    WsSpec {
        tool: WsTool::Diff,
        name: "ws_diff",
        request: "WsDiffReq",
        title: "Diff a workspace",
        description: "A workspace's edits against its head, as the diff tool gives a diff; pass \
                      max_bytes of 32768 or less and a limit of 100 or less.",
    },
    WsSpec {
        tool: WsTool::Commit,
        name: "ws_commit",
        request: "WsCommitReq",
        title: "Commit a workspace's edits",
        description: "Records a workspace's edits as one changeset on its head, uploading only \
                      the blobs the store lacks; a crashed commit replays by its key.",
    },
    WsSpec {
        tool: WsTool::Rebase,
        name: "ws_rebase",
        request: "WsRebaseReq",
        title: "Rebase a workspace",
        description: "Moves a workspace's chain onto its target's head, as the rebase tool \
                      records it, and its files with it; on a conflict the workspace holds \
                      markers: edit them, ws_resolve, then ws_rebase with action continue.",
    },
    WsSpec {
        tool: WsTool::Resolve,
        name: "ws_resolve",
        request: "WsResolveReq",
        title: "Resolve a workspace's conflicts",
        description: "Marks conflicting paths of a workspace's rebase resolved; a file that \
                      still holds a marker line is refused unless force.",
    },
    WsSpec {
        tool: WsTool::Land,
        name: "ws_land",
        request: "WsLandReq",
        title: "Land a workspace",
        description: "Lands a workspace's chain on its target. With your own shell, ws_rebase, \
                      build and test in the workspace, then ws_land with mode exact, which \
                      publishes only if the target has not moved since the rebase, so that the \
                      landed tree is the one you tested; check runs a command here instead, and \
                      blocks this server while it runs.",
    },
    WsSpec {
        tool: WsTool::Materialize,
        name: "ws_materialize",
        request: "WsMaterializeReq",
        title: "Materialise more of a workspace",
        description: "Writes out more of a workspace's tree: the paths given join its prefixes.",
    },
    WsSpec {
        tool: WsTool::Discard,
        name: "ws_discard",
        request: "WsDiscardReq",
        title: "Discard a workspace's edits",
        description: "Restores paths of a workspace from its head, every changed one when none \
                      is given; the edits are lost.",
    },
    WsSpec {
        tool: WsTool::Snapshot,
        name: "ws_snapshot",
        request: "WsSnapshotReq",
        title: "Snapshot a workspace's edits",
        description: "Records a workspace's edits as a changeset on its head that moves no ref, \
                      readable by id from any process; the workspace stays as it is, and the \
                      same edits again write nothing (written same).",
    },
    WsSpec {
        tool: WsTool::List,
        name: "ws_list",
        request: "WsListReq",
        title: "List workspaces",
        description: "The store's workspaces, from its registry; with check, a workspace whose \
                      directory is gone is reported as an orphan.",
    },
    WsSpec {
        tool: WsTool::Info,
        name: "ws_info",
        request: "WsInfoReq",
        title: "Describe a workspace",
        description: "One workspace: its directory, base, head and prefixes.",
    },
    WsSpec {
        tool: WsTool::CheckRun,
        name: "check_run",
        request: "CheckRunReq",
        title: "Run a workspace's checks",
        description: "Runs the checks of one stage (before-land by default) of a clean \
                      workspace, one at a time, each after the checks it needs and otherwise \
                      in name order, each in its own process group under its timeout, reading \
                      .swarmops/checks.toml from the store at the changeset the files stand \
                      for: a check whose need did not pass is skipped unless it says always, \
                      a passing run gives every check's outcome, and a check that did not pass \
                      makes it E_CHECK_FAILED with the whole run in details.run. Each check's findings, from the JSON lines it writes to \
                      SWARMOPS_CHECK_REPORT and the JUnit and SARIF reports its definition \
                      declares, come with its outcome, at most 10,000 a run, the rest counted. \
                      Holds the workspace's lock while it runs; never writes the store. Each \
                      check reached leaves one run line of diagnostics in the workspace's state \
                      (or the directory the server's SWARMOPS_CHECK_RUN_LINES_DIR names). A \
                      check that names a group takes its lock on the host before it starts, in \
                      the directory the server's SWARMOPS_CHECK_GROUP_LOCKS_DIR names (without \
                      it the run is E_INVALID_ARG), and waits for it up to the group's wait_s \
                      inside the workspace's lock: a wait that runs out is not_started, reason \
                      group. With shadow true, every check runs as usual and records what a \
                      plan of the workspace's change says of it (plan, plan_reason): the \
                      answer's would_skip names the checks the plan would have skipped and \
                      misses those of them that failed; no outcome changes, and a plan that \
                      cannot be made is plan_error.",
    },
    WsSpec {
        tool: WsTool::CheckLog,
        name: "check_log",
        request: "CheckLogReq",
        title: "Read a check's log",
        description: "Reads a check's log of a workspace's run (the newest that ran it unless run \
                      is given): its last lines (tail, 1,000 by default), each with its time since \
                      the check's start, its stream and its text, and whether the log has ended \
                      and how the check ended. With failed true in place of check, reads the \
                      logs of every check that did not pass in the run (the newest unless run is \
                      given): the first one's log, failed naming all of them, and the others' \
                      logs in more, each its last tail lines; pass a tail of 200 or less.",
    },
    WsSpec {
        tool: WsTool::CheckRuns,
        name: "check_runs",
        request: "CheckRunsReq",
        title: "List a workspace's check runs",
        description: "Lists the run lines of a workspace's checks, newest first: one line for \
                      each check a run reached, with its run, name, stage and tree, how long it \
                      waited and ran, how it ended and, on Linux, its sampled peak memory. \
                      Filters by checks, tree (12 to 64 hex digits), outcomes, run, since and \
                      until (Unix milliseconds); pass a limit of 100 or less, and the cursor a \
                      page returns, with the same filters, for the page after. With selection \
                      (all, would_skip or misses) only the lines of shadow runs are listed, and \
                      the answer's selection counts every shadow line the other filters take, \
                      per check. Diagnostics: nothing decides from a run line.",
    },
];

/// One workspace tool: which operation it runs, and what `tools/list` says of it.
pub(super) struct WsSpec {
    pub(super) tool: WsTool,
    /// The tool's name: the operation's, as the envelope's `op` gives it.
    pub(super) name: &'static str,
    /// The operation's request type, as `schema_for_all` names it.
    pub(super) request: &'static str,
    pub(super) title: &'static str,
    /// One line.
    pub(super) description: &'static str,
}

impl Named for WsSpec {
    fn name(&self) -> &'static str {
        self.name
    }

    fn request(&self) -> &'static str {
        self.request
    }
}

/// The workspace operations, one tool each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WsTool {
    Create,
    Status,
    Diff,
    Commit,
    Rebase,
    Resolve,
    Land,
    Materialize,
    Discard,
    Snapshot,
    List,
    Info,
    CheckRun,
    CheckLog,
    CheckRuns,
}

impl WsTool {
    /// The tool's annotations. None reaches beyond the store and the workspace's directory;
    /// `ws_discard` alone overwrites what is there (the edits it restores from the head).
    pub(super) fn annotations(self) -> Value {
        let (read_only, destructive, idempotent) = match self {
            WsTool::Status
            | WsTool::Diff
            | WsTool::List
            | WsTool::Info
            | WsTool::CheckLog
            | WsTool::CheckRuns => (true, false, true),
            // A commit run again records another changeset, or finds nothing to commit; a run of
            // the checks is a run of its own each time, its logs beside the others.
            WsTool::Commit | WsTool::CheckRun => (false, false, false),
            // Run again with the same arguments, each finds its work done: the same workspace,
            // a rebase up to date, paths resolved or materialised, the change landed, the edits
            // snapshotted.
            WsTool::Create
            | WsTool::Snapshot
            | WsTool::Rebase
            | WsTool::Resolve
            | WsTool::Land
            | WsTool::Materialize => (false, false, true),
            WsTool::Discard => (false, true, true),
        };
        json!({
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": idempotent,
            "openWorldHint": false,
        })
    }
}

/// Runs the workspace `tool`'s operation as `how` runs operations: the one place where a
/// workspace tool meets the `swarmops_ws` function it stands for. Each arm builds the
/// workspace's context from the store the server opened for this call, so no arm keeps a handle
/// and none reads the environment.
pub(super) fn operate_ws<O: Operate>(tool: WsTool, how: O) -> O::Done {
    match tool {
        WsTool::Create => how.workspace(|store, root, who, bootstrap, req| {
            ws::create_bootstrapped(&ws_ctx(store, root, who), req, bootstrap)
        }),
        WsTool::Status => how.workspace(|store, root, who, _, req| {
            swarmops_ws::status(&ws_ctx(store, root, who), req)
        }),
        WsTool::Diff => how.workspace(|store, root, who, _, req| {
            swarmops_ws::diff(&ws_ctx(store, root, who), req)
        }),
        WsTool::Commit => how.workspace(|store, root, who, _, req| {
            swarmops_ws::commit(&ws_ctx(store, root, who), req)
        }),
        WsTool::Rebase => how.workspace(|store, root, who, _, req| {
            swarmops_ws::rebase(&ws_ctx(store, root, who), req)
        }),
        WsTool::Resolve => how.workspace(|store, root, who, _, req| {
            swarmops_ws::resolve(&ws_ctx(store, root, who), req)
        }),
        WsTool::Land => how.workspace(|store, root, who, _, req| {
            swarmops_ws::land(&ws_ctx(store, root, who), req)
        }),
        WsTool::Materialize => how.workspace(|store, root, who, _, req| {
            swarmops_ws::materialize(&ws_ctx(store, root, who), req)
        }),
        WsTool::Discard => how.workspace(|store, root, who, _, req| {
            swarmops_ws::discard(&ws_ctx(store, root, who), req)
        }),
        WsTool::Snapshot => how.workspace(|store, root, who, _, req| {
            swarmops_ws::snapshot(&ws_ctx(store, root, who), req)
        }),
        WsTool::List => how.workspace(|store, root, who, _, req| {
            swarmops_ws::list(&ws_ctx(store, root, who), req)
        }),
        WsTool::Info => how.workspace(|store, root, who, _, req| {
            swarmops_ws::info(&ws_ctx(store, root, who), req)
        }),
        // The server's own environment gives the fixed list; it passes no more, and it names
        // where the run lines go and where the group locks are, if anything does. While the run
        // runs, SIGINT, SIGTERM and SIGHUP stop it instead of ending the server (`Busy`).
        WsTool::CheckRun => how.workspace(|store, root, who, _, req| {
            let lookup = |name: &str| std::env::var_os(name);
            let mut opts = RunOpts::new(&lookup);
            opts.lines = crate::context::run_lines_dir(None, &lookup)?;
            opts.group_locks = crate::context::group_locks_dir(None, &lookup);
            let busy = Busy::start();
            opts.stop = busy.stop();
            swarmops_ops::check::run::run_ws(&ws_ctx(store, root, who), req, &opts)
        }),
        WsTool::CheckLog => how.workspace(|store, root, who, _, req| {
            swarmops_ops::check::follow::log_ws(&ws_ctx(store, root, who), req)
        }),
        // The lines the server's environment names, if it names any; else the workspace's own.
        WsTool::CheckRuns => how.workspace(|store, root, who, _, req: CheckRunsReq| {
            let lookup = |name: &str| std::env::var_os(name);
            let named = crate::context::run_lines_dir(None, &lookup)?;
            let ctx = ws_ctx(store, root, who);
            swarmops_ops::check::runs::runs_ws(&ctx, &req, named.as_deref())
        }),
    }
}

/// What SIGINT, SIGTERM and SIGHUP do to the server: while it is idle, what they do to any
/// process (the server ends at once, as it did before it caught them); while a `check_run` runs,
/// they only set `stop`, which kills the running check's group and ends the run, and the server
/// exits once it has answered that call ([`stopped`]). So a check is never left running, unbounded,
/// when the server is told to end.
struct Signals {
    /// Set by a signal that came while a run ran.
    stop: Arc<AtomicBool>,
    /// Whether no run runs: a signal then ends the process as its default does.
    idle: Arc<AtomicBool>,
}

/// The server's signals, once [`catch_signals`] has registered them.
static SIGNALS: OnceLock<Signals> = OnceLock::new();

/// Registers what SIGINT, SIGTERM and SIGHUP do to the server ([`Signals`]), once. An error
/// is the host's, said in a line; the server then serves as before, a `check_run` bounded by its
/// checks' timeouts alone.
pub(super) fn catch_signals() -> Result<(), String> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    use signal_hook::flag;

    if SIGNALS.get().is_some() {
        return Ok(());
    }
    let signals = Signals {
        stop: Arc::new(AtomicBool::new(false)),
        idle: Arc::new(AtomicBool::new(true)),
    };
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        // The default first: while idle, the signal ends the process before the flag matters.
        flag::register_conditional_default(signal, Arc::clone(&signals.idle))
            .and_then(|_| flag::register(signal, Arc::clone(&signals.stop)))
            .map_err(|e| format!("signal {signal} not caught: {e}"))?;
    }
    let _ = SIGNALS.set(signals);
    Ok(())
}

/// Whether a signal came while a `check_run` ran: the server answers that call, then exits.
pub(super) fn stopped() -> bool {
    SIGNALS
        .get()
        .is_some_and(|signals| signals.stop.load(Ordering::SeqCst))
}

/// A `check_run` running: the server not idle until it is dropped.
struct Busy(Option<&'static Signals>);

impl Busy {
    /// The server busy, if its signals are caught.
    fn start() -> Busy {
        let signals = SIGNALS.get();
        if let Some(signals) = signals {
            signals.idle.store(false, Ordering::SeqCst);
        }
        Busy(signals)
    }

    /// The flag a signal sets while the server is busy.
    fn stop(&self) -> Option<&'static AtomicBool> {
        self.0.map(|signals| &*signals.stop)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        if let Some(signals) = self.0 {
            signals.idle.store(true, Ordering::SeqCst);
        }
    }
}

/// The workspace context of one call: the store opened for it, the root it was opened at, the
/// server's identity if it has one, and the host's two file layers.
fn ws_ctx<'a>(store: &'a dyn StoreOps, root: &Utf8Path, who: Option<&Identity>) -> WsCtx<'a> {
    ws::context(store, root, who)
}

// The workspace requests have no rules of this server's beyond their types: the workspace
// operations check their own arguments, as the CLI's do.
impl Refuse for WsCreateReq {}
impl Refuse for WsStatusReq {}
impl Refuse for WsDiffReq {}
impl Refuse for WsCommitReq {}
impl Refuse for WsRebaseReq {}
impl Refuse for WsResolveReq {}
impl Refuse for WsLandReq {}
impl Refuse for WsMaterializeReq {}
impl Refuse for WsDiscardReq {}
impl Refuse for WsSnapshotReq {}
impl Refuse for WsListReq {}
impl Refuse for WsInfoReq {}
impl Refuse for CheckRunReq {}
impl Refuse for CheckLogReq {}
impl Refuse for CheckRunsReq {}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    use super::super::probe::Probe;
    use super::*;

    /// One tool per workspace operation but `ws_delete`, and `check_run`, `check_log` and
    /// `check_runs`, each running the function of its name on the store the server opens, with
    /// the root it opened it at.
    #[test]
    fn the_ws_tools_are_the_fifteen_workspace_operations() {
        // 1. One tool per Ws*Req, but WsDeleteReq, and CheckRunReq, CheckLogReq and
        //    CheckRunsReq.
        let all = swarmops_api::schema_for_all();
        let requests: BTreeSet<&str> = all
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .filter(|name| {
                (name.starts_with("Ws") && name.ends_with("Req"))
                    || *name == "CheckRunReq"
                    || *name == "CheckLogReq"
                    || *name == "CheckRunsReq"
            })
            .filter(|name| *name != "WsDeleteReq")
            .collect();
        let advertised: BTreeSet<&str> = WS_TOOLS.iter().map(|spec| spec.request).collect();
        assert_eq!(advertised, requests, "one tool per workspace request type");
        assert_eq!(WS_TOOLS.len(), 15);

        // 2. Each arm runs the function of its name, which answers as it does on a store
        //    without workspaces.
        for spec in &WS_TOOLS {
            let called = RefCell::new(Vec::new());
            let outcome = RefCell::new(Vec::new());
            operate_ws(spec.tool, Probe::new(&called, &outcome));
            let outcome = outcome.into_inner();
            assert_eq!(outcome.len(), 1, "the {} tool", spec.name);
            let expected = built(spec.tool);
            assert!(
                outcome[0].contains(expected),
                "the {} tool ran {:?}",
                spec.name,
                outcome[0]
            );
        }
    }

    /// What a workspace operation answers to the probe's sample on a store without
    /// workspaces.
    fn built(tool: WsTool) -> &'static str {
        match tool {
            WsTool::List => "ok",
            WsTool::Info
            | WsTool::Status
            | WsTool::Diff
            | WsTool::Commit
            | WsTool::Discard
            | WsTool::Snapshot
            | WsTool::Rebase
            | WsTool::Resolve
            | WsTool::Land
            | WsTool::CheckRun
            | WsTool::CheckRuns => r#"the store has no workspace named "probe""#,
            // The probe's sample names neither a check nor `failed`.
            WsTool::CheckLog => "give exactly one of check and failed",
            // `from` is checked before anything is made: the probe's sample is not a path.
            WsTool::Create => "is relative: give an absolute one",
            WsTool::Materialize => "ws materialize needs at least one path",
        }
    }
}
