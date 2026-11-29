//! Running one command: [`run`], which dispatches it, the [`Ctx`] every command runs with,
//! and the envelopes of a failure, a panic and a usage error. The rules they follow are the
//! `commands` module's.

use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read as _, Seek as _, Write as _};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use camino::Utf8Path;
use serde::Serialize;
use serde_json::{Map, Value};
use swarmops_api::AncestryReq;
use swarmops_api::LandReq;
use swarmops_api::MergeBaseReq;
use swarmops_api::RebaseReq;
use swarmops_api::RefLogReq;
use swarmops_api::RefTxnReq;
use swarmops_api::ResolutionsInput;
use swarmops_api::ResolveRevReq;
use swarmops_api::RevertReq;
use swarmops_api::remote::DEFAULT_PUSH_SOURCE;
use swarmops_api::{BlobGetReq, BlobHasReq, BlobPutReq};
use swarmops_api::{
    ChangeInput, CommitReq, ContentInput, DEFAULT_DERIVE_LIMIT, DeriveReq, DeriveResp, DiffFormat,
    DiffReq, Envelope, ErrorCode, GitExportReq, GitImportReq, InfoReq, LineRange, LogReq, Meta,
    OpError, OpLogReq, PathHistoryReq, ReadFileReq, ReadTreeReq, RecoveredOut, RefDeleteReq,
    RefListReq, RefSetReq, RepoInfo, Rev, ShowReq, StoreOps, UndoReq, VerifyReport, VerifyReq,
};
use swarmops_api::{
    CloneReq, CloneResp, FetchReq, Identity, PushReq, RemoteAddReq, RemoteListReq, RemoteRemoveReq,
    RemoteSetReq, SyncMode, SyncReq, SyncStatusReq,
};
use swarmops_api::{GcReq, RepairReq, UpgradeReq};
use swarmops_api::{LandCheckReq, LandGroupReq, LandItemIn};
use swarmops_ops::content::{MAX_CONTENT_BYTES, MAX_REQUEST_BYTES};
use swarmops_ops::identity::{self, AUTH_TRUST};
use swarmops_ops::{LocalOps, Recording, Resolved};
use swarmops_ws::workspace::Locate;

use super::prepare::{self, After};
use super::{auth, check, queue, serve, update, ws};
use crate::cli::{
    self, BlobCommand, Command, DiffArgs, DiffFormatArg, ForgeArg, GitCommand, Global, OpCommand,
    RefCommand, RemoteCommand, SyncCommand,
};
use crate::context::{self, Env};
use crate::mcp;
use crate::output::{self, Format, Printed};

/// The operations that export or import git history, or deep-verify it, and so run with the
/// store's memo key ([`Ctx::keyed`]).
const KEYED_OPS: [&str; 6] = [
    "git_export",
    "git_import",
    "fetch",
    "push",
    "sync",
    "verify",
];

/// The FILE of `blob put` that names this process's stdin.
const STDIN: &str = "-";

/// The fd file system's names for this process's fd 0 and 1 ([`is_own_stdio`]).
const OWN_STDIO: [&str; 4] = ["/dev/stdin", "/dev/stdout", "/dev/fd/0", "/dev/fd/1"];

/// The hint of a change list past [`MAX_REQUEST_BYTES`]: what takes contents out of it.
const REQUEST_HINT: &str = "send large contents as {\"file\": path} content, or store them first \
                            with swarmops blob put and name them by id: {\"blob\": id}";

/// The hint of a failed deep `verify`, which leaves nothing to re-check.
const RESTORE_HINT: &str = "details.findings names each damaged object, record or ref by kind and \
                            id: swarmops repair rebuilds what the journal can and quarantines \
                            damaged objects; restore the rest from a backup of the store";

/// What every command runs with besides its own arguments.
pub struct Ctx<'a> {
    /// The global flags.
    pub global: &'a Global,
    /// How environment variables are read.
    pub env: Env<'a>,
    /// How the envelope is printed.
    pub format: Format,
    /// When the process started, for `meta.elapsed_ms`.
    pub started: Instant,
    /// What the command has used so far, for `meta`, a panic's envelope's too.
    pub used: Used,
}

/// What a command has used so far: the store the user named, and the revisions its operation
/// resolved and what its write repaired. It lives outside the code that can panic, so that a
/// panic's envelope can report what the command's own would: `meta.repo`, `meta.resolved` and
/// `meta.recovered`.
#[derive(Default)]
pub struct Used {
    /// The store as the user named it.
    pub(super) repo: RefCell<Option<String>>,
    /// What the command's operation resolved and repaired: its request's record, and no
    /// other's.
    pub(super) resolved: Resolved,
    /// The preparation of `serve.git` to start once the envelope is out: noted after an
    /// operation of [`prepare::PREPARE_AFTER`] succeeded.
    after: RefCell<Option<After>>,
    /// The store whose view work is to be stepped once the envelope is out: noted after an
    /// operation of [`COMMITTING`] succeeded.
    step: RefCell<Option<String>>,
}

/// The operations that can commit to the store, by the name their envelope gives: after one has
/// succeeded and its envelope is out, the view work its commits left is stepped (the FORMAT 3
/// design, amendment 2026-11-11 G6). A read-only operation is not listed; `gc` steps by itself.
pub(crate) const COMMITTING: [&str; 14] = [
    "commit",
    "land",
    "land_group",
    "rebase",
    "revert",
    "blob_put",
    "ref_set",
    "ref_delete",
    "ref_txn",
    "undo",
    "git_import",
    "fetch",
    "push",
    "sync",
];

/// The variables of the test hooks that count or fail a process's filesystem calls
/// (`swarmops_store`'s `CRASH_AT_ENV`, `FS_CALLS_ENV` and `FAIL_AT_ENV`, which a test compares).
#[cfg(feature = "test-hooks")]
const COUNTING_HOOKS: [&str; 3] = [
    "SWARMOPS_TEST_CRASH_AT",
    "SWARMOPS_TEST_FS_CALLS",
    "SWARMOPS_TEST_FAIL_AT",
];

impl Used {
    /// `meta.repo`, `meta.resolved` and `meta.recovered` as far as the command got: the store
    /// named, and what its operation resolved, and its write repaired, since this was last asked.
    pub fn meta(
        &self,
    ) -> (
        Option<String>,
        BTreeMap<String, String>,
        Option<RecoveredOut>,
    ) {
        (
            self.repo.borrow().clone(),
            self.resolved.take(),
            self.resolved.take_recovered(),
        )
    }

    /// Notes that the operation moved a ref of the store it named: its `serve.git` is to be
    /// prepared, seeded from `seed`. Nothing when no store was named.
    pub(crate) fn note_after(&self, seed: Option<String>) {
        let store = self.repo.borrow().clone();
        self.after
            .replace(store.map(|store| After::new(store, seed)));
    }

    /// Notes that operation `op` committed to the store it named, when it is one of
    /// [`COMMITTING`]: its view work is to be stepped. Nothing when no store was named.
    pub(crate) fn note_step(&self, op: &str) {
        if !COMMITTING.contains(&op) {
            return;
        }
        let store = self.repo.borrow().clone();
        self.step.replace(store);
    }

    /// The store to step ([`Used::note_step`]), taken.
    pub(crate) fn take_step(&self) -> Option<String> {
        self.step.take()
    }

    /// One step of `store`'s view work, as the user named the store: it is opened, and what its
    /// commits left is built. The error's message when either fails.
    pub(crate) fn step_views(store: &str) -> Result<(), String> {
        // A test hook that counts or fails the process's filesystem calls counts one open of
        // the store: a second one would restart the count the sweeps read.
        #[cfg(feature = "test-hooks")]
        if COUNTING_HOOKS
            .iter()
            .any(|var| std::env::var_os(var).is_some_and(|value| !value.is_empty()))
        {
            return Ok(());
        }

        let ops = LocalOps::open(Utf8Path::new(store)).map_err(|e| e.to_string())?;
        ops.step_views().map(|_| ()).map_err(|e| e.to_string())
    }

    /// The preparation noted ([`Used::note_after`]), taken.
    pub(crate) fn take_after(&self) -> Option<After> {
        self.after.take()
    }
}

/// Runs `command`, which names operation `op`, and renders its envelope. An operation that moved
/// a ref, and succeeded, is noted in [`Ctx::used`] for the preparation after it.
pub fn run(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    // 1. Whether a preparation follows, read before the command is taken apart.
    let wanted = prepare::wanted(op, prepare::advance_of(&command));
    let seed = prepare::seed_of(&command);

    // 2. The command; its success noted.
    let printed = dispatch(ctx, op, command);
    if wanted && printed.exit == 0 {
        ctx.used.note_after(seed);
    }

    // 3. A committing operation's success: its view work is stepped after the envelope.
    if printed.exit == 0 {
        ctx.used.note_step(op);
    }
    printed
}

/// Runs `command`, which names operation `op`, and renders its envelope: [`run`]'s dispatch.
fn dispatch(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let agent = ctx.global.agent.as_deref();
    match command {
        Command::Init { dir, name, format } => {
            if !dir.is_empty() {
                ctx.used.repo.replace(Some(dir.clone()));
            }
            let result = init(&dir, name.as_deref(), format);
            ctx.finish(op, ctx.used.meta(), result)
        }
        Command::Info => ctx.on_store(op, || Ok(InfoReq::default()), |ops, req| ops.repo_info(req)),
        Command::Whoami => whoami(ctx, op),
        Command::Schema { name } => {
            ctx.finish(op, (None, BTreeMap::new(), None), schema(name.as_deref()))
        }
        Command::Commit {
            message,
            changes,
            parent,
            allow_empty,
            advance,
            key,
        } => ctx.on_store(
            op,
            || {
                let who = context::mutator(agent, ctx.env)?;
                let mut req = CommitReq::new(read_changes(&changes)?, message);
                req.parent = parent.map(Rev::from);
                req.advance = advance;
                req.idempotency_key = key;
                req.allow_empty = allow_empty;
                Ok((who, req))
            },
            |ops, (who, req)| ops.commit(&who, req),
        ),
        land if lands(&land) => run_land(ctx, op, land),
        rebase @ Command::Rebase { .. } => run_rebase(ctx, op, rebase),
        revert @ Command::Revert { .. } => run_revert(ctx, op, revert),
        Command::Blob(command) => run_blob(ctx, op, command),
        family @ (Command::Ws(_) | Command::Check(_)) => run_family(ctx, op, family),
        Command::Resolve { rev } => resolve_rev(ctx, op, rev),
        Command::Cat {
            target,
            offset,
            lines,
            max_bytes,
        } => ctx.on_store(
            op,
            || cat_request(&target, offset, lines, max_bytes),
            |ops, req| ops.read_file(req),
        ),
        Command::Ls {
            target,
            depth,
            limit,
            cursor,
        } => ctx.on_store(
            op,
            || {
                let (rev, path) = split_target(&target);
                let mut req = ReadTreeReq::new(rev);
                req.path = path.map(str::to_owned);
                req.depth = depth;
                req.limit = limit;
                req.cursor = cursor;
                Ok(req)
            },
            |ops, req| ops.read_tree(req),
        ),
        show @ Command::Show { .. } => show_changeset(ctx, op, show),
        log @ Command::Log { .. } => log_history(ctx, op, log),
        Command::Ancestry {
            from,
            to,
            limit,
            cursor,
        } => ancestry(ctx, op, from, to, limit, cursor),
        Command::History {
            target,
            limit,
            cursor,
        } => history(ctx, op, &target, limit, cursor),
        diffs @ (Command::Diff(_) | Command::MergeBase { .. }) => run_diff(ctx, op, diffs),
        Command::Ref(command) => run_ref(ctx, op, command),
        Command::Op(command) => run_op(ctx, op, command),
        integrity @ (Command::Verify { .. }
        | Command::Gc { .. }
        | Command::Repair { .. }
        | Command::Upgrade) => run_integrity(ctx, op, integrity),
        Command::Git(command) => run_git(ctx, op, command),
        Command::Mcp => mcp::serve(ctx.global, ctx.env),
        Command::Serve(args) => serve::run(ctx, op, args),
        derive @ Command::Derive { .. } => run_derive(ctx, op, &derive),
        own @ (Command::Auth(_) | Command::Update { .. }) => run_own(ctx, op, own),
        // The rest: the git remotes' commands (M13), and the landing queue's (M22).
        remotes => run_remotes(ctx, op, remotes),
    }
}

/// Runs a family of commands that has a module of its own, `ws` and `check`, which name
/// operation `op`.
fn run_family(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    match command {
        Command::Ws(command) => ws::run(ctx, op, command),
        Command::Check(command) => check::run(ctx, op, command),
        other => unreachable!("run passes ws and check alone, not {other:?}"),
    }
}

/// Runs `auth` and `update`, which name operation `op`: the commands on the user's own files
/// and the program's, which open no store.
fn run_own(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    match command {
        Command::Auth(command) => auth::run(ctx, op, &command),
        Command::Update {
            check,
            auto,
            status,
            background,
        } => update::run(ctx, op, update::Form::of(check, auto, status, background)),
        other => unreachable!("run passes auth and update alone, not {other:?}"),
    }
}

/// Runs `verify` and the maintenance, `gc`, `repair` and `upgrade`, which name operation `op`.
fn run_integrity(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    match command {
        Command::Verify { deep, max_findings } => ctx.on_store(
            op,
            || {
                let mut req = VerifyReq::new(deep);
                req.max_findings = max_findings;
                Ok(req)
            },
            |ops, req| {
                ops.verify(req)
                    .and_then(|report| clean(report, Depth::of(deep)))
            },
        ),
        Command::Gc { dry_run } => {
            ctx.on_store(op, || Ok(GcReq::new(dry_run)), |ops, req| ops.gc(req))
        }
        Command::Repair { dry_run } => ctx.on_store(
            op,
            || Ok(RepairReq::new(dry_run)),
            |ops, req| ops.repair(req),
        ),
        Command::Upgrade => ctx.on_store(op, || Ok(UpgradeReq::new()), |ops, req| ops.upgrade(req)),
        other => unreachable!("run passes the integrity commands alone, not {other:?}"),
    }
}

/// Runs `whoami`, which names operation `op`: the caller's identity, if any, as the API writes
/// it.
fn whoami(ctx: &Ctx<'_>, op: &'static str) -> Printed {
    let agent = ctx.global.agent.as_deref();
    let result = context::identity(agent, ctx.env).map(|who| identity::identity_info(who.as_ref()));
    ctx.finish(op, (None, BTreeMap::new(), None), result)
}

/// Runs `show`, which names operation `op`: the changeset `rev` names, with at most
/// `max_changes` of its changes, and with `signed` its signature checked.
fn show_changeset(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::Show {
        rev,
        max_changes,
        signed,
    } = command
    else {
        unreachable!("dispatch passes show its own command alone");
    };
    let mut req = ShowReq::new(rev);
    req.max_changes = max_changes;
    req.signed = signed;
    ctx.on_store(op, || Ok(req), |ops, req| ops.show(req))
}

/// Runs `log`, which names operation `op`: `limit` changesets from `rev` (`main` by default) or
/// after `cursor`, only those that change `paths` if it names any, with `signed` each one's
/// signature checked.
fn log_history(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::Log {
        rev,
        limit,
        cursor,
        paths,
        signed,
    } = command
    else {
        unreachable!("dispatch passes log its own command alone");
    };
    let mut req = LogReq::default();
    req.rev = rev.map(Rev::from);
    req.limit = limit;
    req.cursor = cursor;
    req.paths = paths;
    req.signed = signed;
    ctx.on_store(op, || Ok(req), |ops, req| ops.log(req))
}

/// Runs `ancestry`, which names operation `op`: the ancestry of `from` and `to`, and `limit`
/// changesets of `from..to`, after `cursor`.
fn ancestry(
    ctx: &Ctx<'_>,
    op: &'static str,
    from: String,
    to: String,
    limit: usize,
    cursor: Option<String>,
) -> Printed {
    let mut req = AncestryReq::new(from, to);
    req.limit = limit;
    req.cursor = cursor;
    ctx.on_store(op, || Ok(req), |ops, req| ops.ancestry(req))
}

/// Runs `history`, which names operation `op`: `limit` changesets of the history of `target`'s
/// path (`<rev>:<path>`), from its revision or after `cursor`.
fn history(
    ctx: &Ctx<'_>,
    op: &'static str,
    target: &str,
    limit: usize,
    cursor: Option<String>,
) -> Printed {
    ctx.on_store(
        op,
        || {
            let (rev, path) = history_target(target)?;
            let mut req = PathHistoryReq::new(path);
            req.rev = Some(rev.into());
            req.limit = limit;
            req.cursor = cursor;
            Ok(req)
        },
        |ops, req| ops.path_history(req),
    )
}

/// Whether `command` is one [`run_land`] runs: `land`, `land-check` or `land-group`.
fn lands(command: &Command) -> bool {
    matches!(
        command,
        Command::Land { .. } | Command::LandCheck { .. } | Command::LandGroup { .. }
    )
}

/// Runs `land`, which names operation `op`, as the caller: `command` is the land's arguments;
/// with `--dry-run`, the check of its head, which names `land_check`; `land-check`'s, the check;
/// `land-group`'s, the group land.
fn run_land(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let command = match command {
        check @ Command::LandCheck { .. } => return run_land_check(ctx, op, check),
        group @ Command::LandGroup { .. } => return run_land_group(ctx, op, group),
        land => land,
    };
    let Command::Land {
        head,
        base,
        target,
        message,
        key,
        max_attempts,
        max_conflict_bytes,
        resolve,
        expect_target,
        changes,
        dry_run,
    } = command
    else {
        unreachable!("run passes land its own command alone");
    };

    // A dry run is the check of HEAD alone, under the check's op.
    if dry_run {
        let mut item = LandItemIn::new(head);
        item.base = base.map(Rev::from);
        item.message = message;
        item.idempotency_key = key;
        let mut req = LandCheckReq::new(vec![item]);
        req.target = target;
        req.max_conflict_bytes = max_conflict_bytes;
        return ctx.on_store(DRY_RUN_OP, || Ok(req), |ops, req| ops.land_check(req));
    }
    ctx.on_store(
        op,
        || {
            let who = context::mutator(ctx.global.agent.as_deref(), ctx.env)?;
            let mut req = LandReq::new(head);
            req.base = base.map(Rev::from);
            req.target = target;
            req.message = message;
            req.idempotency_key = key;
            req.max_attempts = max_attempts;
            req.max_conflict_bytes = max_conflict_bytes;
            req.expect_target = expect_target.map(Rev::from);
            req.resolutions = resolve.as_deref().map(read_resolutions).transpose()?;
            req.changes = changes.as_deref().map(read_changes).transpose()?;
            Ok((who, req))
        },
        |ops, (who, req)| ops.land(&who, req),
    )
}

/// Runs `land-check`, which names operation `op`: a read, as the caller or as no one.
fn run_land_check(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::LandCheck {
        heads,
        onto,
        max_conflict_bytes,
    } = command
    else {
        unreachable!("run passes land-check its own command alone");
    };
    let mut req = LandCheckReq::new(heads.into_iter().map(LandItemIn::new).collect());
    req.target = onto;
    req.max_conflict_bytes = max_conflict_bytes;
    ctx.on_store(op, || Ok(req), |ops, req| ops.land_check(req))
}

/// Runs `land-group`, which names operation `op`, as the caller.
fn run_land_group(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::LandGroup {
        heads,
        onto,
        max_attempts,
        max_conflict_bytes,
    } = command
    else {
        unreachable!("run passes land-group its own command alone");
    };
    ctx.on_store(
        op,
        || {
            let who = context::mutator(ctx.global.agent.as_deref(), ctx.env)?;
            let mut req = LandGroupReq::new(heads.into_iter().map(LandItemIn::new).collect());
            req.target = onto;
            req.max_attempts = max_attempts;
            req.max_conflict_bytes = max_conflict_bytes;
            Ok((who, req))
        },
        |ops, (who, req)| ops.land_group(&who, req),
    )
}

/// The operation `land --dry-run` names: the check's.
const DRY_RUN_OP: &str = "land_check";

/// Runs `rebase`, which names operation `op`.
fn run_rebase(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::Rebase {
        head,
        base,
        onto,
        message,
        key,
        max_conflict_bytes,
        resolve,
    } = command
    else {
        unreachable!("run passes rebase its own command alone");
    };
    ctx.on_store(
        op,
        || {
            let who = context::mutator(ctx.global.agent.as_deref(), ctx.env)?;
            let mut req = RebaseReq::new(head);
            req.base = base.map(Rev::from);
            req.onto = onto;
            req.message = message;
            req.idempotency_key = key;
            req.max_conflict_bytes = max_conflict_bytes;
            req.resolutions = resolve.as_deref().map(read_resolutions).transpose()?;
            Ok((who, req))
        },
        |ops, (who, req)| ops.rebase(&who, req),
    )
}

/// Runs `revert`, which names operation `op`.
fn run_revert(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::Revert {
        changeset,
        reason,
        since,
        onto,
        key,
        message,
        expect_target,
    } = command
    else {
        unreachable!("run passes revert its own command alone");
    };
    ctx.on_store(
        op,
        || {
            let who = context::mutator(ctx.global.agent.as_deref(), ctx.env)?;
            let mut req = RevertReq::new(changeset, reason);
            req.since = since.map(Rev::from);
            req.target = onto;
            req.idempotency_key = key;
            req.message = message;
            req.expect_target = expect_target.map(Rev::from);
            Ok((who, req))
        },
        |ops, (who, req)| ops.revert(&who, req),
    )
}

/// Runs a `blob` subcommand, which names operation `op`.
fn run_blob(ctx: &Ctx<'_>, op: &'static str, command: BlobCommand) -> Printed {
    let agent = ctx.global.agent.as_deref();
    match command {
        BlobCommand::Put { file } => ctx.on_store(
            op,
            || {
                let who = context::mutator(agent, ctx.env)?;
                let content = if file == STDIN {
                    stdin_content()?
                } else {
                    ContentInput::File(file)
                };
                let req = BlobPutReq::new(content);
                Ok((who, req))
            },
            |ops, (who, req)| ops.blob_put(&who, req),
        ),
        BlobCommand::Has { ids } => ctx.on_store(
            op,
            || Ok(BlobHasReq::new(ids)),
            |ops, req| ops.blob_has(req),
        ),
        BlobCommand::Get { ids, max_bytes } => ctx.on_store(
            op,
            || {
                let mut req = BlobGetReq::new(ids);
                req.max_bytes = max_bytes;
                Ok(req)
            },
            |ops, req| ops.blob_get(req),
        ),
    }
}

/// Runs `derive`, which names operation `op`: once, or with `--follow` until it is killed.
fn run_derive(ctx: &Ctx<'_>, op: &'static str, command: &Command) -> Printed {
    let &Command::Derive {
        after,
        follow,
        interval_ms,
        from_start,
    } = command
    else {
        unreachable!("run passes derive its own command alone");
    };
    if follow {
        let interval = Duration::from_millis(interval_ms);
        return follow_journal(ctx, op, after, from_start, interval);
    }
    ctx.on_store(
        op,
        || Ok(derive_req(after, DEFAULT_DERIVE_LIMIT)),
        |ops, req| ops.derive(req),
    )
}

/// `derive --follow`: `derive` on the store, run after run, until the process is killed: from
/// the journal's end, from its first frame with `from_start`, or after frame `after`. A run that
/// read frames is followed by the next at once, one that read none after a wait of `interval`.
/// Each run that derived something prints its envelope at once, so that a reader of the output
/// has it as it comes; one that derived nothing prints nothing, so a follower that has caught up
/// is silent. A run that fails, or a store that does not open, ends the command with its
/// envelope, which [`crate::run`] prints last, and its exit code; output that cannot be written
/// ends it with exit code 1, said on stderr.
fn follow_journal(
    ctx: &Ctx<'_>,
    op: &str,
    after: Option<u64>,
    from_start: bool,
    interval: Duration,
) -> Printed {
    let named = context::store_for(
        ctx.global.repo.as_deref(),
        ctx.env,
        context::here().map(Locate::Cwd).as_ref(),
    );
    if let Ok(Some(store)) = &named {
        ctx.used.repo.replace(Some(store.clone()));
    }
    let opened = named.and_then(|named| {
        let store = named.ok_or_else(|| context::no_store_named(ctx.global.repo.as_deref()))?;
        LocalOps::open(Utf8Path::new(&store))
    });
    let local = match opened {
        Ok(local) => local,
        Err(error) => return ctx.finish(op, ctx.used.meta(), Err::<DeriveResp, _>(error)),
    };
    let ops = local.recording(&ctx.used.resolved);
    let failed = |error, started| {
        let envelope = envelope::<DeriveResp>(op, ctx.used.meta(), Err(error), started);
        output::render(&envelope, ctx.format)
    };
    let mut after = after;
    if after.is_none() && !from_start {
        // A run of no frame gives where the journal ends: what it holds is left to readers.
        let started = Instant::now();
        match ops.derive(derive_req(after, 0)) {
            Ok(end) => after = end.next,
            Err(error) => return failed(error, started),
        }
    }
    loop {
        let started = Instant::now();
        let limit = DEFAULT_DERIVE_LIMIT;
        let run = match ops.derive(derive_req(after, limit)) {
            Ok(run) => run,
            Err(error) => return failed(error, started),
        };
        let caught_up = run.next.is_none();
        after = run.next.or(after);
        if run.derived > 0 {
            let envelope = envelope(op, ctx.used.meta(), Ok(run), started);
            if let Err(e) = write_now(&output::render(&envelope, ctx.format).stdout) {
                // The reader is gone, or stdout is broken: nobody gets what follows.
                let _ = writeln!(io::stderr(), "swarmops: cannot write the envelope: {e}");
                return Printed {
                    stdout: String::new(),
                    exit: 1,
                };
            }
        }
        if caught_up {
            thread::sleep(interval);
        }
    }
}

/// `derive`'s request: at most `limit` frames after frame `after`, from the first if `None`.
fn derive_req(after: Option<u64>, limit: usize) -> DeriveReq {
    let mut req = DeriveReq::default();
    req.after = after;
    req.limit = limit;
    req
}

/// Writes `text` to stdout and flushes it, so that a reader has it at once: one envelope of
/// `derive --follow`'s output.
pub(super) fn write_now(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

/// Runs `diff`, which names operation `op`: the files that differ between `args`' two
/// revisions, a page at a time.
fn diff(ctx: &Ctx<'_>, op: &'static str, args: DiffArgs) -> Printed {
    let DiffArgs {
        from,
        to,
        paths,
        format,
        context,
        limit,
        cursor,
        max_bytes,
    } = args;
    let mut req = DiffReq::new(from, to);
    req.paths = paths;
    req.format = match format {
        DiffFormatArg::Names => DiffFormat::Names,
        DiffFormatArg::Stat => DiffFormat::Stat,
        DiffFormatArg::Unified => DiffFormat::Unified,
    };
    req.context = context;
    req.limit = limit;
    req.cursor = cursor;
    req.max_bytes = max_bytes;
    ctx.on_store(op, || Ok(req), |ops, req| ops.diff(req))
}

/// Runs `diff` or `merge-base`, which names operation `op`: `command` is its arguments.
fn run_diff(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    match command {
        Command::Diff(args) => diff(ctx, op, args),
        base => merge_base(ctx, op, base),
    }
}

/// Runs `merge-base`, which names operation `op`: where its REV forks from its ONTO, and the
/// first page of what REV changed since; `command` is its arguments.
fn merge_base(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::MergeBase {
        rev,
        onto,
        limit,
        max_bytes,
    } = command
    else {
        unreachable!("run passes merge-base its own command alone");
    };
    let mut req = MergeBaseReq::new(rev, onto);
    req.limit = limit;
    req.max_bytes = max_bytes;
    ctx.on_store(op, || Ok(req), |ops, req| ops.merge_base(req))
}

/// Runs `resolve`, which names operation `op`: the changeset `rev` names, and its kind.
fn resolve_rev(ctx: &Ctx<'_>, op: &'static str, rev: String) -> Printed {
    let req = ResolveRevReq::new(rev);
    ctx.on_store(op, || Ok(req), |ops, req| ops.resolve_rev(req))
}

/// Runs a `ref` subcommand, which names operation `op`.
fn run_ref(ctx: &Ctx<'_>, op: &'static str, command: RefCommand) -> Printed {
    let agent = ctx.global.agent.as_deref();
    match command {
        RefCommand::List { prefix } => ctx.on_store(
            op,
            || Ok(RefListReq::new(prefix)),
            |ops, req| ops.ref_list(req),
        ),
        RefCommand::Set {
            name,
            rev,
            expect,
            create,
        } => ctx.on_store(
            op,
            || {
                let mut req = RefSetReq::new(name, rev);
                req.expected_old = expect.map(Rev::from);
                req.create = create;
                Ok((context::mutator(agent, ctx.env)?, req))
            },
            |ops, (who, req)| ops.ref_set(&who, req),
        ),
        RefCommand::Delete { name, expect } => ctx.on_store(
            op,
            || {
                let req = RefDeleteReq::new(name, expect);
                Ok((context::mutator(agent, ctx.env)?, req))
            },
            |ops, (who, req)| ops.ref_delete(&who, req),
        ),
        RefCommand::Log {
            name,
            before,
            limit,
        } => ctx.on_store(
            op,
            || {
                let mut req = RefLogReq::new(name);
                req.before = before;
                req.limit = limit;
                Ok(req)
            },
            |ops, req| ops.ref_log(req),
        ),
        RefCommand::Txn { moves } => ctx.on_store(
            op,
            || Ok((context::mutator(agent, ctx.env)?, RefTxnReq::new(moves))),
            |ops, (who, req)| ops.ref_txn(&who, req),
        ),
    }
}

/// Runs an `op` subcommand, which names operation `op`.
fn run_op(ctx: &Ctx<'_>, op: &'static str, command: OpCommand) -> Printed {
    match command {
        OpCommand::Log {
            before,
            limit,
            max_changesets,
        } => ctx.on_store(
            op,
            || {
                let mut req = OpLogReq::default();
                req.before = before;
                req.limit = limit;
                req.max_changesets = max_changesets;
                Ok(req)
            },
            |ops, req| ops.op_log(req),
        ),
        OpCommand::Undo { op: id } => ctx.on_store(
            op,
            || {
                let who = context::mutator(ctx.global.agent.as_deref(), ctx.env)?;
                Ok((who, UndoReq::new(id.as_str())))
            },
            |ops, (who, req)| ops.undo(&who, req),
        ),
    }
}

impl Ctx<'_> {
    /// Runs operation `op` on the store the user named: `prepare` builds its input without
    /// the store, then `call` runs it on the store, opened. Both are kept in [`Ctx::used`].
    pub fn on_store<P, T: Serialize>(
        &self,
        op: &str,
        prepare: impl FnOnce() -> Result<P, OpError>,
        call: impl FnOnce(&dyn StoreOps, P) -> Result<T, OpError>,
    ) -> Printed {
        output::render(&self.envelope_on_store(op, prepare, call), self.format)
    }

    /// [`Ctx::on_store`]'s envelope, before it is printed: what `swarmops mcp` returns as a
    /// tool's result.
    pub fn envelope_on_store<P, T>(
        &self,
        op: &str,
        prepare: impl FnOnce() -> Result<P, OpError>,
        call: impl FnOnce(&dyn StoreOps, P) -> Result<T, OpError>,
    ) -> Envelope<T> {
        self.envelope_on_local(op, prepare, |ops, input| call(&ops, input))
    }

    /// Runs operation `op`, a client-side one that no [`StoreOps`] has (`git import`,
    /// `git export`), on the store the user named, as [`Ctx::on_store`] runs one: `prepare`
    /// builds its input without the store, then `call` runs it on the store, opened, handed the
    /// concrete operations of this one request, which record what the request resolves and
    /// repairs in [`Ctx::used`].
    pub fn on_local<P, T: Serialize>(
        &self,
        op: &str,
        prepare: impl FnOnce() -> Result<P, OpError>,
        call: impl FnOnce(Recording<'_>, P) -> Result<T, OpError>,
    ) -> Printed {
        output::render(&self.envelope_on_local(op, prepare, call), self.format)
    }

    /// [`Ctx::on_local`]'s envelope, before it is printed, and [`Ctx::envelope_on_store`]'s:
    /// what `swarmops mcp` returns as the result of a client-side tool (`fetch`, `push`, …).
    pub(crate) fn envelope_on_local<P, T>(
        &self,
        op: &str,
        prepare: impl FnOnce() -> Result<P, OpError>,
        call: impl FnOnce(Recording<'_>, P) -> Result<T, OpError>,
    ) -> Envelope<T> {
        self.envelope_at_root(op, prepare, |ops, _root, input| call(ops, input))
    }

    /// [`Ctx::envelope_on_local`], with `call` handed the store's root too, as the user named
    /// it: what a workspace tool of `swarmops mcp` runs on (M5), since `StoreOps` carries no
    /// path and the workspaces' registry is a directory of the store's. The one place that
    /// opens the store for both.
    pub(crate) fn envelope_at_root<P, T>(
        &self,
        op: &str,
        prepare: impl FnOnce() -> Result<P, OpError>,
        call: impl FnOnce(Recording<'_>, &Utf8Path, P) -> Result<T, OpError>,
    ) -> Envelope<T> {
        let start = context::here().map(Locate::Cwd);
        self.envelope_found_from(op, start.as_ref(), prepare, call)
    }

    /// [`Ctx::envelope_at_root`], the store looked for from `start` when the user named none: a
    /// workspace there names it (`.swarmws/workspace.json`'s `repo`, M5 design §2.5).
    pub(crate) fn envelope_found_from<P, T>(
        &self,
        op: &str,
        start: Option<&Locate>,
        prepare: impl FnOnce() -> Result<P, OpError>,
        call: impl FnOnce(Recording<'_>, &Utf8Path, P) -> Result<T, OpError>,
    ) -> Envelope<T> {
        // 1. The store the user named, or a workspace's, kept for meta.repo.
        let named = context::store_for(self.global.repo.as_deref(), self.env, start);
        if let Ok(Some(store)) = &named {
            self.used.repo.replace(Some(store.clone()));
        }

        // 2. The input, then the store opened, then the call on both.
        let result = named.and_then(|named| {
            let input = prepare()?;
            let store =
                named.ok_or_else(|| context::no_store_named(self.global.repo.as_deref()))?;
            let root = Utf8Path::new(&store);
            let ops = self.keyed(op, LocalOps::open(root)?)?;
            call(ops.recording(&self.used.resolved), root, input)
        });
        envelope(op, self.used.meta(), result, self.started)
    }

    /// `ops`, given the store's memo key ([`context::memo_key`]) when `op` exports or imports
    /// git history (one of [`KEYED_OPS`]) or deep-verifies it: the others neither make nor read a
    /// key.
    /// The others get where the key is found, which signing asks only when a rule of the
    /// store's signing file matches (M42).
    fn keyed(&self, op: &str, ops: LocalOps) -> Result<LocalOps, OpError> {
        if !KEYED_OPS.contains(&op) {
            return Ok(ops.with_memo_key_source(super::serve::memo_keys(self.env)));
        }
        let repo_id = ops
            .recording(&self.used.resolved)
            .repo_info(InfoReq::default())?
            .repo_id;
        Ok(match context::memo_key(self.env, &repo_id)? {
            Some(key) => ops.with_memo_key(key),
            None => ops,
        })
    }

    /// `op`'s envelope for `result`, with `meta` from `used` (what [`Used::meta`] gives) and the
    /// clock.
    pub(super) fn finish<T: Serialize>(
        &self,
        op: &str,
        used: UsedMeta,
        result: Result<T, OpError>,
    ) -> Printed {
        output::render(&envelope(op, used, result, self.started), self.format)
    }
}

/// What [`Used::meta`] gives: `meta.repo`, `meta.resolved` and `meta.recovered`.
type UsedMeta = (
    Option<String>,
    BTreeMap<String, String>,
    Option<RecoveredOut>,
);

/// The envelope of `op` failing with `error` before it could use a store.
pub fn failed(op: &str, error: OpError, format: Format, started: Instant) -> Printed {
    let envelope = envelope::<()>(op, (None, BTreeMap::new(), None), Err(error), started);
    output::render(&envelope, format)
}

/// The envelope of `op` failing with `error` after it used what `used` holds, which `meta`
/// reports.
pub fn failed_after(
    op: &str,
    error: OpError,
    used: &Used,
    format: Format,
    started: Instant,
) -> Printed {
    output::render(&failed_envelope(op, error, used, started), format)
}

/// [`failed_after`]'s envelope, before it is printed.
pub fn failed_envelope(op: &str, error: OpError, used: &Used, started: Instant) -> Envelope<()> {
    envelope(op, used.meta(), Err(error), started)
}

/// The error a panic with `payload` stands for: `E_INTERNAL`, a bug, with the panic's message
/// in one line (the panic hook has printed where it happened on stderr).
pub fn panicked(payload: &(dyn Any + Send)) -> OpError {
    let message = payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".to_owned());
    OpError::new(
        ErrorCode::Internal,
        format!(
            "swarmops panicked, a bug (stderr has where): {}",
            output::printable(&message)
        ),
    )
}

/// The message of a usage error of `auth login` whose own message would quote the line.
const AUTH_LOGIN_USAGE: &str = "auth login: the arguments are not as its usage has them; none is \
                                quoted here, since one may be a token (--with-token takes no \
                                value: the token is read from stdin)";

/// Whether the envelope of the usage `error` on the subcommand `path` must quote no word of the
/// line: a line of `auth login`, where a token typed after --with-token is the likely mistake,
/// and an envelope is what scripts and agents log. clap's messages for a missing argument and
/// for two that conflict name the grammar's own arguments, and stay; every other kind may
/// repeat a word of the line, in its message or in a tip.
fn may_quote_a_token(error: &clap::Error, path: &[String]) -> bool {
    let named = matches!(
        error.kind(),
        clap::error::ErrorKind::MissingRequiredArgument | clap::error::ErrorKind::ArgumentConflict
    );
    cli::op_name(path) == Some("auth_login") && !named
}

/// The envelope of a command line clap refused: `E_INVALID_ARG` (exit 2) with clap's message
/// in one line as `message`, and its tips and the usage of the subcommand `path` names as
/// `hint`, a line each, after `git_line` when given (a refused git verb's). The usage names the
/// program `bin`, as the line invoked it, whether it is clap's or, where clap gives none, the
/// CLI's. Control characters (from the line itself) are escaped in both.
///
/// A line of `auth login` that clap's text may quote ([`may_quote_a_token`]) gets
/// [`AUTH_LOGIN_USAGE`] as its message and the command's usage as its hint: nothing of clap's
/// text, and no `git_line`.
pub fn usage(
    error: &clap::Error,
    bin: Option<&str>,
    path: &[String],
    git_line: Option<String>,
    format: Format,
    started: Instant,
) -> Printed {
    let op = cli::op_name(path).unwrap_or(cli::NO_OP);
    if may_quote_a_token(error, path) {
        let usage = output::printable(&cli::usage(bin, path));
        let hint = format!("{usage}\nFor more information, try '--help'.");
        let error = OpError::new(ErrorCode::InvalidArg, AUTH_LOGIN_USAGE).with_hint(hint);
        return failed(op, error, format, started);
    }
    let rendered = error.render().to_string();
    let mut paragraphs = rendered
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty());
    let first = paragraphs.next().unwrap_or("the command line is malformed");
    let first = first.strip_prefix("error: ").unwrap_or(first);
    let message: Vec<&str> = first.lines().map(str::trim).collect();
    let mut hint: Vec<String> = paragraphs
        .flat_map(str::lines)
        .map(|text| output::printable(text.trim()))
        .collect();
    if !hint.iter().any(|text| text.starts_with("Usage:")) {
        let at = hint
            .iter()
            .position(|text| text.starts_with("For more information"))
            .unwrap_or(hint.len());
        hint.insert(at, output::printable(&cli::usage(bin, path)));
    }

    // A line of our own (a git verb's) goes before clap's.
    if let Some(line) = git_line {
        hint.insert(0, output::printable(&line));
    }
    let message = output::printable(&message.join(" "));
    let error = OpError::new(ErrorCode::InvalidArg, message).with_hint(hint.join("\n"));
    failed(op, error, format, started)
}

/// `op`'s envelope for `result`, its `meta` from `used` (`repo`, `resolved` and `recovered`)
/// and the time since `started`.
fn envelope<T>(
    op: &str,
    (repo, resolved, recovered): UsedMeta,
    result: Result<T, OpError>,
    started: Instant,
) -> Envelope<T> {
    let mut meta = Meta::new(
        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        resolved,
        AUTH_TRUST,
    );
    meta.repo = repo;
    meta.recovered = recovered;
    match result {
        Ok(result) => Envelope::ok(op, result, meta),
        Err(error) => Envelope::err(op, error, meta),
    }
}

/// Runs a `git` subcommand, which names operation `op`: client-side operations, which read or
/// write a git repository on this host and no [`StoreOps`] has. `git import` needs an identity,
/// `git export` none.
fn run_git(ctx: &Ctx<'_>, op: &'static str, command: GitCommand) -> Printed {
    let agent = ctx.global.agent.as_deref();
    match command {
        GitCommand::Import {
            path,
            git_ref,
            into,
            lossy,
            gitlinks,
        } => ctx.on_local(
            op,
            || {
                let mut req = GitImportReq::new(path);
                req.git_ref = git_ref;
                req.target_ref = into;
                req.lossy = cli::lossy_classes(&lossy, gitlinks);
                Ok((context::mutator(agent, ctx.env)?, req))
            },
            |ops, (who, req)| ops.git_import(&who, req),
        ),
        GitCommand::Export {
            path,
            source_ref,
            branch,
            force,
        } => ctx.on_local(
            op,
            || {
                let mut req = GitExportReq::new(path);
                req.source_ref = source_ref;
                req.branch = branch;
                req.force = force;
                Ok(req)
            },
            |ops, req| ops.git_export(req),
        ),
    }
}

/// Runs one of the git remotes' commands (M13), or a landing queue's (M22), which names
/// operation `op`.
fn run_remotes(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    match command {
        clone @ Command::Clone { .. } => run_clone(ctx, op, clone),
        Command::Remote(command) => run_remote(ctx, op, command),
        Command::Fetch { remote } => fetch(ctx, op, remote),
        Command::Push { remote, target } => push(ctx, op, remote, target.as_deref()),
        sync @ Command::Sync { .. } => run_sync(ctx, op, sync),
        Command::Queue(command) => queue::run(ctx, op, command),
        other => unreachable!("run passes the remotes' commands alone, not {other:?}"),
    }
}

/// Runs `clone`, which names operation `op`, as the caller: `command` is the clone's arguments.
/// It runs as `init` does, since there is no store to open before it: the identity is checked
/// before anything is made, and the directory is the envelope's `repo`.
fn run_clone(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::Clone {
        url,
        into,
        name,
        branch,
        remote,
        token_env,
        lossy,
    } = command
    else {
        unreachable!("run passes clone its own command alone");
    };
    if !into.is_empty() {
        ctx.used.repo.replace(Some(into.clone()));
    }

    // The identity first: nothing is made without one.
    let result = context::mutator(ctx.global.agent.as_deref(), ctx.env).and_then(|who| {
        let mut req = CloneReq::new(url, into);
        req.name = name;
        req.branch = branch;
        req.remote = remote;
        req.token_env = token_env;
        req.lossy = cli::lossy_classes(&lossy, None);
        clone(req, &who, &ctx.used.resolved)
    });
    ctx.finish(op, ctx.used.meta(), result)
}

/// `clone`: the store `req` makes, as `who`, its ref move recorded in `resolved`.
fn clone(req: CloneReq, who: &Identity, resolved: &Resolved) -> Result<CloneResp, OpError> {
    let (_, resp) = LocalOps::clone_repo(req, who, resolved)?;
    Ok(resp)
}

/// Runs a `remote` subcommand, which names operation `op`: the store's git remotes, which no
/// [`StoreOps`] has. None needs an identity: they write the remote configuration and the
/// mirror, no store object.
fn run_remote(ctx: &Ctx<'_>, op: &'static str, command: RemoteCommand) -> Printed {
    match command {
        RemoteCommand::Add {
            name,
            url,
            branch,
            forge,
            api,
            token_env,
            token_file,
            lossy,
        } => ctx.on_local(
            op,
            || {
                let mut req = RemoteAddReq::new(name, url);
                req.branch = branch;
                req.forge = forge.map(ForgeArg::kind);
                req.api = api;
                req.token_env = token_env;
                req.token_file = token_file;
                req.lossy = cli::lossy_classes(&lossy, None);
                Ok(req)
            },
            |ops, req| ops.remote_add(req),
        ),
        RemoteCommand::Set {
            name,
            forge,
            api,
            no_forge,
            token_env,
            token_file,
            no_token,
        } => ctx.on_local(
            op,
            || {
                let mut req = RemoteSetReq::new(name);
                req.forge = forge.map(ForgeArg::kind);
                req.api = api;
                req.no_forge = no_forge;
                req.token_env = token_env;
                req.token_file = token_file;
                req.no_token = no_token;
                Ok(req)
            },
            |ops, req| ops.remote_set(req),
        ),
        RemoteCommand::Remove { name } => ctx.on_local(
            op,
            || Ok(RemoteRemoveReq::new(name)),
            |ops, req| ops.remote_remove(req),
        ),
        RemoteCommand::List => ctx.on_local(
            op,
            || Ok(RemoteListReq::default()),
            |ops, req| ops.remote_list(req),
        ),
    }
}

/// Runs `fetch`, which names operation `op`: `remote`'s history into the store's mirror and its
/// followed branch into the store. It needs no identity.
fn fetch(ctx: &Ctx<'_>, op: &'static str, remote: String) -> Printed {
    ctx.on_local(op, || Ok(FetchReq::new(remote)), |ops, req| ops.fetch(req))
}

/// Runs `push`, which names operation `op`: `target` sent to `remote`. It needs no identity.
fn push(ctx: &Ctx<'_>, op: &'static str, remote: String, target: Option<&str>) -> Printed {
    ctx.on_local(
        op,
        || Ok(push_request(remote, target)),
        |ops, req| ops.push(req),
    )
}

/// `push`'s request: `target`, `<ref>[:<branch>]`, sent to `remote`; the ref is `main` and the
/// branch the remote's default for it when the line names none.
fn push_request(remote: String, target: Option<&str>) -> PushReq {
    let target = target.unwrap_or(DEFAULT_PUSH_SOURCE);
    let (source_ref, branch) = match target.split_once(':') {
        Some((source_ref, branch)) => (source_ref, Some(branch.to_owned())),
        None => (target, None),
    };
    let mut req = PushReq::new(remote);
    req.source_ref = String::from(source_ref);
    req.branch = branch;
    req
}

/// Runs `sync` or `sync status`, which names operation `op`: `command` is the sync's arguments.
/// `sync` needs an identity, as it moves main; `sync status` only reads.
fn run_sync(ctx: &Ctx<'_>, op: &'static str, command: Command) -> Printed {
    let Command::Sync {
        remote,
        no_push,
        max_attempts,
        status,
    } = command
    else {
        unreachable!("run passes sync its own command alone");
    };

    // 1. `sync status`, offline.
    if let Some(SyncCommand::Status { remote, limit }) = status {
        return ctx.on_local(
            op,
            || {
                let mut req = SyncStatusReq::new(remote);
                req.limit = limit;
                Ok(req)
            },
            |ops, req| ops.sync_status(req),
        );
    }

    // 2. `sync`, as the caller.
    let mode = if no_push {
        SyncMode::Local
    } else {
        SyncMode::Publish
    };
    ctx.on_local(
        op,
        || {
            let remote = remote.ok_or_else(|| {
                OpError::new(ErrorCode::InvalidArg, "sync needs the remote to sync with")
            })?;
            let mut req = SyncReq::new(remote);
            req.mode = mode;
            req.max_attempts = max_attempts;
            Ok((context::mutator(ctx.global.agent.as_deref(), ctx.env)?, req))
        },
        |ops, (who, req)| ops.sync(&who, req),
    )
}

/// `init`: a store in `dir` for a repository named `name`, by default the directory's name, of
/// store format `format`, by default this build's.
fn init(dir: &str, name: Option<&str>, format: Option<u32>) -> Result<RepoInfo, OpError> {
    if dir.is_empty() {
        return Err(OpError::new(
            ErrorCode::InvalidArg,
            "init needs a directory to create the store in",
        ));
    }
    let name = match name {
        Some(name) => name.to_owned(),
        None => default_name(dir)?,
    };
    let (_, info) = LocalOps::init_as(Utf8Path::new(dir), &name, format)?;
    Ok(info)
}

/// The name `init` gives a repository in `dir` when `--name` gives none: the directory's own
/// name, from the path, or for `.`, `..` and the like from the filesystem.
fn default_name(dir: &str) -> Result<String, OpError> {
    if let Some(name) = Utf8Path::new(dir).file_name() {
        return Ok(name.to_owned());
    }
    fs::canonicalize(dir)
        .ok()
        .as_deref()
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            OpError::new(
                ErrorCode::InvalidArg,
                format!("{dir:?} has no name to give the repository"),
            )
            .with_details(details([("dir", dir.into())]))
            .with_hint(format!("swarmops init {} --name <name>", quoted(dir)))
        })
}

/// `schema`: every type's JSON Schema, or `name`'s alone, keyed by type name either way.
fn schema(name: Option<&str>) -> Result<Value, OpError> {
    let all = swarmops_api::schema_for_all();
    let Some(name) = name else {
        return Ok(all);
    };
    let Some(schema) = all.get(name) else {
        let types: Vec<Value> = all
            .as_object()
            .into_iter()
            .flat_map(|types| types.keys().cloned().map(Value::from))
            .collect();
        return Err(OpError::new(
            ErrorCode::InvalidArg,
            format!("the schema has no type {name:?}"),
        )
        .with_details(details([("name", name.into()), ("types", types.into())]))
        .with_hint("swarmops schema"));
    };
    Ok(Value::Object(Map::from_iter([(
        name.to_owned(),
        schema.clone(),
    )])))
}

/// A commit's change list: the JSON array of changes in file `source`, or on stdin for `-`, of
/// at most [`MAX_REQUEST_BYTES`] ([`read_request`]).
fn read_changes(source: &str) -> Result<Vec<ChangeInput>, OpError> {
    read_changes_within(source, MAX_REQUEST_BYTES)
}

/// [`read_changes`], with at most `limit` bytes of text.
fn read_changes_within(source: &str, limit: u64) -> Result<Vec<ChangeInput>, OpError> {
    let bytes = read_request(source, limit, "changes", "the changes")?;
    let changes: Vec<ChangeInput> = serde_json::from_slice(&bytes).map_err(|e| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!(
                "the changes in {} are not a JSON array of changes: {e}",
                shown(source)
            ),
        )
        .with_details(details([("changes", source.into())]))
        .with_hint(
            r#"the changes are an array such as [{"path": "a.txt", "op": "put", "content": {"inline": "hi"}}]; swarmops schema ChangeInput gives the rest"#,
        )
    })?;
    if source == "-" {
        // The list has drained stdin: a change whose client file is this process's stdin would
        // read what is left of it (nothing from a pipe, the list itself from a redirected file)
        // and commit that. Stdout is the envelope's, and a read of it would block.
        let own = changes
            .iter()
            .enumerate()
            .find_map(|(index, change)| match &change.content {
                Some(ContentInput::File(file)) if is_own_stdio(file) => Some((index, change, file)),
                _ => None,
            });
        if let Some((index, change, file)) = own {
            return Err(OpError::new(
                ErrorCode::InvalidArg,
                output::printable(&format!(
                    "change {index} ({:?}): the client file {file:?} is this process's own \
                     stdin, which the change list came from, or its stdout: name a regular file, \
                     or send the bytes as inline or base64 content",
                    change.path
                )),
            )
            .with_details(details([
                ("changes", source.into()),
                ("index", index.into()),
                ("path", change.path.as_str().into()),
                ("file", file.as_str().into()),
            ])));
        }
    }
    Ok(changes)
}

/// A land's resolutions (`--resolve`): the JSON object of resolutions in file `source`, or on
/// stdin for `-`, of at most [`MAX_REQUEST_BYTES`] ([`read_request`]). Read from stdin, they may
/// not name this process's own stdin or stdout as a client file, as a change list may not.
fn read_resolutions(source: &str) -> Result<ResolutionsInput, OpError> {
    let bytes = read_request(source, MAX_REQUEST_BYTES, "resolve", "the resolutions")?;
    let resolutions: ResolutionsInput = serde_json::from_slice(&bytes).map_err(|e| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!(
                "the resolutions in {} are not a JSON object of resolutions: {e}",
                shown(source)
            ),
        )
        .with_details(details([("resolve", source.into())]))
        .with_hint(
            r#"the resolutions are an object such as {"against": "<the report's theirs>", "files": {"a.txt": {"take": "ours"}}}; swarmops schema ResolutionsInput gives the rest"#,
        )
    })?;
    if source == "-" {
        // As for a change list read from stdin (`read_changes_within`).
        let own =
            (resolutions.files.iter()).find_map(|(path, resolution)| match &resolution.content {
                Some(ContentInput::File(file)) if is_own_stdio(file) => Some((path, file)),
                _ => None,
            });
        if let Some((path, file)) = own {
            return Err(OpError::new(
                ErrorCode::InvalidArg,
                output::printable(&format!(
                    "the resolution of {path:?}: the client file {file:?} is this process's own \
                     stdin, which the resolutions came from, or its stdout: name a regular file, \
                     or send the bytes as inline or base64 content"
                )),
            )
            .with_details(details([
                ("resolve", source.into()),
                ("path", path.as_str().into()),
                ("file", file.as_str().into()),
            ])));
        }
    }
    Ok(resolutions)
}

/// The text of a request that the client reads, its `flag`'s (`changes`, `resolve`), which its
/// errors name in their `details` and call `what` ("the changes", "the resolutions"): file
/// `source`'s, or stdin's for `-`, of at most `limit` bytes. A file's length is checked before it
/// is read, and either is read no further than one byte past the limit, so that a text past it is
/// refused (`E_TOO_LARGE`, scope `request`) before it is parsed. One that cannot be read is
/// `E_INVALID_ARG`.
fn read_request(source: &str, limit: u64, flag: &str, what: &str) -> Result<Vec<u8>, OpError> {
    let shown = shown(source);
    let text = if source == "-" {
        read_text(io::stdin().lock(), None, limit)
    } else {
        fs::File::open(source).and_then(|file| {
            let len = file.metadata()?.len();
            read_text(file, Some(len), limit)
        })
    }
    .map_err(|e| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!("cannot read {what} from {shown}: {e}"),
        )
        .with_details(details([(flag, source.into())]))
    })?;
    text.map_err(|size| {
        OpError::new(
            ErrorCode::TooLarge,
            format!("{what} in {shown} are more than the {limit} bytes a request may hold"),
        )
        .with_details(details([
            ("size", size.into()),
            ("limit", limit.into()),
            ("scope", "request".into()),
            (flag, source.into()),
        ]))
        .with_hint(REQUEST_HINT)
    })
}

/// The content of `blob put -`: stdin read to its end, whatever it is (a pipe, a file, a socket,
/// which no path opens), as inline text when it is UTF-8 and in base64 otherwise. A regular
/// file's length from where stdin stands is checked before a byte is read; any stdin is read no
/// further than one byte past what a put may hold, so that a stdin past it is refused
/// (`E_TOO_LARGE`, scope `put`) without being kept whole; one that cannot be read is
/// `E_INVALID_ARG`, with `-` as the `file` in `details`.
fn stdin_content() -> Result<ContentInput, OpError> {
    let limit = MAX_CONTENT_BYTES;
    let read = read_text(io::stdin().lock(), stdin_len(), limit).map_err(|e| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!("cannot read the content from stdin: {e}"),
        )
        .with_details(details([("file", STDIN.into())]))
    })?;
    let bytes = read.map_err(|size| {
        OpError::new(
            ErrorCode::TooLarge,
            format!("the content on stdin is {size} bytes, more than the {limit} a put may hold"),
        )
        .with_details(details([
            ("size", size.into()),
            ("limit", limit.into()),
            ("scope", "put".into()),
            ("file", STDIN.into()),
        ]))
    })?;

    // Text goes as it is; other bytes in base64, which ops decodes.
    Ok(match String::from_utf8(bytes) {
        Ok(text) => ContentInput::Inline(text),
        Err(e) => ContentInput::Base64(STANDARD.encode(e.into_bytes())),
    })
}

/// What is left of stdin when it is a regular file: its length past the offset it stands at
/// (`blob put - < file`, or after a reader before this process took some). `None` for anything
/// else, or one that cannot be stat'ed, which the read then bounds.
fn stdin_len() -> Option<u64> {
    let file = fs::File::from(io::stdin().as_fd().try_clone_to_owned().ok()?);
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }

    // The offset is the file description's, shared with the descriptor stdin reads.
    let at = (&file).stream_position().ok()?;
    Some(meta.len().saturating_sub(at))
}

/// How a request's errors call file `source`: quoted, or `stdin` for `-`.
fn shown(source: &str) -> String {
    if source == "-" {
        "stdin".to_owned()
    } else {
        format!("{source:?}")
    }
}

/// The text `reader` holds, whose length is `len` if it has one, unless it is more than `limit`
/// bytes: then `Err` with its size, `len` itself, checked before a byte is read, or `limit + 1`,
/// read no further.
fn read_text(
    reader: impl io::Read,
    len: Option<u64>,
    limit: u64,
) -> io::Result<Result<Vec<u8>, u64>> {
    if let Some(len) = len.filter(|&len| len > limit) {
        return Ok(Err(len));
    }
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    Ok(if size > limit { Err(size) } else { Ok(bytes) })
}

/// Whether `path` names this process's own stdin or stdout (the same device and inode), which
/// `swarmops mcp` must never read: they carry the protocol, and a read would block on them.
/// `stat`, not `open`, so that a FIFO at `path` cannot block here either; a path that cannot be
/// stat'ed is not ours, and the read reports its own error later. A path that resolves to one of
/// [`OWN_STDIO`] is ours by name: on macOS a pipe's dev and inode differ from the name's, so
/// there a pipe is known by these names alone, not by another path to it (`/dev/fd/5` after a
/// `dup`).
pub(crate) fn is_own_stdio(path: &str) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };

    // 1. By name, as given or with its symlinks resolved (a Linux pipe resolves to nothing).
    let resolved = fs::canonicalize(path).ok();
    let named = |name: &&str| path == *name || resolved.as_deref() == Some(Path::new(name));
    if OWN_STDIO.iter().any(named) {
        return true;
    }

    // 2. By device and inode, for any other path to the same file.
    let own = |fd: std::os::fd::BorrowedFd<'_>| {
        fd.try_clone_to_owned()
            .ok()
            .and_then(|owned| fs::File::from(owned).metadata().ok())
            .is_some_and(|ours| ours.dev() == meta.dev() && ours.ino() == meta.ino())
    };
    own(io::stdin().as_fd()) || own(io::stdout().as_fd())
}

/// `<rev>:<path>` split at the first `:`, or all of `target` as the revision when it holds
/// none (`ls <rev>`).
///
/// This is the M1 revision grammar's split, where a revision never holds a `:` and a path
/// may. `ws:<name>` and `cr:CR-n[@k]` revisions arrive in later milestones, and the split must
/// become prefix-aware then.
fn split_target(target: &str) -> (&str, Option<&str>) {
    match target.split_once(':') {
        Some((rev, path)) => (rev, Some(path)),
        None => (target, None),
    }
}

/// `cat`'s request: `target`'s revision and path ([`file_target`]), read from `offset` or by
/// `lines`, `max_bytes` at most.
fn cat_request(
    target: &str,
    offset: u64,
    lines: Option<LineRange>,
    max_bytes: u64,
) -> Result<ReadFileReq, OpError> {
    let (rev, path) = file_target(target)?;
    let mut req = ReadFileReq::new(rev, path);
    req.offset = offset;
    req.lines = lines;
    req.max_bytes = max_bytes;
    Ok(req)
}

/// `cat`'s `<rev>:<path>`, as [`split_target`] splits it; a target without a path is
/// `E_INVALID_ARG`.
fn file_target(target: &str) -> Result<(&str, &str), OpError> {
    let (rev, path) = split_target(target);
    path.map(|path| (rev, path)).ok_or_else(|| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!("{target:?} names no file: cat takes <rev>:<path>"),
        )
        .with_details(details([("target", target.into())]))
        .with_hint(format!("swarmops ls {}", quoted(target)))
    })
}

/// `history`'s `<rev>:<path>`, as [`split_target`] splits it; a target without a path is
/// `E_INVALID_ARG`.
fn history_target(target: &str) -> Result<(&str, &str), OpError> {
    let (rev, path) = split_target(target);
    path.map(|path| (rev, path)).ok_or_else(|| {
        OpError::new(
            ErrorCode::InvalidArg,
            format!("{target:?} names no path: history takes <rev>:<path>"),
        )
        .with_details(details([("target", target.into())]))
        .with_hint(format!("swarmops ls {}", quoted(target)))
    })
}

/// Which `verify` ran: the structural one, or the deep one that re-hashes every object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    Shallow,
    Deep,
}

impl Depth {
    /// The depth that `--deep` (or the request's `deep`) asks for.
    pub(crate) fn of(deep: bool) -> Self {
        if deep {
            return Self::Deep;
        }
        Self::Shallow
    }
}

/// `verify`'s report as the command's outcome: a success for a clean store, else
/// `E_STORE_CORRUPT` (exit 1) with the whole report in `details`. The hint is a deep
/// verify after a structural one, which finds damaged bytes too, and after a deep one the
/// restore that remains.
pub(crate) fn clean(report: VerifyReport, depth: Depth) -> Result<VerifyReport, OpError> {
    let Some(first) = report.problems.first() else {
        return Ok(report);
    };
    let message = match report.problems.len() {
        1 => format!("verify found a problem: {first}"),
        n => format!("verify found {n} problems, the first: {first}"),
    };
    let details = match serde_json::to_value(&report) {
        Ok(Value::Object(details)) => details,
        _ => Map::new(),
    };
    let hint = if depth == Depth::Deep {
        RESTORE_HINT
    } else {
        "swarmops verify --deep"
    };
    Err(OpError::new(ErrorCode::StoreCorrupt, message)
        .with_details(details)
        .with_hint(hint))
}

fn details<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// `arg` as one shell word in a hint ([`swarmops_ops::shell_word`]), control characters escaped
/// so that the hint stays one line (the rule of the ops crate's hints).
fn quoted(arg: &str) -> String {
    output::printable(&swarmops_ops::shell_word(arg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Layout;

    /// The fd file system's names for fd 0 and 1 are this process's stdin and stdout, whatever
    /// their dev and inode: on macOS a pipe's differ from those `stat` reports for the name.
    /// A symlink to one is resolved; another file is not ours.
    #[test]
    fn the_fd_names_of_stdin_and_stdout_are_own_stdio() {
        // 1. Every name of fd 0 and 1, when this host has it.
        for name in OWN_STDIO {
            if fs::metadata(name).is_ok() {
                assert!(is_own_stdio(name), "{name}");
            }
        }

        // 2. A symlink to /dev/stdin is stdin; a regular file is not.
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("in");
        std::os::unix::fs::symlink("/dev/stdin", &link).unwrap();
        if fs::metadata(&link).is_ok() {
            assert!(is_own_stdio(link.to_str().unwrap()));
        }
        let regular = dir.path().join("a.txt");
        fs::write(&regular, "a\n").unwrap();
        assert!(!is_own_stdio(regular.to_str().unwrap()));
    }

    #[test]
    fn cat_splits_its_target_at_the_first_colon() {
        assert_eq!(file_target("main:a/b").unwrap(), ("main", "a/b"));
        assert_eq!(file_target("main~2:a:b:c").unwrap(), ("main~2", "a:b:c"));
        assert_eq!(file_target("main:").unwrap(), ("main", ""));
        let refused = file_target("main").unwrap_err();
        assert_eq!((refused.code.as_str(), refused.exit), ("E_INVALID_ARG", 2));
        assert_eq!(refused.hint.as_deref(), Some("swarmops ls main"));
        assert_eq!(
            file_target("my rev").unwrap_err().hint.as_deref(),
            Some("swarmops ls 'my rev'")
        );
    }

    #[test]
    fn history_splits_its_target_at_the_first_colon() {
        assert_eq!(history_target("main:src/").unwrap(), ("main", "src/"));
        assert_eq!(history_target("main~1:a:b").unwrap(), ("main~1", "a:b"));
        let refused = history_target("src/lib.rs").unwrap_err();
        assert_eq!((refused.code.as_str(), refused.exit), ("E_INVALID_ARG", 2));
        assert_eq!(refused.details["target"], "src/lib.rs");
        assert_eq!(refused.hint.as_deref(), Some("swarmops ls src/lib.rs"));
    }

    #[test]
    fn init_names_the_repository_after_its_directory() {
        assert_eq!(default_name("/tmp/x/acme").unwrap(), "acme");
        assert_eq!(default_name("acme/").unwrap(), "acme");
        assert_eq!(default_name("acme/.").unwrap(), "acme");
        let here = std::env::current_dir().unwrap();
        let here = here.file_name().unwrap().to_str().unwrap();
        assert_eq!(default_name(".").unwrap(), here);
        let root = default_name("/").unwrap_err();
        assert_eq!(root.code, "E_INVALID_ARG");
        assert_eq!(root.hint.as_deref(), Some("swarmops init / --name <name>"));
        assert_eq!(init("", None, None).unwrap_err().code, "E_INVALID_ARG");
    }

    #[test]
    fn a_change_list_is_a_json_array_of_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("changes.json");
        fs::write(&path, r#"[{"path": "a", "op": "delete"}]"#).unwrap();
        let path = path.to_str().unwrap();
        assert_eq!(read_changes(path).unwrap().len(), 1);
        fs::write(path, r#"{"path": "a", "op": "delete"}"#).unwrap();
        let not_array = read_changes(path).unwrap_err();
        assert_eq!(
            (not_array.code.as_str(), not_array.exit),
            ("E_INVALID_ARG", 2)
        );
        assert_eq!(not_array.details["changes"], path);
        assert!(
            not_array.message.contains("line 1 column"),
            "{}",
            not_array.message
        );
        assert!(not_array.hint.is_some());
        let missing = read_changes("/nonexistent/changes.json").unwrap_err();
        assert_eq!(missing.code, "E_INVALID_ARG");
        assert!(!missing.message.contains('\n'));
    }

    /// A change list past its limit is refused by its length, before it is read or parsed
    /// (`E_TOO_LARGE`, scope `request`), and one at the limit is read; text without a length
    /// (stdin) is read no further than one byte past the limit, and a length past it refuses the
    /// text unread.
    #[test]
    fn a_change_list_past_its_limit_is_refused_before_it_is_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("changes.json");
        let path = path.to_str().unwrap();
        fs::write(path, "[]").unwrap();
        assert_eq!(read_changes_within(path, 2).unwrap(), Vec::new());
        fs::write(path, "[ ]").unwrap();
        let refused = read_changes_within(path, 2).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.exit), ("E_TOO_LARGE", 1));
        assert_eq!(
            Value::Object(refused.details),
            serde_json::json!({"size": 3, "limit": 2, "scope": "request", "changes": path})
        );
        assert!(refused.hint.is_some_and(|hint| hint.contains("blob put")));
        assert_eq!(read_text(io::repeat(b' '), None, 8).unwrap(), Err(9));
        assert_eq!(read_text(io::repeat(b' '), Some(100), 8).unwrap(), Err(100));
        assert_eq!(read_text(&b"[]"[..], None, 8).unwrap(), Ok(b"[]".to_vec()));
    }

    #[test]
    fn verify_problems_are_store_corruption() {
        let report = |problems: &[&str]| {
            VerifyReport::new(5, 2, problems.iter().map(|p| (*p).to_owned()).collect())
        };
        assert_eq!(clean(report(&[]), Depth::Shallow).unwrap(), report(&[]));
        let one = clean(report(&["object x is missing"]), Depth::Shallow).unwrap_err();
        assert_eq!((one.code.as_str(), one.exit), ("E_STORE_CORRUPT", 1));
        assert_eq!(one.message, "verify found a problem: object x is missing");
        assert_eq!(one.hint.as_deref(), Some("swarmops verify --deep"));
        assert_eq!(
            Value::Object(one.details),
            serde_json::to_value(report(&["object x is missing"])).unwrap()
        );
        let two = clean(report(&["a", "b"]), Depth::Deep).unwrap_err();
        assert_eq!(two.message, "verify found 2 problems, the first: a");
        assert_eq!(two.hint.as_deref(), Some(RESTORE_HINT));

        // After a deep verify, the hint names the repair before the backup.
        assert!(RESTORE_HINT.contains("swarmops repair"), "{RESTORE_HINT}");
    }

    #[test]
    fn schema_gives_one_type_by_name() {
        let one = schema(Some("Rev")).unwrap();
        assert_eq!(one.as_object().unwrap().len(), 1);
        assert_eq!(one["Rev"], swarmops_api::schema_for_all()["Rev"]);
        let unknown = schema(Some("rev")).unwrap_err();
        assert_eq!((unknown.code.as_str(), unknown.exit), ("E_INVALID_ARG", 2));
        assert!(
            unknown.details["types"]
                .as_array()
                .unwrap()
                .contains(&"Rev".into())
        );
    }

    /// The usage line the CLI adds where clap gives none names the program as the line invoked
    /// it, its control characters escaped like the rest of the line's text: here a carriage
    /// return, which clap's text keeps (it strips escape sequences only).
    #[test]
    fn the_added_usage_line_escapes_the_program_name() {
        let line = ["/tmp/s\ro", "log", "-n", "many"].map(std::ffi::OsString::from);
        let cli::Parsed::Usage {
            error, bin, path, ..
        } = cli::parse(&line)
        else {
            panic!("a usage error");
        };
        let format = Format::Json {
            layout: Layout::Compact,
        };
        let printed = usage(&error, bin.as_deref(), &path, None, format, Instant::now());
        let envelope: Value = serde_json::from_str(&printed.stdout).unwrap();
        let hint = envelope["error"]["hint"].as_str().unwrap();
        let line = r"Usage: s\ro log [OPTIONS] [REV]";
        assert!(hint.lines().any(|text| text == line), "{hint:?}");
    }

    /// A newline in the line's own words is escaped like any control character, a blank line
    /// included: it cuts `message` short nowhere, and no word of the line becomes a hint line
    /// of its own, a `Usage:` line least of all. Here in a refused value, and in the program's
    /// name where clap puts it in its text.
    #[test]
    fn newlines_in_the_line_are_escaped() {
        let value = "x\n\nUsage: so ref delete main --expect 0000\n\ny";
        let program = "/tmp/s\n\nUsage: forged";
        for (line, message, usage_line) in [
            (
                vec!["so", "log", "-n", value],
                r"invalid value 'x\n\nUsage: so ref delete main --expect 0000\n\ny' for ",
                "Usage: so log [OPTIONS] [REV]",
            ),
            (
                vec![program, "ref"],
                r"'s\n\nUsage: forged ref' requires a subcommand",
                r"Usage: s\n\nUsage: forged ref [OPTIONS] <COMMAND>",
            ),
        ] {
            let line: Vec<std::ffi::OsString> = line.into_iter().map(Into::into).collect();
            let cli::Parsed::Usage {
                error, bin, path, ..
            } = cli::parse(&line)
            else {
                panic!("{line:?}: a usage error");
            };
            let format = Format::Json {
                layout: Layout::Compact,
            };
            let printed = usage(&error, bin.as_deref(), &path, None, format, Instant::now());
            let envelope: Value = serde_json::from_str(&printed.stdout).unwrap();
            let reply = &envelope["error"];
            assert!(
                reply["message"].as_str().unwrap().starts_with(message),
                "{reply}"
            );
            let hint = reply["hint"].as_str().unwrap();
            assert_eq!(
                hint.lines().collect::<Vec<_>>(),
                [usage_line, "For more information, try '--help'."],
                "{hint:?}"
            );
        }
    }

    #[test]
    fn shell_words_are_quoted_when_they_must_be() {
        assert_eq!(quoted("/tmp/a-b_c.d@e:f"), "/tmp/a-b_c.d@e:f");
        assert_eq!(quoted("main~1"), "'main~1'");
        assert_eq!(quoted("a b"), "'a b'");
        assert_eq!(quoted("it's"), r"'it'\''s'");
        assert_eq!(quoted(""), "''");
        assert_eq!(quoted("a\nb"), r"'a\nb'");
    }

    /// A panic's envelope reports what the command's write repaired before the panic, as the
    /// command's own envelope would ([`Used`]): here a commit whose write listed again the frame
    /// of a ref move that `journal.off` no longer listed.
    #[test]
    fn a_panic_s_envelope_reports_what_the_write_repaired() {
        use camino::Utf8PathBuf;
        use swarmops_api::{ChangeOp, Identity};
        use swarmops_store::Layout;
        use swarmops_testkit::store::{file_len, set_len};

        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&root, "acme").unwrap();
        let who = Identity::parse("agent/worker-17").unwrap();
        let commit = |content: &str| {
            let mut change = ChangeInput::new("f", ChangeOp::Put);
            change.content = Some(ContentInput::Inline(content.to_owned()));
            CommitReq::new(vec![change], "m")
        };
        let c1 = ops.commit(&who, commit("1")).unwrap().changeset;
        let mut main = RefSetReq::new("main", c1.as_str());
        main.create = true;
        ops.ref_set(&who, main).unwrap();
        drop(ops);
        // main's frame stays whole in journal.log, its entry gone from journal.off, as when its
        // writer died before listing it: the next write lists it.
        let off = Layout::with_format(&root, swarmops_store::DEFAULT_INIT_FORMAT).journal_off();
        let entry_len = match swarmops_store::DEFAULT_INIT_FORMAT {
            swarmops_store::StoreFormat::V1 => 8,
            _ => 16,
        };
        set_len(&off, file_len(&off) - entry_len);

        let used = Used::default();
        let ops = LocalOps::open(&root).unwrap();
        ops.recording(&used.resolved)
            .commit(&who, commit("2"))
            .unwrap();
        let envelope = failed_envelope("commit", panicked(&"boom"), &used, Instant::now());
        let mut listed = RecoveredOut::default();
        listed.frames_listed = 1;
        assert_eq!(envelope.meta.recovered, Some(listed));
    }

    /// [`COUNTING_HOOKS`] name the store's three counting hooks.
    #[cfg(feature = "test-hooks")]
    #[test]
    fn the_counting_hooks_are_the_stores() {
        use swarmops_store::{CRASH_AT_ENV, FAIL_AT_ENV, FS_CALLS_ENV};

        assert_eq!(COUNTING_HOOKS, [CRASH_AT_ENV, FS_CALLS_ENV, FAIL_AT_ENV]);
    }
}
