//! `swarmops mcp`, the MCP server over stdio, as an agent's harness drives it: the protocol
//! handshake of each revision it serves, one tool per `StoreOps` operation whose schema is
//! the request type's, tool results that carry the envelope the CLI prints, and JSON-RPC errors
//! for what is not a valid request.
//!
//! Each test starts the real binary (`CARGO_BIN_EXE_swarmops`) with `mcp` and talks to it
//! through its stdin and stdout, a line per message, with none of the developer's `SWARMOPS_*`
//! variables. Every line the server writes is checked to be one JSON-RPC response (the server
//! writes nothing else on stdout), every tool result to carry one envelope that keeps the
//! envelope contract, and every wait for a reply has a deadline. A server is killed and reaped
//! however its test ends.
//!
//! The protocol revisions are MCP's latest, 2026-07-28 (stateless: each request names its
//! version in `params._meta`), and the two before it, 2025-11-25 and 2025-06-18, which have a
//! handshake (a session that `initialize` opens).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Barrier, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use camino::Utf8Path;
use serde_json::{Value, json};
use swarmops_api::{ErrorCode, ShowReq, StoreOps, schema_for_all};
use swarmops_core::{ObjectKind, hash_object};
use swarmops_ops::{LocalOps, Resolved};
use swarmops_testkit::remote::{GitServer, HttpAuth, HttpServer};
use swarmops_testkit::schema_check;
use tempfile::TempDir;

use crate::support::{self, Store};
use crate::ws::Lab;

/// The agent the servers act as.
const AGENT: &str = "agent/worker-17";

/// MCP's latest revision, 2026-07-28: no handshake, each request names its version.
const LATEST: &str = "2026-07-28";

/// The revision before it, 2025-11-25: a session that `initialize` opens.
const PREVIOUS: &str = "2025-11-25";

/// The earliest revision `initialize` still serves: 2025-06-18, the first with
/// `structuredContent` and `outputSchema`.
const EARLIEST: &str = "2025-06-18";

/// Every revision the server serves, newest first, as `server/discover` and a `-32022` error
/// list them: the latest in `params._meta`, the other two through `initialize`.
const SUPPORTED: [&str; 3] = [LATEST, PREVIOUS, EARLIEST];

/// A command line that runs `swarmops mcp`: its arguments, and the variables it sets.
type Startup<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);

/// The tools, one per `StoreOps` operation, then one per client-side operation of the git
/// remotes (M13), then the landing queue's (M22), in the order `tools/list` gives them, each with the request type its arguments
/// are and the response type its envelope's `result` is. A task that adds a tool adds its line
/// here and in `mcp_parity.rs`' `PARITY` or `PARITY_EXEMPT`, in the same commit.
pub(crate) const TOOLS: [(&str, &str, &str); 59] = [
    ("repo_info", "InfoReq", "RepoInfo"),
    ("resolve_rev", "ResolveRevReq", "ResolvedRev"),
    ("read_file", "ReadFileReq", "FileContent"),
    ("read_tree", "ReadTreeReq", "TreeListing"),
    ("show", "ShowReq", "ChangesetDetail"),
    ("log", "LogReq", "LogPage"),
    ("ancestry", "AncestryReq", "AncestryResp"),
    ("path_history", "PathHistoryReq", "PathHistoryPage"),
    ("diff", "DiffReq", "Diff"),
    ("merge_base", "MergeBaseReq", "MergeBaseResp"),
    ("op_log", "OpLogReq", "OpLogPage"),
    ("ref_list", "RefListReq", "RefListResp"),
    ("ref_set", "RefSetReq", "RefSetResp"),
    ("ref_delete", "RefDeleteReq", "RefSetResp"),
    ("ref_log", "RefLogReq", "RefLogPage"),
    ("ref_txn", "RefTxnReq", "RefTxnResp"),
    ("undo", "UndoReq", "UndoResp"),
    ("commit", "CommitReq", "CommitResp"),
    ("land", "LandReq", "LandResp"),
    ("revert", "RevertReq", "RevertResp"),
    ("land_check", "LandCheckReq", "LandCheckResp"),
    ("land_group", "LandGroupReq", "LandGroupResp"),
    ("check_list", "CheckListReq", "CheckListResp"),
    ("check_lint", "CheckLintReq", "CheckLintResp"),
    ("check_plan", "CheckPlanReq", "CheckPlanResp"),
    ("check_record", "CheckRecordReq", "CheckRecordResp"),
    ("check_status", "CheckStatusReq", "CheckStatusResp"),
    ("check_wait", "CheckWaitReq", "CheckStatusResp"),
    ("rebase", "RebaseReq", "RebaseResp"),
    ("blob_put", "BlobPutReq", "BlobPutResp"),
    ("blob_has", "BlobHasReq", "BlobHasResp"),
    ("verify", "VerifyReq", "VerifyReport"),
    ("gc", "GcReq", "GcResp"),
    ("repair", "RepairReq", "RepairResp"),
    ("upgrade", "UpgradeReq", "UpgradeResp"),
    ("remote_list", "RemoteListReq", "RemoteList"),
    ("fetch", "FetchReq", "FetchResp"),
    ("push", "PushReq", "PushResp"),
    ("sync", "SyncReq", "SyncResp"),
    ("sync_status", "SyncStatusReq", "SyncStatus"),
    ("queue_enqueue", "QueueEnqueueReq", "QueueEnqueueResp"),
    ("queue_status", "QueueStatusReq", "QueueStatusResp"),
    ("queue_withdraw", "QueueWithdrawReq", "QueueEntryOut"),
    ("queue_wait", "QueueWaitReq", "QueueEntryOut"),
    ("ws_create", "WsCreateReq", "WsInfo"),
    ("ws_status", "WsStatusReq", "WsStatus"),
    ("ws_diff", "WsDiffReq", "Diff"),
    ("ws_commit", "WsCommitReq", "WsCommitResp"),
    ("ws_rebase", "WsRebaseReq", "WsRebaseResp"),
    ("ws_resolve", "WsResolveReq", "WsResolveResp"),
    ("ws_land", "WsLandReq", "WsLandResp"),
    ("ws_materialize", "WsMaterializeReq", "WsMaterializeResp"),
    ("ws_discard", "WsDiscardReq", "WsDiscardResp"),
    ("ws_snapshot", "WsSnapshotReq", "WsSnapshotResp"),
    ("ws_list", "WsListReq", "WsList"),
    ("ws_info", "WsInfoReq", "WsInfo"),
    ("check_run", "CheckRunReq", "CheckRunResp"),
    ("check_log", "CheckLogReq", "CheckLogResp"),
    ("check_runs", "CheckRunsReq", "CheckRunsResp"),
];

/// The tools [`mcp_tool_calls_golden`] does not call: the git remotes' (M13), whose operations
/// answer `E_INTERNAL` until their tasks land, the M13 plan's task C10 recording their calls;
/// the maintenance's (M6), which answer `E_INVALID_ARG` until the M6 plan's tasks build them;
/// and the landing queue's (M22), which need a store whose `main` names a check:
/// [`mcp_queue_tools_golden`] records their calls.
const UNCALLED: [&str; 12] = [
    "remote_list",
    "fetch",
    "push",
    "sync",
    "sync_status",
    "gc",
    "repair",
    "upgrade",
    "queue_enqueue",
    "queue_status",
    "queue_withdraw",
    "queue_wait",
];

/// How long a test waits for one reply, or for the server to exit once its stdin is closed.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// JSON-RPC's error codes, and MCP's for a protocol version it does not serve.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

// ---------------------------------------------------------------------------------------------
// The tests.
// ---------------------------------------------------------------------------------------------

/// The tools of the workspace table that are not named `ws_*`: the checks run in a workspace.
const WS_CHECK_TOOLS: [&str; 3] = ["check_run", "check_log", "check_runs"];

/// The pages, from the repository's root, that may state how many tools `swarmops mcp` lists.
const COUNTED: [&str; 4] = ["README.md", "docs", "web/app", "web/components"];

/// The private design notes under `docs/`, which are not part of the repository.
const PRIVATE: &str = "docs/superpowers";

/// Every count of the tools a page states is [`TOOLS`]'s: "41 tools", "The 41 MCP tools", "30
/// store operations", "11 workspace operations". They drifted when `ancestry` was added (38 for
/// 39).
#[test]
fn the_docs_count_the_tools() {
    let workspace = TOOLS
        .iter()
        .filter(|(name, _, _)| name.starts_with("ws_") || WS_CHECK_TOOLS.contains(name))
        .count();
    let counts = [
        ("tools", TOOLS.len()),
        ("MCP tools", TOOLS.len()),
        ("store operations", TOOLS.len() - workspace),
        ("workspace operations", workspace),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

    // 1. Collect every page: Markdown and TSX, below each counted path but the private notes.
    let mut pages = Vec::new();
    let mut pending: Vec<_> = COUNTED.iter().map(|path| root.join(path)).collect();
    while let Some(path) = pending.pop() {
        if path.ends_with(PRIVATE) || path.ends_with("node_modules") {
            continue;
        }
        if path.is_dir() {
            pending.extend(
                fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
            continue;
        }
        if path
            .extension()
            .is_some_and(|ext| ext == "md" || ext == "tsx")
        {
            pages.push(path);
        }
    }

    // 2. Read each number followed by a counted noun, across line breaks.
    let mut stated = 0;
    let mut wrong = Vec::new();
    for page in &pages {
        let text = fs::read_to_string(page).unwrap();
        let words: Vec<&str> = text.split_whitespace().collect();
        for (at, word) in words.iter().enumerate() {
            let Ok(number) = word.trim_start_matches(['(', '*']).parse::<usize>() else {
                continue;
            };
            for (noun, count) in counts {
                let nouns = noun.split(' ').count();
                let Some(after) = words.get(at + 1..at + 1 + nouns) else {
                    continue;
                };
                let after = after.join(" ");
                if after.trim_end_matches(|c: char| !c.is_alphabetic()) != noun {
                    continue;
                }
                stated += 1;
                if number != count {
                    let page = page.strip_prefix(&root).unwrap().display();
                    wrong.push(format!("{page}: \"{number} {after}\", not {count}"));
                }
            }
        }
    }
    assert!(stated > 0, "no page states a tool count");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every revision lists the same tools: `initialize` negotiates 2025-11-25 or 2025-06-18
/// (2025-11-25 for a client that asks for a version it does not serve), `server/discover`
/// advertises all three, and each tool's schema is its request type's, standing alone.
#[test]
fn mcp_initialize_lists_every_operation_as_a_tool() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);

    // 2025-11-25: initialize, then the initialized notification, which gets no answer.
    let init = server.initialize();
    assert_eq!(init["protocolVersion"], PREVIOUS, "{init}");
    assert_eq!(init["capabilities"], json!({"tools": {}}), "{init}");
    assert_eq!(init["serverInfo"]["name"], "swarmops", "{init}");
    assert_eq!(
        init["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION"),
        "{init}"
    );
    assert!(init["instructions"].is_string(), "{init}");
    assert!(
        init.get("resultType").is_none(),
        "2025-11-25 has none: {init}"
    );
    // A ping answers with an empty result, and is the first reply since the notification.
    assert_eq!(server.result("ping", json!({})), json!({}));
    let previous = server.result("tools/list", json!({}));
    let tools = previous["tools"].as_array().expect("a tool array").clone();
    assert_eq!(previous, json!({"tools": tools}), "one page, no cursor");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, TOOLS.map(|(name, _, _)| name));
    let all = schema_for_all();
    for ((name, request, _), tool) in TOOLS.iter().zip(&tools) {
        check_tool(name, request, tool, &all);
    }

    // 2026-07-28: discovery names every revision served, the ones with a handshake too, and the
    // same tools list, with the results' own fields.
    let discover = server.result("server/discover", json!({"_meta": latest_meta()}));
    assert_eq!(discover["resultType"], "complete", "{discover}");
    assert_eq!(
        discover["supportedVersions"],
        json!(SUPPORTED),
        "{discover}"
    );
    assert_eq!(discover["capabilities"], json!({"tools": {}}), "{discover}");
    assert_eq!(discover["instructions"], init["instructions"], "{discover}");
    assert_cacheable(&discover);
    assert_eq!(
        discover["_meta"]["io.modelcontextprotocol/serverInfo"],
        init["serverInfo"]
    );
    let latest = server.result("tools/list", json!({"_meta": latest_meta()}));
    assert_eq!(latest["tools"], Value::Array(tools), "the same tools");
    assert_eq!(latest["resultType"], "complete", "{latest}");
    assert_cacheable(&latest);
    assert_eq!(
        latest["_meta"]["io.modelcontextprotocol/serverInfo"],
        init["serverInfo"]
    );
    server.finish_clean();

    // The handshake serves 2025-06-18 too, as asked, with the same tools and results. A
    // client that asks for a version it does not serve gets 2025-11-25, to accept or refuse:
    // 2025-03-26 and older, and 2026-07-28, which has no handshake.
    for (asked, answered) in [
        (EARLIEST, EARLIEST),
        ("2025-03-26", PREVIOUS),
        ("2024-11-05", PREVIOUS),
        (LATEST, PREVIOUS),
    ] {
        let mut server = Server::start(&["--repo", store.path()], &[]);
        let init = server.result(
            "initialize",
            json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": client_info()}),
        );
        assert_eq!(init["protocolVersion"], answered, "asked {asked}: {init}");
        let listed = server.result("tools/list", json!({}));
        assert_eq!(listed, previous, "asked {asked}");
        let info = server.ok("repo_info", json!({}));
        assert_eq!(info["result"]["changesets"], 0, "asked {asked}");
        server.finish_clean();
    }
}

/// The contract-change review gate for agents: the whole `tools/list` result of the latest
/// revision, every tool's name, title, description, input schema and annotations. The server's
/// version, which every release bumps and no contract rests on, is checked here and pinned as
/// `[version]`.
#[test]
fn mcp_tools_list_schema_snapshot() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    let mut listed = server.result("tools/list", json!({"_meta": latest_meta()}));
    server.finish_clean();
    pin_server_version(&mut listed);
    insta::assert_json_snapshot!(listed);
}

/// The other half of the gate: the whole `server/discover` result of the latest revision. It
/// holds the server's `instructions`, which a client loads before any tool (Claude Code, with
/// tool search on, loads only the tool names and these), and the revisions served. The server's
/// version is pinned as in the `tools/list` snapshot.
#[test]
fn mcp_discover_snapshot() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    let mut discovered = server.result("server/discover", json!({"_meta": latest_meta()}));
    server.finish_clean();
    pin_server_version(&mut discovered);
    insta::assert_json_snapshot!(discovered);
}

/// The golden exchange of `swarmops mcp`: a 2025-11-25 session opened with `initialize` and the
/// initialized notification, the tools listed, and one tool called.
#[test]
fn mcp_session_golden() {
    let store = Store::init();
    let mut golden = Golden::start(&store);
    golden.initialize();
    let listed = golden.request("tools/list", json!({}));
    assert_eq!(
        listed["result"]["tools"].as_array().unwrap().len(),
        TOOLS.len()
    );
    let info = golden.ok("repo_info", json!({}));
    assert_eq!(info["result"]["changesets"], 0, "{info}");
    golden.name_at(&info, "/result/repo_id", "repo_id");
    insta::assert_json_snapshot!(golden.transcript());
}

/// A golden call of every tool, each succeeding, in a session on one store: blobs stored and
/// found, commits, main created, reads of every kind, a land onto what main gained, a ref made,
/// deleted and the deletion undone, the operations and the ref's moves listed, a publish
/// reverted, and the store verified.
#[test]
fn mcp_tool_calls_golden() {
    let store = Store::init();
    let now = GOLDEN_NOW.to_string();
    let mut golden = Golden::start_with(&store, &[(swarmops_ops::NOW_ENV, &now)]);
    golden.initialize();
    call_the_store_tools(&mut golden, &store);

    // Every tool has its call, but those of UNCALLED.
    let transcript = golden.transcript();
    for (tool, _, _) in TOOLS {
        let called = transcript["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|step| step["request"]["params"]["name"] == tool);
        assert_eq!(called, !UNCALLED.contains(&tool), "the call of {tool}");
    }
    insta::assert_json_snapshot!(transcript);
}

/// The landing queue's four tools (K25): listed with their schemas, each call's envelope
/// pinned. An entry queued with a key, a second queued and withdrawn while the first is
/// checked, the first waited for until it lands, then the queue listed.
#[test]
fn mcp_queue_tools_golden() {
    let lab = crate::queue::checked_lab();
    let mut golden = Golden::start(&lab.store);
    golden.initialize();
    call_the_queue_tools(&mut golden, &lab);
    insta::assert_json_snapshot!(golden.transcript());
}

/// [`mcp_queue_tools_golden`]'s calls, each succeeding, on `lab`, which `golden` serves.
fn call_the_queue_tools(golden: &mut Golden, lab: &Lab) {
    // 1. Two changes on main, the first slow to check.
    let main = lab.so(&["resolve", "main"]).ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    golden.names.add(&main, "[main]");
    let first = crate::queue::change(lab, "slow", "1\n");
    let second = crate::queue::change(lab, "second.txt", "2\n");
    golden.names.add(&first, "[first]");
    golden.names.add(&second, "[second]");

    // 2. The first queued with a key; once it is checked, the second queued and withdrawn.
    let args = json!({"target": "main", "head": first, "key": "k-1"});
    let queued = golden.ok("queue_enqueue", args);
    let entry = golden.name_at(&queued, "/result/entry/id", "entry1");
    crate::queue::wait_for_state(lab, &entry, "checking");
    let other = golden.ok("queue_enqueue", json!({"target": "main", "head": second}));
    let other = golden.name_at(&other, "/result/entry/id", "entry2");
    golden.ok("queue_withdraw", json!({"entry": other}));

    // 3. The first waited for until it lands, then the queue listed.
    let waited = golden.ok("queue_wait", json!({"entry": entry, "timeout_s": 60}));
    golden.name_at(&waited, "/result/landed", "landed");
    golden.ok("queue_status", json!({"target": "main"}));
}

/// [`mcp_tool_calls_golden`]'s calls, each succeeding, on `store`, which `golden` serves: every
/// tool but those of [`UNCALLED`].
fn call_the_store_tools(golden: &mut Golden, store: &Store) {
    let info = golden.ok("repo_info", json!({}));
    golden.name_at(&info, "/result/repo_id", "repo_id");

    // 1. A blob, then a first commit that names it, and main created there.
    let put = golden.ok("blob_put", json!({"content": {"inline": "# acme\n"}}));
    let blob = golden.name_at(&put, "/result/blob", "blob");
    golden.ok("blob_has", json!({"ids": [blob]}));
    let first = json!({
        "message": "first",
        "changes": [
            {"path": "README.md", "op": "put", "content": {"blob": blob}},
            {"path": "src/lib.rs", "op": "put", "content": {"inline": "pub fn f() {}\n"}},
        ],
    });
    let c1 = golden.ok("commit", first);
    let c1 = golden.name_at(&c1, "/result/changeset", "c1");
    golden.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );

    // 2. Reads of main.
    golden.ok("resolve_rev", json!({"rev": "main"}));
    golden.ok("read_file", json!({"rev": "main", "path": "README.md"}));
    golden.ok("read_tree", json!({"rev": "main"}));

    // 3. A change on c1, a publish on main since, and the land of the change, checked first.
    let change = json!({
        "message": "change f",
        "parent": c1,
        "changes": [{"path": "src/lib.rs", "op": "put", "content": {"inline": "pub fn g() {}\n"}}],
    });
    let head = golden.ok("commit", change);
    let head = golden.name_at(&head, "/result/changeset", "head");
    let publish = json!({
        "message": "add docs",
        "parent": c1,
        "advance": "main",
        "changes": [{"path": "docs.md", "op": "put", "content": {"inline": "docs\n"}}],
    });
    let theirs = golden.ok("commit", publish);
    let theirs = golden.name_at(&theirs, "/result/changeset", "theirs");
    let rebased = golden.ok("rebase", json!({"head": head}));
    golden.name_at(&rebased, "/result/changeset", "rebased");
    golden.ok("land_check", json!({"changes": [{"head": head}]}));
    let landed = golden.ok("land", json!({"head": head, "idempotency_key": "land-7"}));
    let landed = golden.name_at(&landed, "/result/landed", "landed");

    // 4. The history: the land's changeset, main's log, a path's history, a diff, a merge base.
    history_calls(golden, [&c1, &head, &landed]);

    // 5. A ref made and deleted; the deletion, the newest operation, undone.
    golden.ok(
        "ref_set",
        json!({"name": "release/v1", "new": c1, "create": true}),
    );
    golden.ok(
        "ref_delete",
        json!({"name": "release/v1", "expected_old": c1}),
    );
    let ops = golden.ok("op_log", json!({"limit": 2}));
    let deleted = &ops["result"]["ops"][0];
    assert_eq!(deleted["ref_moves"][0]["name"], "release/v1", "{ops}");
    let id = deleted["id"].as_str().unwrap().to_owned();
    golden.ok("undo", json!({"id": id}));
    golden.ok("ref_log", json!({"name": "release/v1", "limit": 2}));
    golden.ok("ref_list", json!({}));

    // 6. A workspace: made, edited, diffed and committed; more of the tree written out and an
    //    edit discarded; main moves on the same file, so the rebase conflicts; resolved,
    //    continued, and landed exactly; then the listings.
    workspace_calls(golden, store.tmp(), &landed);

    // 7. The publish on main taken back, and the store verified.
    let revert = json!({"changeset": theirs, "reason": "the docs were wrong",
                        "idempotency_key": "revert-1"});
    let reverted = golden.ok("revert", revert);
    golden.name_at(&reverted, "/result/land/landed", "reverted");

    // 8. Two changes on main, landed as one group, and the store verified.
    let heads: Vec<String> = ["one", "two"]
        .into_iter()
        .map(|name| {
            let change = json!({
                "message": format!("add {name}"),
                "parent": "main",
                "changes": [{"path": format!("{name}.md"), "op": "put",
                             "content": {"inline": format!("{name}\n")}}],
            });
            let made = golden.ok("commit", change);
            golden.name_at(&made, "/result/changeset", name)
        })
        .collect();
    let group = json!({"changes": [{"head": heads[0], "idempotency_key": "group-1"},
                                   {"head": heads[1], "idempotency_key": "group-2"}]});
    let grouped = golden.ok("land_group", group);
    let grouped = golden.name_at(&grouped, "/result/head", "grouped");

    // 9. The checks main's tree describes: none, since it holds no check file; and which of them
    //    the change that landed last needs: none either, and nothing left to land.
    golden.ok("check_list", json!({}));
    golden.ok("check_lint", json!({}));
    golden.ok("check_plan", json!({"head": grouped}));

    // 10. Two release refs made at once, then moved together.
    ref_txn_calls(golden, &c1, &grouped);

    // 11. A check's result recorded and read, then the store verified.
    check_calls(golden, store, &c1);
    golden.ok("verify", json!({}));
}

/// `check_wait` over MCP (M32-4): a check no result was recorded for is `E_CHECK_PENDING`
/// (`isError`, retryable, exit 4, `details.reason` `timeout`) after one look, `timeout_s` of 0;
/// a tree that requires nothing is answered at once, its verdict `none`. No call waits on the
/// clock.
#[test]
fn mcp_check_wait_pending_is_a_retryable_error() {
    let store = Store::init();
    let checks = "version = 1\n[check.unit]\nargv = [\"true\"]\n";
    let c1 = store.commit(AGENT, ".swarmops/checks.toml", checks, None);
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );

    let pending = server.err(
        "check_wait",
        json!({"rev": "main", "timeout_s": 0}),
        "E_CHECK_PENDING",
    );
    assert_eq!(pending["error"]["exit"], 4, "{pending}");
    assert_eq!(pending["error"]["retryable"], true, "{pending}");
    assert_eq!(
        pending["error"]["details"]["reason"], "timeout",
        "{pending}"
    );
    assert_eq!(
        pending["error"]["details"]["waiting"],
        json!([{"name": "unit", "state": "missing"}]),
        "{pending}"
    );
    let call = server.call("check_wait", json!({"rev": "main", "timeout_s": 0}));
    assert_eq!(call.result["isError"], true, "{}", call.envelope);

    // A stage the file gives no check: nothing is required, the answer is the roll-up and says
    // `none`.
    let none = server.ok(
        "check_wait",
        json!({"rev": "main", "stage": "manual", "timeout_s": 0}),
    );
    assert_eq!(none["result"]["verdict"], "none", "{none}");
    server.finish_clean();
}

/// A tool that waits takes a `timeout_s` of at most 600 over MCP (M21-A4): more is
/// `E_INVALID_ARG` (`details.reason` `timeout_s`, `details.max` 600) for `queue_wait` and
/// `check_wait`, and a `check_wait` `stall_s` over a day is refused alike (`details.reason`
/// `stall_s`, `details.max` 86400), before the store is read: on a store that is not there it is still the refusal,
/// not `E_NOT_A_REPO`. The bound itself is accepted, and a wait that names no `timeout_s` is bound
/// to 60 (a look of a wait of 60 seconds that finds the result final answers at once).
#[test]
fn mcp_waits_are_bounded() {
    let store = Store::init();
    let missing = format!("{}/missing", store.tmp().to_str().unwrap());
    let mut server = Server::start(&["--repo", &missing, "--as", AGENT], &[]);
    server.initialize();
    for (tool, arguments, reason, max) in [
        (
            "queue_wait",
            json!({"entry": "q-1", "timeout_s": 601}),
            "timeout_s",
            600,
        ),
        ("check_wait", json!({"timeout_s": 601}), "timeout_s", 600),
        (
            "check_wait",
            json!({"timeout_s": u64::MAX}),
            "timeout_s",
            600,
        ),
        ("check_wait", json!({"stall_s": 86_401}), "stall_s", 86_400),
        (
            "check_wait",
            json!({"stall_s": u64::MAX}),
            "stall_s",
            86_400,
        ),
    ] {
        let refused = server.err(tool, arguments, "E_INVALID_ARG");
        let error = &refused["error"];
        assert_eq!(error["details"]["reason"], reason, "{refused}");
        assert_eq!(error["details"]["max"], max, "{refused}");
        assert_eq!(error["exit"], 2, "{refused}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains(&format!("{reason} of ")), "{message}");
        assert!(message.contains(&format!("at most {max}")), "{message}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
    }
    // At the bound the request is fine: it reaches the store, which is not there.
    server.err("check_wait", json!({"timeout_s": 600}), "E_NOT_A_REPO");
    server.err(
        "queue_wait",
        json!({"entry": "q-1", "timeout_s": 600}),
        "E_NOT_A_REPO",
    );
    // No timeout_s: the default applies, and the request is as valid as one that names it.
    server.err("check_wait", json!({}), "E_NOT_A_REPO");
    server.finish_clean();
}

/// `check_wait` over MCP names no `timeout_s`: the call is bound to 60 seconds, and the error says
/// so (`details.timeout_s` 60, not the command line's hour). `stall_s` of 0 ends the one look.
#[test]
fn mcp_check_wait_without_timeout_is_bound_to_60() {
    let store = Store::init();
    let checks = "version = 1\n[check.unit]\nargv = [\"true\"]\n";
    let c1 = store.commit(AGENT, ".swarmops/checks.toml", checks, None);
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );
    let pending = server.err(
        "check_wait",
        json!({"rev": "main", "stall_s": 0}),
        "E_CHECK_PENDING",
    );
    assert_eq!(pending["error"]["details"]["timeout_s"], 60, "{pending}");
    server.finish_clean();
}

/// Every tool's result goes through [`check_tool_result`], which checks it against the schema
/// `schema_for_all` publishes (the M21 design §2.5): sessions call each of [`TOOLS`] at least
/// once, the golden calls and the maintenance's on one store, the git remotes' on a clone of a
/// served remote.
#[test]
fn every_tool_result_goes_through_the_check() {
    // 1. The golden calls, then the maintenance's, writing nothing.
    let store = Store::init();
    let mut golden = Golden::start(&store);
    golden.initialize();
    call_the_store_tools(&mut golden, &store);
    golden.ok("gc", json!({"dry_run": true}));
    golden.ok("repair", json!({"dry_run": true}));
    golden.ok("upgrade", json!({}));
    golden.transcript();

    // 2. A clone of a served remote: the remote listed, fetched, its state read, synced, and
    //    main pushed to a branch of its own.
    let remote = GitRemote::new();
    let vars = remote.vars();
    let dir = tempfile::tempdir().expect("a temp dir");
    let into = dir.path().join("clone");
    let into = into.to_str().expect("UTF-8 temp paths");
    let url = remote.url();
    support::run(&["--as", AGENT, "clone", &url, "--into", into], &vars).ok();
    let mut server = Server::start(&["--repo", into, "--as", AGENT], &vars);
    server.initialize();
    server.ok("remote_list", json!({}));
    server.ok("fetch", json!({"remote": ORIGIN}));
    server.ok("sync_status", json!({"remote": ORIGIN}));
    server.ok("sync", json!({"remote": ORIGIN}));
    server.ok(
        "push",
        json!({"remote": ORIGIN, "source_ref": "main", "branch": "from-the-clone"}),
    );
    server.finish_clean();

    // 3. The landing queue's, on a store whose main names a check.
    let lab = crate::queue::checked_lab();
    let mut golden = Golden::start(&lab.store);
    golden.initialize();
    call_the_queue_tools(&mut golden, &lab);
    golden.transcript();

    // 4. Each tool had a checked call.
    let names = TOOLS.map(|(name, _, _)| name);
    let missing = unchecked(&names, &CHECKED.lock().unwrap());
    assert!(missing.is_empty(), "no checked call of {missing:?}");
}

/// [`every_tool_result_goes_through_the_check`]'s count catches a tool no call was checked for:
/// `repo_info` called and checked, a planted name not.
#[test]
fn a_tool_without_a_checked_call_is_caught() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    server.ok("repo_info", json!({}));
    server.finish_clean();
    let missing = unchecked(&["repo_info", "planted_tool"], &CHECKED.lock().unwrap());
    assert_eq!(missing, ["planted_tool"]);
}

/// The names of `tools` that `checked` does not hold.
fn unchecked<'a>(tools: &[&'a str], checked: &BTreeSet<String>) -> Vec<&'a str> {
    (tools.iter())
        .filter(|name| !checked.contains(**name))
        .copied()
        .collect()
}

/// The remote's name in the store.
const ORIGIN: &str = "origin";

/// The repository the remote serves.
const REMOTE_REPO: &str = "repo";

/// A git repository served over smart HTTP with two commits on `main`, and the git
/// environment a binary that reaches it runs with.
struct GitRemote {
    /// The remote's side, kept for as long as the remote serves.
    _server: GitServer,
    /// Its smart HTTP.
    http: HttpServer,
    /// git's empty `HOME` for the product's children, removed when the remote is dropped.
    _home: TempDir,
    /// The variables a binary that reaches the remote runs with.
    env: Vec<(String, String)>,
}

impl GitRemote {
    /// [`REMOTE_REPO`] served, with two commits on `main`.
    fn new() -> GitRemote {
        let server = GitServer::new();
        server.create(REMOTE_REPO);
        server.commit_on(REMOTE_REPO, "main", "first", &[("a.txt", "a\n")]);
        server.commit_on(REMOTE_REPO, "main", "second", &[("b.txt", "b\n")]);
        let http = server.http(HttpAuth::Anonymous);

        // The real git the server runs, an empty `HOME`, and no git configuration of the
        // host's.
        let home = tempfile::tempdir().expect("a temp HOME");
        let text = |path: &Path| path.to_str().expect("UTF-8 paths").to_owned();
        let env = vec![
            ("SWARMOPS_GIT".to_owned(), text(&real_git(&server))),
            ("HOME".to_owned(), text(home.path())),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ];
        GitRemote {
            _server: server,
            http,
            _home: home,
            env,
        }
    }

    /// The repository's URL.
    fn url(&self) -> String {
        self.http.url(REMOTE_REPO)
    }

    /// The variables a binary that reaches the remote runs with.
    fn vars(&self) -> Vec<(&str, &str)> {
        (self.env.iter())
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }
}

/// The real git `server` runs, as an absolute path.
fn real_git(server: &GitServer) -> PathBuf {
    let program = server.git_program();
    if program.is_absolute() {
        return program.to_path_buf();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH")
}

/// [`mcp_tool_calls_golden`]'s reads of the history: `landed`, main's log and its ancestry from
/// `c1`, a path's history, the diff from `c1`, and where the change `head` forked from main.
fn history_calls(golden: &mut Golden, [c1, head, landed]: [&str; 3]) {
    golden.ok("show", json!({"rev": landed}));
    golden.ok("log", json!({"rev": "main"}));
    golden.ok("ancestry", json!({"from": c1, "to": "main", "limit": 1}));
    golden.ok("path_history", json!({"path": "src/lib.rs"}));
    golden.ok("diff", json!({"from": c1, "to": "main", "format": "stat"}));
    let base = json!({"rev": head, "onto": "main", "limit": 1});
    golden.ok("merge_base", base);
}

/// The time the server of [`mcp_tool_calls_golden`] reads (`SWARMOPS_TEST_NOW`), a hundred seconds
/// after the result its checks record completed: the record and the wait that reads it agree on
/// the day, whatever the wall clock says.
const GOLDEN_NOW: i64 = 1_700_000_100;

/// [`mcp_tool_calls_golden`]'s checks: a result recorded on a tree whose check file names the
/// check (on `parent`), then the same record again, replayed; the roll-up read, and waited for
/// with one look (`timeout_s` 0), since the result passed.
fn check_calls(golden: &mut Golden, store: &Store, parent: &str) {
    let checked = json!({
        "message": "add a check",
        "parent": parent,
        "changes": [{"path": ".swarmops/checks.toml", "op": "put",
                     "content": {"inline": "version = 1\n[check.unit]\nargv = [\"true\"]\n"}}],
    });
    let checked = golden.ok("commit", checked);
    let checked = golden.name_at(&checked, "/result/changeset", "checked");
    swarmops_testkit::store::grant_checks(store.path(), AGENT);
    // A stated completion time: without one a repeat is a replay only within the second.
    let record = json!({"rev": checked, "check": "unit", "state": "passed", "summary": "ok",
                        "completed_at": GOLDEN_NOW - 100});
    let recorded = golden.ok("check_record", record.clone());
    golden.name_at(&recorded, "/result/record", "record");
    golden.name_at(&recorded, "/result/tree", "checked_tree");
    golden.ok("check_record", record);
    golden.ok("check_status", json!({"rev": checked}));
    // One look: the result passed, so the wait answers the roll-up at once.
    golden.ok("check_wait", json!({"rev": checked, "timeout_s": 0}));
}

/// [`mcp_tool_calls_golden`]'s transactions: `release/a` and `release/b` made at `from` in
/// one, then `release/a` moved to `to` and `release/b` deleted in another.
fn ref_txn_calls(golden: &mut Golden, from: &str, to: &str) {
    let made = json!({"moves": [{"name": "release/a", "to": from},
                                {"name": "release/b", "to": from}]});
    golden.ok("ref_txn", made);
    let moved = json!({"moves": [{"name": "release/a", "expect": from, "to": to},
                                 {"name": "release/b", "expect": from}]});
    golden.ok("ref_txn", moved);
}

/// [`mcp_tool_calls_golden`]'s workspace: every workspace tool called, on `main` at `landed`.
fn workspace_calls(golden: &mut Golden, tmp: &Path, landed: &str) {
    // 1. Made under the `src` prefix; an edit there is seen, diffed and committed.
    let dir = tmp.join("ws1");
    let path = dir.to_str().expect("UTF-8 temp paths");
    golden.ok(
        "ws_create",
        json!({"name": "ws1", "path": path, "prefixes": ["src"]}),
    );
    fs::write(dir.join("src/lib.rs"), "pub fn mine() {}\n").unwrap();
    golden.ok("ws_status", json!({"workspace": "ws1"}));
    golden.ok("ws_diff", json!({"workspace": "ws1", "format": "unified"}));
    golden.ok(
        "ws_commit",
        json!({"workspace": "ws1", "message": "mine", "status_after": "none"}),
    );

    // 2. More of the tree written out; an edit there snapshotted, then lost on purpose.
    golden.ok(
        "ws_materialize",
        json!({"workspace": "ws1", "paths": ["docs.md"]}),
    );
    fs::write(dir.join("docs.md"), "scribbles\n").unwrap();
    golden.ok("ws_snapshot", json!({"workspace": "ws1"}));
    golden.ok(
        "ws_discard",
        json!({"workspace": "ws1", "paths": ["docs.md"]}),
    );

    // 3. Main moves on the file the workspace changed: the rebase stops on a conflict.
    let theirs = json!({
        "message": "theirs",
        "parent": landed,
        "advance": "main",
        "changes": [{"path": "src/lib.rs", "op": "put", "content": {"inline": "pub fn theirs() {}\n"}}],
    });
    golden.ok("commit", theirs);
    golden.err("ws_rebase", json!({"workspace": "ws1"}), "E_CONFLICT");

    // 4. The file settled by hand, marked resolved, the rebase continued, the change landed.
    fs::write(dir.join("src/lib.rs"), "pub fn both() {}\n").unwrap();
    golden.ok(
        "ws_resolve",
        json!({"workspace": "ws1", "paths": ["src/lib.rs"]}),
    );
    golden.ok(
        "ws_rebase",
        json!({"workspace": "ws1", "action": "continue"}),
    );
    golden.ok("ws_land", json!({"workspace": "ws1", "mode": "exact"}));

    // 5. What the store lists.
    golden.ok("ws_list", json!({}));
    golden.ok("ws_info", json!({"workspace": "ws1"}));

    // 6. The workspace's checks: its tree names none, so there is nothing to run, no log to
    //    read, and no run line yet.
    golden.err("check_run", json!({"workspace": "ws1"}), "E_INVALID_ARG");
    golden.err(
        "check_log",
        json!({"workspace": "ws1", "check": "unit"}),
        "E_INVALID_ARG",
    );
    golden.ok("check_runs", json!({"workspace": "ws1"}));
}

/// `resolve_rev` is listed as a read whose description names the CLI command it stands for,
/// `swarmops resolve`, and a call gives the envelope that command prints for the same revision:
/// the full id and the kind (`ref` for exactly a ref's name, `changeset` for a `~N` walk), the
/// revision in `meta.resolved`; a revision that names nothing is `E_REV_NOT_FOUND`.
#[test]
fn the_resolve_rev_tool_lists_and_runs() {
    let store = Store::init();
    let c1 = store.commit(AGENT, "a.txt", "a", None);
    let c2 = store.commit(AGENT, "b.txt", "b", Some(&c1));
    store
        .run_as(AGENT, &["ref", "set", "main", &c2, "--create"], &[])
        .ok();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let listed = server.result("tools/list", json!({}));
    let tool = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "resolve_rev")
        .expect("resolve_rev is listed");
    let description = tool["description"].as_str().unwrap();
    assert!(description.contains("swarmops resolve"), "{description}");
    assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");

    let main = server.ok("resolve_rev", json!({"rev": "main"}));
    assert_eq!(main["result"], json!({"id": c2, "kind": "ref"}));
    assert_eq!(main["meta"]["resolved"], json!({"main": c2}));
    let back = server.ok("resolve_rev", json!({"rev": "main~1"}));
    assert_eq!(back["result"], json!({"id": c1, "kind": "changeset"}));
    assert_eq!(back["result"], store.read(&["resolve", "main~1"]).ok());
    let missing = server.err(
        "resolve_rev",
        json!({"rev": "release/none"}),
        "E_REV_NOT_FOUND",
    );
    assert_eq!(missing["error"]["details"]["rev"], "release/none");
    server.finish_clean();
}

/// A commit through the server, of every kind of content, then every read: each tool result is
/// a success envelope, the same as the CLI prints for the same request, and the CLI sees what
/// the server wrote.
#[test]
fn mcp_commit_then_read_round_trip() {
    let store = Store::init();
    let mut server = Server::start(
        &["--repo", store.path(), "--as", AGENT],
        &[("SWARMOPS_RUN_ID", "run-7")],
    );
    server.initialize();
    let c1 = commit_every_kind(&mut server, &store);
    read_every_way(&mut server, &c1);
    let c2 = commit_and_move_main(&mut server, &c1);
    the_cli_prints_the_same(&mut server, &store, &c2);
    server.finish_clean();

    // The CLI reads what the server wrote, and the store verifies clean.
    assert_eq!(store.show("main")["id"], c2.as_str());
    store.assert_clean("after the server's commits");
}

/// A first commit through `server`, of every kind of content (one of them a file in `store`'s
/// temp dir, which the server reads), and main created on it; its id.
fn commit_every_kind(server: &mut Server, store: &Store) -> String {
    let notes = store.tmp().join("notes.txt");
    fs::write(&notes, "kept on the client\n").unwrap();
    let committed = server.ok(
        "commit",
        json!({
            "message": "first commit\n\nwith a body",
            "changes": [
                {"path": "README.md", "op": "put", "content": {"inline": "# acme\n"}},
                {"path": "bin/run", "op": "put", "mode": "exec",
                 "content": {"inline": "#!/bin/sh\necho hi\n"}},
                {"path": "logo.bin", "op": "put", "content": {"base64": "AAEC/w=="}},
                {"path": "notes.txt", "op": "put", "content": {"file": notes.to_str().unwrap()}},
                {"path": "latest", "op": "put", "mode": "symlink",
                 "content": {"inline": "README.md"}},
            ],
        }),
    );
    assert_eq!(committed["result"]["files_changed"], 5, "{committed}");
    assert!(committed["result"].get("parent").is_none(), "a root commit");
    assert_eq!(committed["meta"]["repo"], store.path(), "{committed}");
    let c1 = committed["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    let created = server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );
    assert_eq!(
        created["result"],
        json!({"name": "main", "new": c1, "already_applied": false})
    );
    c1
}

/// Reads of `c1`, which main holds, through `server`: files by ref and by id prefix, text,
/// base64 and the client file's bytes, the root directory, the changeset with its attribution.
fn read_every_way(server: &mut Server, c1: &str) {
    let readme = server.ok("read_file", json!({"rev": "main", "path": "README.md"}));
    assert_eq!(readme["result"]["content"], "# acme\n");
    assert_eq!(readme["meta"]["resolved"], json!({"main": c1}));
    let logo = server.ok("read_file", json!({"rev": &c1[..12], "path": "logo.bin"}));
    assert_eq!(
        (&logo["result"]["encoding"], &logo["result"]["content"]),
        (&json!("base64"), &json!("AAEC/w=="))
    );
    let kept = server.ok("read_file", json!({"rev": "main", "path": "notes.txt"}));
    assert_eq!(kept["result"]["content"], "kept on the client\n");
    let root = server.ok("read_tree", json!({"rev": "main"}));
    let names: Vec<&str> = root["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["README.md", "bin", "latest", "logo.bin", "notes.txt"]
    );
    let shown = server.ok("show", json!({"rev": "main"}));
    assert_eq!(
        shown["result"]["author"],
        json!({"agent": AGENT, "run_id": "run-7"}),
        "the server's identity, and its run"
    );
    assert_eq!(shown["result"]["message"], "first commit\n\nwith a body");
}

/// A second commit through `server`, on main (at `c1`) by default, and main moved to it by
/// compare-and-swap; then the log, the refs, the store's description and a deep verify. Its id.
fn commit_and_move_main(server: &mut Server, c1: &str) -> String {
    let second = server.ok(
        "commit",
        json!({
            "message": "second",
            "changes": [
                {"path": "README.md", "op": "put", "content": {"inline": "# acme\n\nv2\n"}},
                {"path": "notes.txt", "op": "delete"},
            ],
        }),
    );
    assert_eq!(second["result"]["parent"], c1);
    assert_eq!(second["meta"]["resolved"], json!({"main": c1}));
    let c2 = second["result"]["changeset"].as_str().unwrap().to_owned();
    let moved = server.ok(
        "ref_set",
        json!({"name": "main", "new": c2, "expected_old": c1}),
    );
    assert_eq!(moved["result"]["old"], c1);
    let log = server.ok("log", json!({}));
    let ids: Vec<&str> = log["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [c2.as_str(), c1]);
    let refs = server.ok("ref_list", json!({}));
    assert_eq!(
        refs["result"]["refs"],
        json!([{"name": "main", "kind": "main", "target": c2, "version": 2}])
    );
    let info = server.ok("repo_info", json!({}));
    assert_eq!(
        (&info["result"]["main"], &info["result"]["changesets"]),
        (&json!(c2), &json!(2))
    );
    let verified = server.ok("verify", json!({"deep": true}));
    assert_eq!(verified["result"]["problems"], json!([]));
    assert_eq!(verified["result"]["changesets_checked"], 2);
    c2
}

/// The same requests through `server` and through the CLI on `store`, where main holds `c2`,
/// print the same envelopes, byte for byte but for the time each took; the latest revision's
/// tool results carry the same envelopes too.
fn the_cli_prints_the_same(server: &mut Server, store: &Store, c2: &str) {
    let cases: [(&str, Value, Vec<&str>); 3] = [
        (
            "read_file",
            json!({"rev": "main~1", "path": "notes.txt"}),
            vec!["cat", "main~1:notes.txt"],
        ),
        (
            "show",
            json!({"rev": c2, "max_changes": 1}),
            vec!["show", c2, "--max-changes", "1"],
        ),
        ("ref_list", json!({}), vec!["ref", "list"]),
    ];
    for (tool, arguments, cli) in cases {
        let call = server.call(tool, arguments.clone());
        let printed = store.read(&cli);
        assert_eq!(printed.exit(), 0, "{printed}");
        assert_eq!(
            without_elapsed(&call.text),
            without_elapsed(printed.stdout.trim_end()),
            "{tool}: the CLI prints the same envelope"
        );
        let latest = server.call_latest(tool, arguments);
        assert_eq!(
            without_elapsed(&latest.text),
            without_elapsed(&call.text),
            "{tool}"
        );
        assert_eq!(latest.result["resultType"], "complete", "{}", latest.result);
    }
}

/// `path_history` is a tool: its call returns the envelope that `history` prints for the same
/// request, a page at a time, and a path nothing ever touched is a tool error,
/// `E_PATH_NOT_FOUND`.
#[test]
fn the_path_history_tool_lists_and_runs() {
    let store = Store::init();
    let c1 = store.commit(AGENT, "src/lib.rs", "pub fn f() {}\n", None);
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );
    let c2 = store.commit(AGENT, "src/lib.rs", "pub fn g() {}\n", None);
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c2, "expected_old": c1}),
    );

    let page = server.ok("path_history", json!({"path": "src/lib.rs", "limit": 1}));
    assert_eq!(page["result"]["entries"][0]["changeset"], c2.as_str());
    assert_eq!(
        (&page["result"]["truncated"], &page["result"]["cursor"]),
        (&json!(true), &json!(c2))
    );
    assert_eq!(page["meta"]["resolved"], json!({"main": c2}));
    let rest = server.ok("path_history", json!({"path": "src", "cursor": c2}));
    assert_eq!(rest["result"]["entries"][0]["changeset"], c1.as_str());
    let call = server.call("path_history", json!({"path": "src/lib.rs"}));
    let printed = store.read(&["history", "main:src/lib.rs"]);
    assert_eq!(printed.exit(), 0, "{printed}");
    assert_eq!(
        without_elapsed(&call.text),
        without_elapsed(printed.stdout.trim_end()),
        "the CLI prints the same envelope"
    );
    let logged = server.ok("log", json!({"paths": ["src/lib.rs"]}));
    assert_eq!(logged["result"]["entries"].as_array().unwrap().len(), 2);

    let missing = server.err("path_history", json!({"path": "nope"}), "E_PATH_NOT_FOUND");
    assert_eq!(
        missing["error"]["details"],
        json!({"rev": "main", "path": "nope"})
    );
    server.finish_clean();
}

/// `blob_put` stores content as a blob, `blob_has` finds it among the ids it is given, and a
/// commit names it by id (`{"blob": id}`), writing no blob; the store verifies clean. A
/// `blob_put` of a client file is held to a commit's rules for one: a relative path, which the
/// server would read from its own working directory, is refused before anything is read.
#[test]
fn mcp_blob_put_then_a_commit_names_it_by_id() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let content = "stored first\n";
    let id = hash_object(ObjectKind::Blob, content.as_bytes()).to_hex();
    let put = server.ok("blob_put", json!({"content": {"inline": content}}));
    assert_eq!(
        put["result"],
        json!({"blob": id, "size": content.len(), "written": true})
    );
    let again = server.ok("blob_put", json!({"content": {"inline": content}}));
    assert_eq!(again["result"]["written"], false, "{again}");
    let unknown = hash_object(ObjectKind::Blob, b"never stored").to_hex();
    let has = server.ok("blob_has", json!({"ids": [unknown, id]}));
    assert_eq!(has["result"], json!({"present": [id]}));
    let changes = json!([{"path": "named.txt", "op": "put", "content": {"blob": id}}]);
    let commit = server.ok("commit", json!({"message": "by id", "changes": changes}));
    assert_eq!(commit["result"]["blobs_written"], 0, "{commit}");
    let c1 = commit["result"]["changeset"].as_str().unwrap().to_owned();
    let read = server.ok("read_file", json!({"rev": c1, "path": "named.txt"}));
    assert_eq!(read["result"]["content"], content);
    let relative = server.err(
        "blob_put",
        json!({"content": {"file": "notes.txt"}}),
        "E_INVALID_ARG",
    );
    assert_eq!(relative["error"]["details"], json!({"file": "notes.txt"}));
    server.finish_clean();
    store.assert_clean("after the blob and the commit that names it");
}

/// Mutations take the server's identity, from `--as`, else `SWARMOPS_AGENT` with
/// `SWARMOPS_RUN_ID`: without one, `commit`, `blob_put`, `ref_set` and `ref_delete` are each an
/// `E_IDENTITY_REQUIRED` tool error that writes nothing, in a session and in a 2026-07-28
/// request alike, and no call can supply one.
#[test]
fn mcp_mutation_without_identity_is_e_identity_required() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path()], &[]);
    server.initialize();
    let commit = json!({
        "message": "anonymous",
        "changes": [{"path": "a.txt", "op": "put", "content": {"inline": "a"}}],
    });
    let mutations = [
        ("commit", commit.clone()),
        ("blob_put", json!({"content": {"inline": "a"}})),
        (
            "ref_set",
            json!({"name": "main", "new": "main", "create": true}),
        ),
        (
            "ref_delete",
            json!({"name": "main", "expected_old": "0".repeat(64)}),
        ),
        ("undo", json!({"id": "0:00000000"})),
    ];
    // Each call is well formed, so the missing identity is what refuses it.
    for (tool, arguments) in mutations {
        let refused = server.err(tool, arguments, "E_IDENTITY_REQUIRED");
        assert_eq!(refused["error"]["exit"], 5, "{refused}");
        let hint = refused["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("--as"), "the hint names --as: {hint}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "nothing resolved");
    }
    // A 2026-07-28 request, which needs no session and is what Claude Code sends, is refused
    // alike.
    let latest = server.call_latest("commit", commit.clone()).envelope;
    assert_eq!(latest["error"]["code"], "E_IDENTITY_REQUIRED", "{latest}");
    assert_eq!(latest["error"]["exit"], 5, "{latest}");
    // An identity in the arguments is not one: the request types have no such field.
    let mut claimed = commit.clone();
    claimed["agent"] = json!(AGENT);
    claimed["as"] = json!(AGENT);
    claimed["identity"] = json!({"agent": AGENT});
    server.err("commit", claimed, "E_IDENTITY_REQUIRED");
    // Reads need none, and nothing was written.
    let info = server.ok("repo_info", json!({}));
    assert_eq!(info["result"]["changesets"], 0);
    let blob_a = hash_object(ObjectKind::Blob, b"a").to_hex();
    let has = server.ok("blob_has", json!({"ids": [blob_a]}));
    assert_eq!(has["result"], json!({"present": []}), "no blob stored");
    assert_eq!(
        server.ok("ref_list", json!({}))["result"]["refs"],
        json!([])
    );
    server.finish_clean();
    assert_eq!(store.info()["changesets"], 0);

    // SWARMOPS_AGENT names the agent when --as does not, with SWARMOPS_RUN_ID's run.
    let env = [
        ("SWARMOPS_AGENT", "human/purple"),
        ("SWARMOPS_RUN_ID", "run-9"),
    ];
    let mut server = Server::start(&["--repo", store.path()], &env);
    server.initialize();
    let id = server.ok("commit", commit.clone())["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    let shown = server.ok("show", json!({"rev": id}));
    assert_eq!(
        shown["result"]["author"],
        json!({"agent": "human/purple", "run_id": "run-9"})
    );
    server.finish_clean();
    // --as wins over SWARMOPS_AGENT, as it does for the CLI; the run is still the variable's.
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &env);
    server.initialize();
    let id = server.ok("commit", commit.clone())["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    let shown = server.ok("show", json!({"rev": id}));
    assert_eq!(
        shown["result"]["author"],
        json!({"agent": AGENT, "run_id": "run-9"})
    );
    server.finish_clean();

    // An agent name that breaks the grammar refuses every mutation, said of where it came from.
    let mut server = Server::start(&["--repo", store.path(), "--as", "Not An Agent"], &[]);
    server.initialize();
    let bad = server.err("commit", commit, "E_INVALID_ARG");
    assert_eq!(bad["error"]["details"]["source"], "--as", "{bad}");
    assert_eq!(server.ok("repo_info", json!({}))["result"]["changesets"], 2);
    server.finish_clean();
}

/// A failed operation is a tool result with `isError`, whose structured content and text are
/// the CLI's failure envelope: the `E_*` code, the exit code and retry advice of its row, the
/// details and the hint. Arguments that do not fit the request type are `E_INVALID_ARG`, and a
/// store that is not there is `E_NOT_A_REPO` on each call, the server still serving.
#[test]
fn mcp_tool_errors_carry_the_error_envelope() {
    let store = Store::init();
    let c1 = store.commit(AGENT, "src/lib.rs", "pub fn f() {}\n", None);
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );
    let c2 = store.commit(AGENT, "src/main.rs", "fn main() {}\n", None);

    let missing_rev = server.err("show", json!({"rev": "release/none"}), "E_REV_NOT_FOUND");
    assert_eq!(missing_rev["error"]["exit"], 6);
    assert_eq!(
        missing_rev["error"]["details"],
        json!({"rev": "release/none"})
    );
    let missing_path = server.err(
        "read_file",
        json!({"rev": "main", "path": "src/none.rs"}),
        "E_PATH_NOT_FOUND",
    );
    assert_eq!(
        missing_path["error"]["details"],
        json!({"rev": "main", "path": "src/none.rs"})
    );
    assert_eq!(missing_path["meta"]["resolved"], json!({"main": c1}));
    server.err(
        "read_file",
        json!({"rev": "main", "path": "src"}),
        "E_IS_DIR",
    );
    let stale = server.err(
        "ref_set",
        json!({"name": "main", "new": c2, "create": true}),
        "E_CAS_MISMATCH",
    );
    assert_eq!(
        (&stale["error"]["exit"], &stale["error"]["retryable"]),
        (&json!(4), &json!(true))
    );
    assert_eq!(
        stale["error"]["details"],
        json!({"name": "main", "actual": c1})
    );
    let zero = server.err("log", json!({"limit": 0}), "E_INVALID_ARG");
    assert_eq!(zero["error"]["exit"], 2);
    server.err(
        "commit",
        json!({"message": "m", "changes": []}),
        "E_EMPTY_COMMIT",
    );
    main_is_protected(&mut server, &c1);

    // Arguments that do not fit the tool's request type: a missing field, a wrong type, a
    // value of an enum it does not have.
    let shapes = [
        ("read_file", json!({"path": "src/lib.rs"})),
        ("read_file", json!({"rev": 7, "path": "src/lib.rs"})),
        ("show", json!({"rev": "main", "max_changes": -1})),
        (
            "commit",
            json!({"message": "m", "changes": [{"path": "a", "op": "rename"}]}),
        ),
    ];
    for (tool, arguments) in shapes {
        let refused = server.err(tool, arguments, "E_INVALID_ARG");
        let hint = refused["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("inputSchema"), "{hint}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
    }

    // The CLI prints the same failure, and the latest revision's tool result carries it too.
    let call = server.call("show", json!({"rev": "release/none"}));
    let printed = store.read(&["show", "release/none"]);
    assert_eq!(printed.exit(), 6, "{printed}");
    assert_eq!(
        without_elapsed(&call.text),
        without_elapsed(printed.stdout.trim_end())
    );
    let latest = server.call_latest("show", json!({"rev": "release/none"}));
    assert_eq!(latest.result["isError"], true);
    assert_eq!(without_elapsed(&latest.text), without_elapsed(&call.text));

    // verify finds the blob gone: E_STORE_CORRUPT, the report in details.
    let blob = hash_object(ObjectKind::Blob, b"pub fn f() {}\n");
    fs::remove_file(store.layout().object_path(blob)).unwrap();
    let corrupt = server.err("verify", json!({}), "E_STORE_CORRUPT");
    let problems = corrupt["error"]["details"]["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1, "{corrupt}");
    assert_eq!(corrupt["error"]["hint"], "swarmops verify --deep");
    server.finish_clean();

    // A store that is not there: E_NOT_A_REPO on each call, and the server serves on.
    let missing = format!("{}/missing", store.tmp().to_str().unwrap());
    let mut server = Server::start(&["--repo", &missing, "--as", AGENT], &[]);
    server.initialize();
    for tool in ["repo_info", "log"] {
        let gone = server.err(tool, json!({}), "E_NOT_A_REPO");
        assert_eq!(gone["meta"]["repo"], missing.as_str(), "{gone}");
        let hint = gone["error"]["hint"].as_str().unwrap();
        assert!(hint.starts_with("swarmops init "), "{hint}");
    }
    server.finish_clean();
    assert!(!fs::exists(&missing).unwrap(), "nothing was created");
    // No store named at all: neither --repo nor SWARMOPS_REPO.
    let mut server = Server::start(&[], &[]);
    server.initialize();
    let unnamed = server.err("repo_info", json!({}), "E_NOT_A_REPO");
    assert!(unnamed["meta"].get("repo").is_none(), "{unnamed}");
    server.finish_clean();
}

/// main, which names `c1`, is protected: a delete that expects what it names is refused all the
/// same, with `E_REF_PROTECTED` (exit 1, not retryable) naming it.
fn main_is_protected(server: &mut Server, c1: &str) {
    let protected = server.err(
        "ref_delete",
        json!({"name": "main", "expected_old": c1}),
        "E_REF_PROTECTED",
    );
    assert_eq!(
        (
            &protected["error"]["exit"],
            &protected["error"]["retryable"]
        ),
        (&json!(1), &json!(false))
    );
    assert_eq!(protected["error"]["details"], json!({"name": "main"}));
}

/// `show`'s request for `rev`'s changeset with one change at most.
fn show_req(rev: &str) -> ShowReq {
    let mut req = ShowReq::new(rev);
    req.max_changes = 1;
    req
}

/// What a call resolved is that call's alone: through the server, each tool result's
/// `meta.resolved` holds its own revisions only, a failed call's too; and two threads that
/// share one `LocalOps` never see each other's.
#[test]
fn mcp_calls_do_not_share_resolution() {
    let store = Store::init();
    let c1 = store.commit(AGENT, "a.txt", "a", None);
    let c2 = store.commit(AGENT, "b.txt", "b", Some(&c1));

    // Two threads, one LocalOps, each resolving its own revision again and again, a request
    // at a time: each request's record holds exactly the revision it named.
    let ops = LocalOps::open(Utf8Path::new(store.path())).unwrap();
    let mixed = Mutex::new(Vec::new());
    let start = Barrier::new(2);
    thread::scope(|scope| {
        for (rev, id) in [(&c1[..12], &c1), (&c2[..12], &c2)] {
            let (ops, mixed, start) = (&ops, &mixed, &start);
            scope.spawn(move || {
                start.wait();
                for _ in 0..300 {
                    let req = show_req(rev);
                    let resolved = Resolved::default();
                    assert_eq!(ops.recording(&resolved).show(req).unwrap().id, *id);
                    let resolved = resolved.take();
                    if resolved != BTreeMap::from([(rev.to_owned(), id.clone())]) {
                        mixed.lock().unwrap().push(resolved);
                    }
                }
            });
        }
    });
    // An operation called on the shared handle itself records into no request.
    let resolved = Resolved::default();
    let request = ops.recording(&resolved);
    ops.show(show_req(&c2[..12])).unwrap();
    request.show(show_req(&c1[..12])).unwrap();
    assert_eq!(
        resolved.take(),
        BTreeMap::from([(c1[..12].to_owned(), c1.clone())])
    );
    let mixed = mixed.into_inner().unwrap();
    assert!(
        mixed.is_empty(),
        "{} requests saw another's revisions, or lost their own: {:?}",
        mixed.len(),
        mixed.first()
    );
    drop(ops);

    // Through the server, one call after another.
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c2, "create": true}),
    );
    let read = server.ok("read_file", json!({"rev": "main~1", "path": "a.txt"}));
    assert_eq!(read["meta"]["resolved"], json!({"main~1": c1}));
    let show = server.ok("show", json!({"rev": &c1[..12]}));
    assert_eq!(show["meta"]["resolved"], json!({&c1[..12]: c1}));
    let stale = server.err(
        "ref_set",
        json!({"name": "main", "new": "main~1", "expected_old": c1}),
        "E_CAS_MISMATCH",
    );
    assert_eq!(
        stale["meta"]["resolved"],
        json!({"main~1": c1, c1.as_str(): c1})
    );
    let info = server.ok("repo_info", json!({}));
    assert_eq!(info["meta"]["resolved"], json!({}), "resolves nothing");
    let log = server.ok("log", json!({}));
    assert_eq!(log["meta"]["resolved"], json!({"main": c2}));
    let refs = server.ok("ref_list", json!({}));
    assert_eq!(refs["meta"]["resolved"], json!({}));
    server.finish_clean();
}

/// A ref move through the server is a compare-and-swap only when it names what it expects: the
/// server refuses an `expected_old` that is not a full changeset id with `E_INVALID_ARG`, and
/// moves nothing. A ref name or a relative revision is read when the call runs instead of
/// pinning the id the caller read, and an id prefix stops resolving once another changeset
/// shares it. With the full id the caller last read, a stale expectation is `E_CAS_MISMATCH`,
/// and the same move again finds its work done. The CLI keeps taking any revision for
/// `--expect`.
#[test]
fn mcp_compare_and_swap_needs_a_concrete_expected_id() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let first = json!({"message": "c1", "changes": [{"path": "c1", "op": "put",
                                                    "content": {"inline": "c1"}}]});
    let c1 = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );
    // Agent A builds c3 on c1 while agent B lands c2.
    let c2 = commit_on(&mut server, "c2", &c1);
    let c3 = commit_on(&mut server, "c3", &c1);
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c2, "expected_old": c1}),
    );
    vague_expectations_are_refused(&mut server, &c2, &c3);
    concrete_expectations_compare_and_swap(&mut server, &c1, &c2, &c3);
    server.finish_clean();

    // The CLI still takes a ref name for --expect, which its help warns against.
    store
        .run_as(AGENT, &["ref", "set", "release/b", &c1, "--create"], &[])
        .ok();
    let deleted = store.run_as(
        AGENT,
        &["ref", "delete", "release/b", "--expect", "release/b"],
        &[],
    );
    assert_eq!(deleted.ok()["old"], c1.as_str());
}

/// `undo` through the server: it lists as a mutation that moves refs by compare-and-swap, and
/// `op_log` as a read. It takes the id `op_log` lists and restores what that operation moved, in
/// an operation of its own that `op_log` lists under the id the response gives, for the server's
/// agent; again, it is a replay; once a later move has moved the ref, it is refused with
/// `E_CAS_MISMATCH` naming the ref, what it names and the operation, with nothing written, and its
/// hint, `swarmops op log`, is the `op_log` tool's. A request that names a number and no id is
/// `E_INVALID_ARG`.
#[test]
fn mcp_undo_is_compare_and_swap_guarded() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let listed = server.result("tools/list", json!({}));
    let tool = |name: &str| {
        listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("a {name} tool: {listed}"))
            .clone()
    };
    assert_eq!(tool("undo")["annotations"]["destructiveHint"], true);
    assert_eq!(tool("undo")["annotations"]["idempotentHint"], true);
    assert_eq!(tool("op_log")["annotations"]["readOnlyHint"], true);

    let first = json!({"message": "c1", "changes": [{"path": "c1", "op": "put",
                                                    "content": {"inline": "c1"}}]});
    let c1 = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    // A release ref: an undo never takes `main` back (the M15 design §4).
    server.ok(
        "ref_set",
        json!({"name": "release/r", "new": c1, "create": true}),
    );
    let c2 = commit_on(&mut server, "c2", &c1);
    server.ok(
        "ref_set",
        json!({"name": "release/r", "new": c2, "expected_old": c1}),
    );
    let newest = server.ok("op_log", json!({"limit": 1}));
    let moved = &newest["result"]["ops"][0];
    assert_eq!(moved["kind"], "ref_move", "{newest}");
    assert_eq!(newest["result"]["truncated"], true, "{newest}");
    let op = moved["op"].as_u64().unwrap();
    let id = moved["id"].as_str().unwrap().to_owned();
    server.err("undo", json!({"op": op}), "E_INVALID_ARG");

    let undone = server.ok("undo", json!({"id": id}));
    assert_eq!(undone["result"]["undone"], op);
    assert_eq!(undone["result"]["op"], op + 1);
    let listed = server.ok("op_log", json!({"limit": 1}));
    assert_eq!(undone["result"]["id"], listed["result"]["ops"][0]["id"]);
    assert_eq!(undone["result"]["ref_moves"][0]["actor"], AGENT, "{undone}");
    assert_eq!(
        refs_of(&mut server),
        json!([{"name": "release/r", "kind": "release", "target": c1, "version": 3}])
    );
    let again = server.ok("undo", json!({"id": id}));
    assert_eq!(again["result"]["already_applied"], true, "{again}");

    // A later move: release/r from c1 to c3. The undo of the move to c2 expects c2 there.
    let c3 = commit_on(&mut server, "c3", &c1);
    server.ok(
        "ref_set",
        json!({"name": "release/r", "new": c3, "expected_old": c1}),
    );
    let refused = server.err("undo", json!({"id": id}), "E_CAS_MISMATCH");
    assert_eq!(
        refused["error"]["details"],
        json!({"name": "release/r", "actual": c3, "op": op})
    );
    assert_eq!(refused["error"]["hint"], "swarmops op log", "{refused}");
    assert_eq!(refused["error"]["exit"], 4, "{refused}");
    assert_eq!(
        refs_of(&mut server),
        json!([{"name": "release/r", "kind": "release", "target": c3, "version": 4}])
    );
    let after = server.ok("op_log", json!({"limit": 1}));
    assert_eq!(
        after["result"]["ops"][0]["op"],
        op + 3,
        "the refused undo wrote nothing: {after}"
    );
    let past = format!("{}:00000000", op + 99);
    server.err("undo", json!({"id": past}), "E_OP_NOT_FOUND");
    server.finish_clean();
}

/// The `land` tool publishes a change committed on an older head: it merges it onto main's head
/// as one new changeset and moves main to it, as `swarmops land` does, for the server's agent;
/// `meta.resolved` names what the head and main named. Its annotations say it adds and moves
/// without destroying, and is idempotent: the same call again, with its `idempotency_key`,
/// replays the land (nothing written), and `show` and `op_log` name the land's key.
#[test]
fn mcp_land_publishes_and_reports() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let listed = server.result("tools/list", json!({}));
    let tools = listed["tools"].as_array().unwrap();
    let land = (tools.iter()).find(|tool| tool["name"] == "land").unwrap();
    assert_eq!(
        land["annotations"],
        json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true,
               "openWorldHint": false})
    );

    let first = json!({"message": "t0", "changes": [{"path": "t0", "op": "put",
                                                    "content": {"inline": "t0"}}]});
    let t0 = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": t0, "create": true}),
    );
    let head = commit_on(&mut server, "head", &t0);
    let arguments = json!({"head": head, "idempotency_key": "mcp-land-1"});
    let landed = server.ok("land", arguments.clone());
    let id = landed["result"]["landed"].as_str().unwrap().to_owned();
    assert_eq!(
        landed["result"],
        json!({"status": "landed", "landed": id, "rebased_onto": t0, "target": "main",
               "base": t0, "attempts": 1, "relocated": false, "files_changed": 1,
               "squashed_from": [head]})
    );
    let mut resolved = BTreeMap::new();
    resolved.insert(head.clone(), json!(head));
    resolved.insert("main".to_owned(), json!(t0));
    assert_eq!(landed["meta"]["resolved"], json!(resolved));
    assert_eq!(
        refs_of(&mut server),
        json!([{"name": "main", "kind": "main", "target": id, "version": 2}])
    );

    let again = server.ok("land", arguments);
    assert_eq!(again["result"]["status"], "replayed", "{again}");
    assert_eq!(again["result"]["landed"], id.as_str());
    let shown = server.ok("show", json!({"rev": id}));
    assert_eq!(shown["result"]["land_key"], "mcp-land-1");
    assert_eq!(shown["result"]["lander"], json!({"agent": AGENT}));
    let newest = server.ok("op_log", json!({"limit": 1}));
    let op = &newest["result"]["ops"][0];
    assert_eq!(op["kind"], "land", "{newest}");
    assert_eq!(op["changesets"][0]["land_key"], "mcp-land-1", "{newest}");
    assert_eq!(
        refs_of(&mut server),
        json!([{"name": "main", "kind": "main", "target": id, "version": 2}]),
        "the replay wrote nothing"
    );
    server.finish_clean();
    store.assert_clean("after the lands");
}

/// The `land` tool carries changes (the M16 design §4): it commits them on `head` and lands that
/// changeset, `C`, in one operation; `squashed_from` ends at `C`. A client file among the
/// changes names a relative path: refused before the store is called, as a commit's is; no
/// message: `E_INVALID_ARG`, `details.missing` `message`.
#[test]
fn mcp_land_with_changes_lands_in_one_op() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let first = json!({"message": "t0", "changes": [{"path": "t0", "op": "put",
                                                    "content": {"inline": "t0"}}]});
    let t0 = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": t0, "create": true}),
    );
    let ops = |server: &mut Server| {
        server.ok("op_log", json!({"limit": 10}))["result"]["ops"]
            .as_array()
            .unwrap()
            .len()
    };
    let before = ops(&mut server);

    // 1. Refused: a relative client file, then no message.
    let relative = json!({"head": t0, "message": "m", "changes": [{"path": "b", "op": "put",
                                                                  "content": {"file": "b"}}]});
    server.err("land", relative, "E_INVALID_ARG");
    let unsaid = json!({"head": t0, "changes": [{"path": "b", "op": "put",
                                                 "content": {"inline": "b"}}]});
    let refused = server.err("land", unsaid, "E_INVALID_ARG");
    assert_eq!(
        refused["error"]["details"],
        json!({"missing": "message"}),
        "{refused}"
    );

    // 2. Landed in one operation.
    let arguments = json!({"head": t0, "message": "the change", "idempotency_key": "mcp-land-2",
                           "changes": [{"path": "b", "op": "put", "content": {"inline": "b"}}]});
    let landed = server.ok("land", arguments);
    let squashed = landed["result"]["squashed_from"]
        .as_array()
        .unwrap()
        .clone();
    let made = server.ok("show", json!({"rev": squashed[0]}));
    assert_eq!(made["result"]["parents"], json!([t0]), "{made}");
    assert_eq!(ops(&mut server), before + 1);
    let newest = server.ok("op_log", json!({"limit": 1}));
    assert_eq!(newest["result"]["ops"][0]["kind"], "land", "{newest}");
    server.finish_clean();
    store.assert_clean("after the land");
}

/// A land whose change conflicts is a failed call (`isError`) whose envelope's error is
/// `E_CONFLICT` (exit 3, not retryable), with the conflict report in `details.report` and a hint
/// that reads the target's side first; nothing is recorded. `max_conflict_bytes` bounds the
/// report's texts.
#[test]
fn mcp_land_conflict_is_an_error_with_the_report() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let put = |content: &str| json!([{"path": "f", "op": "put", "content": {"inline": content}}]);
    let base = json!({"message": "t0", "changes": put("1\n2\n3\n")});
    let t0 = server.ok("commit", base)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": t0, "create": true}),
    );
    let on_t0 = |content: &str| json!({"message": content, "parent": t0, "changes": put(content)});
    let head = server.ok("commit", on_t0("1\nours\n3\n"))["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut published = on_t0("1\ntheirs\n3\n");
    published["advance"] = json!("main");
    let theirs = server.ok("commit", published)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();

    let call = server.call("land", json!({"head": head}));
    assert_eq!(call.result["isError"], true, "{}", call.envelope);
    let error = &call.envelope["error"];
    assert_eq!(
        (&error["code"], &error["exit"], &error["retryable"]),
        (&json!("E_CONFLICT"), &json!(3), &json!(false)),
        "{error}"
    );
    let report = &error["details"]["report"];
    assert_eq!(
        (&report["base"], &report["ours"], &report["theirs"]),
        (&json!(t0), &json!(head), &json!(theirs))
    );
    assert_eq!(report["kinds"], json!(["content"]));
    let file = &report["files"][0];
    assert_eq!(
        (&file["path"], &file["kind"]),
        (&json!("f"), &json!("content"))
    );
    assert_eq!(
        file["hunks"][0]["theirs"],
        json!({"first": 2, "last": 2, "text": "theirs\n"})
    );
    assert_eq!(
        (&file["theirs_changeset"], &file["theirs_agent"]),
        (&json!(theirs), &json!(AGENT))
    );
    let hint = error["hint"].as_str().unwrap();
    assert!(
        hint.starts_with(&format!("swarmops cat {theirs}:f, then ")),
        "{hint}"
    );
    assert_eq!(
        refs_of(&mut server),
        json!([{"name": "main", "kind": "main", "target": theirs, "version": 2}]),
        "nothing recorded"
    );

    let cut = server.err(
        "land",
        json!({"head": head, "max_conflict_bytes": 0}),
        "E_CONFLICT",
    );
    let cut = &cut["error"]["details"]["report"];
    assert_eq!(cut["truncated"], true, "{cut}");
    assert!(
        cut["files"][0]["hunks"][0]["theirs"].get("text").is_none(),
        "{cut}"
    );
    server.finish_clean();
}

/// A land's `resolutions` apply while the target holds each path as `against` did, so the server
/// refuses an `against` that is no full 64-hex id: a ref name or a relative revision is read when
/// the call runs, so it always matches and protects nothing, and an id prefix stops resolving once
/// another changeset shares it. Each refusal is a failed call, `E_INVALID_ARG` naming the
/// `against`, before anything is resolved; a resolution's `{"file": path}` content follows a
/// commit's rules (an absolute path). The full id resolves the conflict, and the change lands.
/// The tool's description says to resolve a conflict with resolutions.
#[test]
fn mcp_land_refuses_a_symbolic_against() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let listed = server.result("tools/list", json!({}));
    let tools = listed["tools"].as_array().unwrap();
    let land = (tools.iter()).find(|tool| tool["name"] == "land").unwrap();
    let description = land["description"].as_str().unwrap();
    assert!(
        description.contains("resolutions") && description.contains("against"),
        "{description}"
    );

    let put = |content: &str| json!([{"path": "f", "op": "put", "content": {"inline": content}}]);
    let base = json!({"message": "t0", "changes": put("1\n2\n3\n")});
    let t0 = server.ok("commit", base)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": t0, "create": true}),
    );
    let on_t0 = |content: &str| json!({"message": content, "parent": t0, "changes": put(content)});
    let head = server.ok("commit", on_t0("1\nours\n3\n"))["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut published = on_t0("1\ntheirs\n3\n");
    published["advance"] = json!("main");
    let theirs = server.ok("commit", published)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    let conflict = server.err("land", json!({"head": head}), "E_CONFLICT");
    assert_eq!(
        conflict["error"]["details"]["report"]["theirs"],
        theirs.as_str()
    );

    let resolving = |against: &str, resolution: Value| json!({"head": head, "resolutions": {"against": against, "files": {"f": resolution}}});
    for against in [
        "main".to_owned(),
        theirs[..12].to_owned(),
        format!("{theirs}~0"),
    ] {
        let arguments = resolving(&against, json!({"take": "ours"}));
        let refused = server.err("land", arguments, "E_INVALID_ARG");
        assert_eq!(
            refused["error"]["details"],
            json!({"against": against}),
            "{refused}"
        );
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("full changeset id"), "{message}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
    }
    let relative = resolving(&theirs, json!({"content": {"file": "res/f"}}));
    let refused = server.err("land", relative, "E_INVALID_ARG");
    assert_eq!(
        refused["error"]["details"],
        json!({"path": "f", "file": "res/f"}),
        "{refused}"
    );
    assert_eq!(
        refs_of(&mut server),
        json!([{"name": "main", "kind": "main", "target": theirs, "version": 2}]),
        "nothing recorded"
    );

    let landed = server.ok("land", resolving(&theirs, json!({"take": "ours"})));
    assert_eq!(
        landed["result"]["rebased_onto"],
        theirs.as_str(),
        "{landed}"
    );
    let read = server.ok("read_file", json!({"rev": "main", "path": "f"}));
    assert_eq!(read["result"]["content"], "1\nours\n3\n");
    server.finish_clean();
    store.assert_clean("after the resolved land");
}

/// `commit` with `advance` compares and swaps on its `parent`, so the server refuses it without a
/// full 64-hex `parent`: an omitted one is the ref's head when the call runs, a ref name or a
/// relative revision is read when the call runs too, instead of pinning the id the agent read,
/// and an id prefix stops resolving once another changeset shares it. Each refusal is
/// `E_INVALID_ARG` with the `advance` and the `parent` given, before anything is resolved, and
/// nothing is written; the full id publishes.
#[test]
fn mcp_commit_with_advance_needs_a_full_parent() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let first = json!({"message": "c1", "changes": [{"path": "c1", "op": "put",
                                                    "content": {"inline": "c1"}}]});
    let c1 = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": c1, "create": true}),
    );
    let changes = json!([{"path": "c2", "op": "put", "content": {"inline": "c2"}}]);
    for parent in [
        None,
        Some("main".to_owned()),
        Some(c1[..12].to_owned()),
        Some(format!("{c1}~0")),
    ] {
        let mut arguments = json!({"message": "c2", "changes": changes, "advance": "main"});
        let mut details = json!({"advance": "main"});
        if let Some(parent) = &parent {
            arguments["parent"] = json!(parent);
            details["parent"] = json!(parent);
        }
        let refused = server.err("commit", arguments, "E_INVALID_ARG");
        assert_eq!(refused["error"]["details"], details, "{refused}");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("full changeset id") && message.contains("compare-and-swap"),
            "{message}"
        );
        assert_eq!(refused["error"]["hint"], "swarmops ref list", "{refused}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
        let info = server.ok("repo_info", json!({}));
        assert_eq!(info["result"]["changesets"], 1, "{parent:?}: {info}");
    }
    commit_and_advance_main(&mut server, &c1);
    server.finish_clean();
    store.assert_clean("after the commits that advance main");
}

/// [`commit_and_move_main`] in one call: a commit on main's head `c1`, by its full id, that
/// advances main, which `result.advanced` reports; the log, the refs and the store's description
/// then show the move. The same commit against the stale `c1` records nothing:
/// `E_CAS_MISMATCH` with `committed: false`. Its id.
fn commit_and_advance_main(server: &mut Server, c1: &str) -> String {
    let arguments = json!({
        "message": "second",
        "parent": c1,
        "advance": "main",
        "changes": [{"path": "README.md", "op": "put", "content": {"inline": "# acme\n\nv2\n"}}],
    });
    let second = server.ok("commit", arguments.clone());
    let c2 = second["result"]["changeset"].as_str().unwrap().to_owned();
    assert_eq!(
        second["result"]["advanced"],
        json!({"name": "main", "old": c1, "new": c2, "already_applied": false})
    );
    assert_eq!(second["meta"]["resolved"], json!({c1: c1}));
    let log = server.ok("log", json!({}));
    let ids: Vec<&str> = log["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [c2.as_str(), c1]);
    assert_eq!(
        refs_of(server),
        json!([{"name": "main", "kind": "main", "target": c2, "version": 2}])
    );

    let stale = json!({
        "message": "third",
        "parent": c1,
        "advance": "main",
        "changes": [{"path": "README.md", "op": "put", "content": {"inline": "# acme\n\nv3\n"}}],
    });
    let lost = server.err("commit", stale, "E_CAS_MISMATCH");
    assert_eq!(
        lost["error"]["details"],
        json!({"name": "main", "actual": c2, "committed": false})
    );
    assert_eq!(lost["error"]["retryable"], true, "{lost}");
    let info = server.ok("repo_info", json!({}));
    assert_eq!(
        (&info["result"]["main"], &info["result"]["changesets"]),
        (&json!(c2), &json!(2)),
        "the lost commit recorded nothing"
    );
    c2
}

/// A `commit`'s client file is read by this server, so a relative path (which the server would
/// read from a working directory the agent cannot see: here the crate's, where `src/lib.rs`
/// exists) and a path that is this process's own stdin or stdout (the protocol's pipes, which
/// a read would block on) are refused before anything is resolved or opened, with the change
/// and the file named; the server serves on, and the store is untouched. The store's main names
/// a commit, which a commit with no parent reads once it opens the store: a refusal made after
/// that would show it resolved.
#[test]
fn a_client_file_must_be_absolute_and_not_the_servers_stdio() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let first = json!({"message": "first", "changes": [{"path": "README.md", "op": "put",
                                                       "content": {"inline": "# acme\n"}}]});
    let first = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": first, "create": true}),
    );
    for (file, why) in [
        ("src/lib.rs", "relative path"),
        ("/dev/stdin", "stdin or stdout"),
        ("/dev/stdout", "stdin or stdout"),
    ] {
        let refused = server.err(
            "commit",
            json!({
                "message": "x",
                "changes": [
                    {"path": "README.md", "op": "put", "content": {"inline": "# acme\n"}},
                    {"path": "lib.rs", "op": "put", "content": {"file": file}},
                ],
            }),
            "E_INVALID_ARG",
        );
        assert_eq!(
            refused["error"]["details"],
            json!({"index": 1, "path": "lib.rs", "file": file}),
            "{refused}"
        );
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains(why), "{file}: {message}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
        assert_eq!(server.result("ping", json!({})), json!({}));
        let info = server.ok("repo_info", json!({}));
        assert_eq!(info["result"]["changesets"], 1, "{file}: {info}");
    }
    server.finish_clean();
    store.assert_clean("after the refused commits");
}

/// A `commit`'s client file that is not a regular file (a FIFO, whose open would block until
/// something opens it for writing, a symlink to one, a device, a directory) is refused before
/// anything is resolved, opened or read, with the change and the file named; the server serves
/// on, and the store is untouched. The store's main names a commit, which a commit with no
/// parent reads once it opens the store: a refusal made after that would show it resolved.
#[test]
fn a_client_file_that_is_not_a_regular_file_is_refused_without_blocking() {
    let store = Store::init();
    let fifo = store.tmp().join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let to_fifo = store.tmp().join("to-pipe");
    std::os::unix::fs::symlink(&fifo, &to_fifo).unwrap();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let first = json!({"message": "first", "changes": [{"path": "README.md", "op": "put",
                                                       "content": {"inline": "# acme\n"}}]});
    let first = server.ok("commit", first)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned();
    server.ok(
        "ref_set",
        json!({"name": "main", "new": first, "create": true}),
    );
    for file in [
        fifo.as_path(),
        to_fifo.as_path(),
        Path::new("/dev/null"),
        store.tmp(),
    ] {
        let file = file.to_str().unwrap();
        let refused = server.err(
            "commit",
            json!({
                "message": "x",
                "changes": [
                    {"path": "README.md", "op": "put", "content": {"inline": "# acme\n"}},
                    {"path": "lib.rs", "op": "put", "content": {"file": file}},
                ],
            }),
            "E_INVALID_ARG",
        );
        assert_eq!(
            refused["error"]["details"],
            json!({"index": 1, "path": "lib.rs", "file": file}),
            "{refused}"
        );
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("not a regular file"), "{file}: {message}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
        assert_eq!(server.result("ping", json!({})), json!({}));
        let info = server.ok("repo_info", json!({}));
        assert_eq!(info["result"]["changesets"], 1, "{file}: {info}");
    }
    server.finish_clean();
    store.assert_clean("after the refused commits");
}

/// A commit whose client files declare more than 1 GiB together is refused by the sizes they
/// declare, before a byte of them is read: sixteen puts of one sparse 512 MiB file are
/// `E_TOO_LARGE` (scope `commit`) at the third, which names its change, its file and the
/// contents' size with it; the server's peak resident memory (on Linux alone, which has a file for
/// it) grows by less than 64 MiB, nothing is written, and the server serves on.
#[test]
fn a_commit_past_1_gib_of_client_files_is_refused_before_a_byte_is_read() {
    let store = Store::init();
    let half = swarmops_ops::content::MAX_CONTENT_BYTES;
    assert_eq!(2 * half, swarmops_ops::content::MAX_COMMIT_CONTENT_BYTES);
    let file = store.tmp().join("half.bin");
    fs::File::create(&file).unwrap().set_len(half).unwrap();
    let file = file.to_str().unwrap();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let changes: Vec<Value> = (0..16)
        .map(|n| json!({"path": format!("big/{n}.bin"), "op": "put", "content": {"file": file}}))
        .collect();
    #[cfg(target_os = "linux")]
    let before = server.peak_resident_kib();
    let refused = server.err(
        "commit",
        json!({"message": "m", "changes": changes}),
        "E_TOO_LARGE",
    );
    assert_eq!(
        refused["error"]["details"],
        json!({
            "index": 2, "path": "big/2.bin", "file": file,
            "size": 3 * half, "limit": 2 * half, "scope": "commit",
        }),
        "{refused}"
    );
    #[cfg(target_os = "linux")]
    let grown = server.peak_resident_kib().saturating_sub(before);
    #[cfg(target_os = "linux")]
    assert!(
        grown < 64 * 1024,
        "the server's peak resident memory grew by {grown} KiB"
    );
    assert_eq!(server.result("ping", json!({})), json!({}));
    let info = server.ok("repo_info", json!({}));
    assert_eq!(info["result"]["changesets"], 0, "{info}");
    server.finish_clean();
    store.assert_clean("after the refused commit");
}

/// A changeset committed through `server` on `parent`, putting a file named `name`; its id.
fn commit_on(server: &mut Server, name: &str, parent: &str) -> String {
    let arguments = json!({
        "message": name,
        "parent": parent,
        "changes": [{"path": name, "op": "put", "content": {"inline": name}}],
    });
    server.ok("commit", arguments)["result"]["changeset"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The refs, as `ref_list` gives them through `server`.
fn refs_of(server: &mut Server) -> Value {
    server.ok("ref_list", json!({}))["result"]["refs"].take()
}

/// With main at `c2`: agent A's move to `c3` expecting "main" would drop c2, a lost update; a
/// move to main~1 expecting "main" would move main again at every call; an id's prefix or an
/// id with ~N is resolved when the call runs too. Each is refused, nothing is resolved, and
/// main stays at `c2`.
fn vague_expectations_are_refused(server: &mut Server, c2: &str, c3: &str) {
    let held = json!([{"name": "main", "kind": "main", "target": c2, "version": 2}]);
    let refused = [
        (
            "ref_set",
            json!({"name": "main", "new": c3, "expected_old": "main"}),
        ),
        (
            "ref_set",
            json!({"name": "main", "new": "main~1", "expected_old": "main"}),
        ),
        (
            "ref_set",
            json!({"name": "main", "new": c3, "expected_old": "main~1"}),
        ),
        (
            "ref_set",
            json!({"name": "main", "new": c3, "expected_old": &c2[..12]}),
        ),
        (
            "ref_set",
            json!({"name": "main", "new": c3, "expected_old": format!("{c2}~0")}),
        ),
        (
            "ref_delete",
            json!({"name": "main", "expected_old": "main"}),
        ),
        (
            "ref_delete",
            json!({"name": "main", "expected_old": &c2[..12]}),
        ),
    ];
    for (tool, arguments) in refused {
        let refused = server.err(tool, arguments.clone(), "E_INVALID_ARG");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("full changeset id") && message.contains("compare-and-swap"),
            "{message}"
        );
        assert_eq!(
            refused["error"]["details"],
            json!({"name": "main", "expected_old": arguments["expected_old"]}),
            "{refused}"
        );
        assert_eq!(refused["error"]["hint"], "swarmops ref list", "{refused}");
        assert_eq!(refused["meta"]["resolved"], json!({}), "{refused}");
        assert_eq!(refs_of(server), held, "{tool} {arguments}");
    }
}

/// With main at `c2` and `c3` built on `c1`: the full id main holds moves it, and the same move
/// again finds its work done, as does a move to the target main holds; a stale full id is
/// `E_CAS_MISMATCH`; `main~1` with a concrete expectation is `E_REF_PROTECTED` on main and
/// moves a release ref back; a delete by full id deletes, and again finds the ref gone.
fn concrete_expectations_compare_and_swap(server: &mut Server, c1: &str, c2: &str, c3: &str) {
    let c4 = commit_on(server, "c4", c2);
    let set = json!({"name": "main", "new": c4, "expected_old": c2});
    let moved = server.ok("ref_set", set.clone());
    assert_eq!(moved["result"]["already_applied"], false);
    let again = server.ok("ref_set", set);
    assert_eq!(again["result"]["already_applied"], true);
    // A move to the target it expects, which main holds, is a replay too, whatever it says: the
    // version below has not moved since.
    for _ in 0..2 {
        let still = server.ok(
            "ref_set",
            json!({"name": "main", "new": c4, "expected_old": c4}),
        );
        assert_eq!(
            still["result"],
            json!({"name": "main", "old": c4, "new": c4, "already_applied": true})
        );
    }
    let stale = server.err(
        "ref_set",
        json!({"name": "main", "new": c3, "expected_old": c1}),
        "E_CAS_MISMATCH",
    );
    assert_eq!(
        stale["error"]["details"],
        json!({"name": "main", "actual": c4})
    );
    assert_eq!(
        refs_of(server),
        json!([{"name": "main", "kind": "main", "target": c4, "version": 3}])
    );
    // main never moves back (the M15 design §4): refused, nothing written.
    let refused = server.err(
        "ref_set",
        json!({"name": "main", "new": "main~1", "expected_old": c4}),
        "E_REF_PROTECTED",
    );
    assert_eq!(
        refused["error"]["details"],
        json!({"name": "main", "changeset": c4, "target": c2}),
        "{refused}"
    );
    assert_eq!(
        refs_of(server),
        json!([{"name": "main", "kind": "main", "target": c4, "version": 3}])
    );
    // A release ref moves back.
    server.ok(
        "ref_set",
        json!({"name": "release/a", "new": c4, "create": true}),
    );
    let back = json!({"name": "release/a", "new": "release/a~1", "expected_old": c4});
    server.ok("ref_set", back.clone());
    server.err("ref_set", back, "E_CAS_MISMATCH");
    assert_eq!(
        refs_of(server),
        json!([
            {"name": "main", "kind": "main", "target": c4, "version": 3},
            {"name": "release/a", "kind": "release", "target": c2, "version": 2},
        ])
    );
    let delete = json!({"name": "release/a", "expected_old": c2});
    let deleted = server.ok("ref_delete", delete.clone());
    assert_eq!(deleted["result"]["already_applied"], false);
    let gone = server.ok("ref_delete", delete);
    assert_eq!(gone["result"]["already_applied"], true);
}

/// A command line that `swarmops mcp` refuses starts no server, and its envelope goes to
/// stderr, since stdout belongs to the protocol; the exit code is the error's. Every other
/// command still prints such an envelope on stdout.
#[test]
fn mcp_startup_failures_go_to_stderr() {
    let cases: [Startup<'_>; 3] = [
        (&["mcp", "--no-such-flag"], &[]),
        (&["mcp", "extra"], &[]),
        (&["mcp"], &[("SWARMOPS_FORMAT", "yaml")]),
    ];
    for (args, env) in cases {
        let run = support::run(args, env);
        assert!(
            run.stdout.is_empty(),
            "{args:?} {env:?}: nothing on stdout, not {:?}",
            run.stdout
        );
        assert_eq!(run.exit(), 2, "{args:?} {env:?}");
        let envelope: Value = serde_json::from_str(run.stderr.trim_end())
            .unwrap_or_else(|e| panic!("one envelope on stderr ({e}): {}", run.stderr));
        assert_eq!(
            (&envelope["op"], &envelope["error"]["code"]),
            (&json!("mcp"), &json!("E_INVALID_ARG")),
            "{}",
            run.stderr
        );
    }
    let run = support::run(&["info", "--no-such-flag"], &[]);
    assert!(run.stderr.is_empty(), "{run}");
    assert_eq!(run.exit(), 2);
    let envelope: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(envelope["error"]["code"], "E_INVALID_ARG");
}

/// What is not a valid request gets a JSON-RPC error, and the server serves on: malformed
/// JSON, a batch, a message without the 2.0 shape, an unknown method or tool, params that do
/// not fit, a request that names no version before any `initialize`, and a version not served.
/// Notifications and stray responses get no answer, and stdout carries nothing but responses.
#[test]
fn mcp_rejects_unknown_methods_and_bad_json() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);

    malformed_messages_are_refused(&mut server);
    requests_before_initialize_are_refused(&mut server);

    // Notifications, known or not, and responses from the client get no answer.
    server.send(&json!({"jsonrpc": "2.0", "method": "notifications/frobnicated"}));
    server.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                        "params": {"requestId": 1}}),
    );
    server.send(&json!({"jsonrpc": "2.0", "id": 99, "result": {}}));
    server.send_line(b"");
    server.send_line(b"   ");

    server.initialize();
    // In the session, a request that names its revision in _meta is the session's.
    let claimed = json!({"_meta": {"io.modelcontextprotocol/protocolVersion": PREVIOUS}});
    assert_eq!(
        server.result("tools/list", claimed)["tools"]
            .as_array()
            .unwrap()
            .len(),
        TOOLS.len()
    );
    server.error("frobnicate", json!({}), METHOD_NOT_FOUND);
    let unknown = server.error(
        "tools/call",
        json!({"name": "rm_rf", "arguments": {}}),
        INVALID_PARAMS,
    );
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap()
            .contains("rm_rf"),
        "{unknown}"
    );
    server.error("tools/call", json!({"arguments": {}}), INVALID_PARAMS);
    server.error(
        "tools/call",
        json!({"name": "show", "arguments": ["main"]}),
        INVALID_PARAMS,
    );
    server.error("tools/list", json!({"cursor": "page-2"}), INVALID_PARAMS);
    server.error(
        "tools/call",
        json!({"name": "rm_rf", "arguments": {}, "_meta": latest_meta()}),
        INVALID_PARAMS,
    );

    // Still serving: the last request answers, and stdout held nothing but the replies read.
    assert_eq!(server.result("ping", json!({})), json!({}));
    let (status, stderr) = server.finish();
    assert!(status.success(), "{status}: {stderr}");
    assert!(
        stderr.contains("not a request"),
        "the stray response is reported on stderr: {stderr}"
    );
}

/// Messages that are not valid requests, sent to `server`: unreadable lines, batches and other
/// values that are not one object, ids that are not strings or integers (each answered without
/// an id, which MCP allows for an id that could not be read and its schema types as an optional
/// string or integer), objects without the 2.0 shape, and params that are not an object.
fn malformed_messages_are_refused(server: &mut Server) {
    server.send_line(b"this is not json");
    server.reply_error(None, PARSE_ERROR);
    server.send_line(b"{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"ping\"");
    server.reply_error(None, PARSE_ERROR);
    server.send_line(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"\xff\"}");
    server.reply_error(None, PARSE_ERROR);
    server.send(&json!([{"jsonrpc": "2.0", "id": 1, "method": "ping"}]));
    server.reply_error(None, INVALID_REQUEST);
    server.send(&json!("ping"));
    server.reply_error(None, INVALID_REQUEST);
    // An id is a string or an integer.
    for id in [
        json!(null),
        json!(1.5),
        json!(2.0),
        json!({}),
        json!([1]),
        json!(true),
    ] {
        server.send(&json!({"jsonrpc": "2.0", "id": id, "method": "ping"}));
        server.reply_error(None, INVALID_REQUEST);
    }
    assert_eq!(
        server.request_with_id(&json!(-7), "ping")["result"],
        json!({})
    );
    assert_eq!(
        server.request_with_id(&json!("x"), "ping")["result"],
        json!({})
    );
    server.send(&json!({"jsonrpc": "2.0", "id": 2}));
    server.reply_error(Some(&json!(2)), INVALID_REQUEST);
    server.send(&json!({"jsonrpc": "1.0", "id": 3, "method": "ping"}));
    server.reply_error(Some(&json!(3)), INVALID_REQUEST);
    server.send(&json!({"id": "four", "method": "ping"}));
    server.reply_error(Some(&json!("four")), INVALID_REQUEST);
    server.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "ping", "params": [1]}));
    server.reply_error(Some(&json!(5)), INVALID_PARAMS);
}

/// Requests that `server`, with no session open, cannot serve: a ping is answered, but a request
/// that names no version in `_meta` has no rules to go by, one that names a revision with a
/// handshake is told to send `initialize` first, and the latest revision's requests are
/// refused for a version not served, a `_meta` without the client's capabilities, or a method
/// that revision does not have.
fn requests_before_initialize_are_refused(server: &mut Server) {
    assert_eq!(server.result("ping", json!({})), json!({}));
    for version in [PREVIOUS, EARLIEST] {
        let meta = json!({
            "io.modelcontextprotocol/protocolVersion": version,
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        for method in ["tools/list", "ping"] {
            let early = server.error(method, json!({"_meta": meta}), UNSUPPORTED_PROTOCOL_VERSION);
            assert_eq!(
                early["error"]["data"],
                json!({"supported": SUPPORTED, "requested": version}),
                "{early}"
            );
            let message = early["error"]["message"].as_str().unwrap();
            assert!(message.contains("initialize"), "{message}");
        }
    }
    let early = server.error("tools/list", json!({}), INVALID_PARAMS);
    assert!(
        early["error"]["message"]
            .as_str()
            .unwrap()
            .contains("io.modelcontextprotocol/protocolVersion"),
        "{early}"
    );
    // The latest revision's requests: a version it does not serve, a _meta without the client
    // capabilities that revision requires, a method that revision does not have.
    let future = json!({
        "io.modelcontextprotocol/protocolVersion": "2099-01-01",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let unsupported = server.error(
        "tools/list",
        json!({"_meta": future}),
        UNSUPPORTED_PROTOCOL_VERSION,
    );
    assert_eq!(
        unsupported["error"]["data"],
        json!({"supported": SUPPORTED, "requested": "2099-01-01"})
    );
    let no_capabilities = json!({"io.modelcontextprotocol/protocolVersion": LATEST});
    server.error(
        "tools/list",
        json!({"_meta": no_capabilities}),
        INVALID_PARAMS,
    );
    server.error("ping", json!({"_meta": latest_meta()}), METHOD_NOT_FOUND);
    server.error(
        "frobnicate",
        json!({"_meta": latest_meta()}),
        METHOD_NOT_FOUND,
    );
}

/// A message line is read only as far as the server serves it, and what else it holds costs the
/// server no memory beyond the line's own bytes, however much a JSON value of it would take: a
/// batch, an id that is neither a string nor an integer, a member the server does not read (of a
/// request, of its `params`, of a notification's, of a response the client sends) and a field
/// that a tool's request type does not know. Each line holds the same array of half a million
/// objects of one member, 3.5 MiB, which a JSON value holds in many times as many bytes; each line
/// is answered as it would be without the array, the server serves on, and its peak resident
/// memory (on Linux alone, which has a file for it) grows by less than four times the longest
/// line, and 16 MiB. Read as their request type, a tool's arguments that name a field of it twice
/// are `E_INVALID_ARG`, as a change list that does is in the CLI.
#[test]
fn a_line_is_read_only_as_far_as_the_server_serves_it() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    #[cfg(target_os = "linux")]
    let before = server.peak_resident_kib();
    let filler = format!("[{}{{\"\":0}}]", "{\"\":0},".repeat((1 << 19) - 1));
    let batch = filler.clone();
    let id = format!(r#"{{"jsonrpc":"2.0","id":{filler},"method":"ping"}}"#);
    let unread = format!(r#"{{"jsonrpc":"2.0","id":"unread","method":"ping","x":{filler}}}"#);
    let params =
        format!(r#"{{"jsonrpc":"2.0","id":"params","method":"ping","params":{{"x":{filler}}}}}"#);
    let arguments = format!(
        r#"{{"jsonrpc":"2.0","id":"arguments","method":"tools/call","params":{{"name":"repo_info","arguments":{{"x":{filler}}}}}}}"#
    );
    let notification =
        format!(r#"{{"jsonrpc":"2.0","method":"notifications/x","params":{{"x":{filler}}}}}"#);
    let response = format!(r#"{{"jsonrpc":"2.0","id":9,"result":{filler}}}"#);
    #[cfg(target_os = "linux")]
    let lines = [
        &batch,
        &id,
        &unread,
        &params,
        &arguments,
        &notification,
        &response,
    ];
    #[cfg(target_os = "linux")]
    let longest = lines.iter().map(|line| line.len()).max().unwrap();

    // A batch, and an id that is neither a string nor an integer: refused, without an id.
    for line in [&batch, &id] {
        server.send_line(line.as_bytes());
        server.reply_error(None, INVALID_REQUEST);
    }
    // Members the server does not read, of a request and of its params: the request is answered.
    for (line, id) in [(&unread, "unread"), (&params, "params")] {
        server.send_line(line.as_bytes());
        assert_eq!(
            server.reply(),
            json!({"jsonrpc": "2.0", "id": id, "result": {}})
        );
    }
    // A field that the tool's request type does not know: the call runs.
    server.send_line(arguments.as_bytes());
    let mut reply = server.reply();
    assert_eq!(reply["id"], "arguments", "{reply}");
    let call = check_tool_result("repo_info", reply["result"].take());
    assert_eq!(call.envelope["ok"], true, "{}", call.envelope);
    // A notification's params, and a response from the client: no answer, and the next request
    // is answered.
    server.send_line(notification.as_bytes());
    server.send_line(response.as_bytes());
    assert_eq!(server.result("ping", json!({})), json!({}));

    #[cfg(target_os = "linux")]
    let grown = server.peak_resident_kib().saturating_sub(before);
    #[cfg(target_os = "linux")]
    let line_kib = u64::try_from(longest / 1024).unwrap();
    #[cfg(target_os = "linux")]
    assert!(
        grown < 4 * line_kib + 16 * 1024,
        "the server's peak resident memory grew by {grown} KiB for lines of at most {line_kib} KiB"
    );
    server.send_line(
        br#"{"jsonrpc":"2.0","id":"twice","method":"tools/call","params":{"name":"read_file","arguments":{"rev":"main","path":"a","rev":"main"}}}"#,
    );
    let mut reply = server.reply();
    assert_eq!(reply["id"], "twice", "{reply}");
    let twice = check_tool_result("read_file", reply["result"].take());
    assert_eq!(
        twice.envelope["error"]["code"], "E_INVALID_ARG",
        "{}",
        twice.envelope
    );
    let message = twice.envelope["error"]["message"].as_str().unwrap();
    assert!(message.contains("duplicate field `rev`"), "{message}");
    let (status, stderr) = server.finish();
    assert!(status.success(), "{status}: {stderr}");
    assert!(
        stderr.contains("not a request"),
        "the response is reported on stderr: {stderr}"
    );
}

/// The `diff` tool: listed with `DiffReq`'s schema standing alone as a plain object, as a read,
/// its description asking for small pages; a call returns the envelope the CLI prints for the
/// same request, with both revisions in `meta.resolved`.
#[test]
fn the_diff_tool_lists_and_runs() {
    let store = Store::init();
    let mut server = Server::start(&["--repo", store.path(), "--as", AGENT], &[]);
    server.initialize();
    let listed = server.result("tools/list", json!({}));
    let tool = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "diff")
        .expect("a diff tool")
        .clone();
    check_tool("diff", "DiffReq", &tool, &schema_for_all());
    let top: BTreeSet<&str> = tool["inputSchema"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let plain = BTreeSet::from([
        "$schema",
        "title",
        "description",
        "type",
        "properties",
        "required",
    ]);
    assert!(top.is_subset(&plain), "{top:?}");
    let description = tool["description"].as_str().unwrap();
    assert!(
        description.contains("cursor") && description.contains("32768"),
        "{description}"
    );

    let commit = |server: &mut Server, parent: Option<&str>, content: &str| {
        let mut arguments = json!({
            "message": "m",
            "changes": [{"path": "f.txt", "op": "put", "content": {"inline": content}}],
        });
        if let Some(parent) = parent {
            arguments["parent"] = json!(parent);
        }
        let committed = server.ok("commit", arguments);
        committed["result"]["changeset"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let c1 = commit(&mut server, None, "one\n");
    let c2 = commit(&mut server, Some(&c1), "two\n");
    let diffed = server.ok("diff", json!({"from": c1, "to": c2, "format": "stat"}));
    assert_eq!(
        diffed["result"]["files"],
        json!([{"path": "f.txt", "status": "modified", "binary": false,
                "insertions": 1, "deletions": 1}])
    );
    let (k1, k2) = (c1.as_str(), c2.as_str());
    assert_eq!(diffed["meta"]["resolved"], json!({k1: c1, k2: c2}));
    let call = server.call("diff", json!({"from": c1, "to": c2, "format": "unified"}));
    let printed = store.read(&["diff", &c1, &c2, "--format", "unified"]);
    assert_eq!(printed.exit(), 0, "{printed}");
    assert_eq!(
        without_elapsed(&call.text),
        without_elapsed(printed.stdout.trim_end()),
        "the CLI prints the same envelope"
    );
    server.finish_clean();
}

// ---------------------------------------------------------------------------------------------
// The client end.
// ---------------------------------------------------------------------------------------------

/// A running `swarmops mcp`, and the client end of its stdio: requests written to its stdin a
/// line each, replies read from its stdout a line each. Dropped, it is killed if it still runs,
/// and reaped either way.
pub(crate) struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    /// The lines the server writes on stdout, as a thread reads them.
    stdout: Receiver<String>,
    /// The thread that reads stdout to its end, line by line, into [`Server::stdout`].
    stdout_reader: Option<JoinHandle<()>>,
    /// The thread that reads stderr to its end.
    stderr: Option<JoinHandle<Vec<u8>>>,
    /// The id of the last request sent.
    last_id: u64,
}

/// One tool result, checked: the result itself, its structured content (an envelope), and its
/// text block.
pub(crate) struct ToolCall {
    pub(crate) result: Value,
    pub(crate) envelope: Value,
    pub(crate) text: String,
}

impl Server {
    /// `swarmops mcp`, then `args`, with the order check on, no login file and no curl
    /// (`support::isolate`), `env` set and no other `SWARMOPS_*` variable.
    pub(crate) fn start(args: &[&str], env: &[(&str, &str)]) -> Server {
        Server::start_with(Command::new(support::BIN), args, env)
    }

    /// [`Server::start`], with `cwd` as the server's working directory.
    pub(crate) fn start_in(args: &[&str], env: &[(&str, &str)], cwd: &Path) -> Server {
        let mut command = Command::new(support::BIN);
        command.current_dir(cwd);
        Server::start_with(command, args, env)
    }

    /// Starts `command`, the binary, as [`Server::start`] describes.
    fn start_with(mut command: Command, args: &[&str], env: &[(&str, &str)]) -> Server {
        command.arg("mcp").args(args);
        for name in support::swarmops_vars() {
            command.env_remove(name);
        }
        support::isolate(&mut command);
        command.env(swarmops_store::ORDER_CHECK_ENV, "1");
        command
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("start swarmops mcp");
        let stdout = child.stdout.take().expect("a piped stdout");
        let (lines, stdout_lines) = mpsc::channel();
        let stdout_reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if lines.send(line).is_err() {
                    break;
                }
            }
        });
        let mut stderr = child.stderr.take().expect("a piped stderr");
        let stderr = thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        });
        Server {
            stdin: child.stdin.take(),
            child,
            stdout: stdout_lines,
            stdout_reader: Some(stdout_reader),
            stderr: Some(stderr),
            last_id: 0,
        }
    }

    /// Writes `line` and a line break to the server's stdin.
    fn send_line(&mut self, line: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin
            .write_all(line)
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .expect("write to the server");
    }

    /// The server's pid.
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Writes `message` as one line.
    pub(crate) fn send(&mut self, message: &Value) {
        self.send_line(message.to_string().as_bytes());
    }

    /// The next line the server writes, within [`REPLY_TIMEOUT`]: it must be one JSON-RPC
    /// response, never a request or a notification of the server's own.
    pub(crate) fn reply(&mut self) -> Value {
        let line = self
            .stdout
            .recv_timeout(REPLY_TIMEOUT)
            .unwrap_or_else(|e| panic!("no reply within {REPLY_TIMEOUT:?}: {e}"));
        let reply: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout carries JSON-RPC only, not {line:?}: {e}"));
        assert_eq!(reply["jsonrpc"], "2.0", "a JSON-RPC 2.0 message: {line}");
        assert!(
            reply.get("method").is_none(),
            "the server sends no requests or notifications: {line}"
        );
        assert_ne!(
            reply.get("result").is_some(),
            reply.get("error").is_some(),
            "a response holds a result or an error: {line}"
        );
        if let Some(error) = reply.get("error") {
            assert!(error["code"].is_i64(), "{line}");
            let message = error["message"].as_str().expect("an error message");
            assert!(!message.is_empty(), "{line}");
        }
        reply
    }

    /// The next reply, which must be an error with `code`, answering request `id` (`None`: a
    /// message whose id could not be read, answered without one).
    fn reply_error(&mut self, id: Option<&Value>, code: i64) -> Value {
        let reply = self.reply();
        assert_eq!(reply["error"]["code"], code, "{reply}");
        assert_eq!(reply.get("id"), id, "{reply}");
        reply
    }

    /// Sends request `method` without params under `id`, which the reply must carry: the
    /// reply.
    fn request_with_id(&mut self, id: &Value, method: &str) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method}));
        let reply = self.reply();
        assert_eq!(reply["id"], *id, "{reply}");
        reply
    }

    /// Sends request `method` with `params` under a fresh id; its response.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.last_id += 1;
        let id = self.last_id;
        let mut request = json!({"jsonrpc": "2.0", "id": id, "method": method});
        request["params"] = params;
        self.send(&request);
        let reply = self.reply();
        assert_eq!(reply["id"], id, "the reply answers the request: {reply}");
        reply
    }

    /// The result of request `method`, which must succeed.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let mut reply = self.request(method, params);
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].take()
    }

    /// The reply to request `method`, which must fail with JSON-RPC error `code`.
    fn error(&mut self, method: &str, params: Value, code: i64) -> Value {
        let reply = self.request(method, params);
        assert_eq!(reply["error"]["code"], code, "{method}: {reply}");
        reply
    }

    /// Opens a 2025-11-25 session: `initialize` and its result, then the initialized
    /// notification.
    pub(crate) fn initialize(&mut self) -> Value {
        let init = self.result(
            "initialize",
            json!({"protocolVersion": PREVIOUS, "capabilities": {}, "clientInfo": client_info()}),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        init
    }

    /// `tools/call` of `tool` with `arguments`, in the session `initialize` opened: the tool
    /// result, checked ([`check_tool_result`]).
    pub(crate) fn call(&mut self, tool: &str, arguments: Value) -> ToolCall {
        let mut params = json!({"name": tool});
        params["arguments"] = arguments;
        let result = self.result("tools/call", params);
        assert!(result.get("resultType").is_none(), "2025-11-25: {result}");
        check_tool_result(tool, result)
    }

    /// [`Server::call`] as a request of the latest revision.
    fn call_latest(&mut self, tool: &str, arguments: Value) -> ToolCall {
        let mut params = json!({"name": tool, "_meta": latest_meta()});
        params["arguments"] = arguments;
        let result = self.result("tools/call", params);
        assert_eq!(result["resultType"], "complete", "{result}");
        assert_eq!(
            result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "swarmops",
            "{result}"
        );
        check_tool_result(tool, result)
    }

    /// The envelope of a call of `tool` that must succeed.
    pub(crate) fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let call = self.call(tool, arguments);
        assert_eq!(call.envelope["ok"], true, "{tool}: {}", call.envelope);
        call.envelope
    }

    /// The envelope of a call of `tool` that must fail with `code`.
    fn err(&mut self, tool: &str, arguments: Value, code: &str) -> Value {
        let call = self.call(tool, arguments);
        assert_eq!(
            call.envelope["error"]["code"], code,
            "{tool}: {}",
            call.envelope
        );
        call.envelope
    }

    /// Closes the server's stdin and waits, within [`REPLY_TIMEOUT`], for it to exit: its exit
    /// status and what it wrote on stderr. It must write nothing more on stdout.
    pub(crate) fn finish(mut self) -> (ExitStatus, String) {
        drop(self.stdin.take());
        let deadline = Instant::now() + REPLY_TIMEOUT;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("look whether it exited") {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "still running {REPLY_TIMEOUT:?} after its stdin closed"
            );
            thread::sleep(Duration::from_millis(1));
        };
        let stderr = self.stderr.take().expect("finished once");
        let stderr = String::from_utf8_lossy(&stderr.join().expect("read stderr")).into_owned();
        // The server has exited, so its stdout is at its end: once the reader has read every
        // line it wrote, nothing it wrote can be missed.
        let reader = self.stdout_reader.take().expect("finished once");
        reader.join().expect("read stdout");
        let rest: Vec<String> = self.stdout.try_iter().collect();
        assert!(
            rest.is_empty(),
            "unread lines on stdout: {rest:?}; stderr: {stderr}"
        );
        (status, stderr)
    }

    /// [`Server::finish`], which must end in exit 0 with nothing on stderr.
    pub(crate) fn finish_clean(self) {
        let (status, stderr) = self.finish();
        assert!(status.success(), "{status}: {stderr}");
        assert_eq!(stderr, "", "nothing on stderr");
    }

    /// The server's peak resident memory (`VmHWM` in its `/proc/<pid>/status`, a file only Linux
    /// has), in KiB.
    #[cfg(target_os = "linux")]
    fn peak_resident_kib(&self) -> u64 {
        let status = fs::read_to_string(format!("/proc/{}/status", self.child.id()))
            .expect("the server's /proc/<pid>/status");
        (status.lines())
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|value| value.trim().strip_suffix("kB")?.trim().parse().ok())
            .expect("VmHWM in the server's /proc/<pid>/status")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // An error is a server reaped already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `_meta` of a request of the latest revision.
fn latest_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": LATEST,
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": client_info(),
    })
}

/// Who the tests say the client is.
fn client_info() -> Value {
    json!({"name": "swarmops-tests", "version": "0"})
}

/// The tools whose results [`check_tool_result`] checked in this test process.
static CHECKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Checks a tool result of `tool`: one text block, whose text is the structured content, an
/// envelope that keeps the contract (see [`check_envelope`]), and `isError` exactly when the
/// envelope is a failure's.
fn check_tool_result(tool: &str, mut result: Value) -> ToolCall {
    let content = result["content"].as_array().expect("a content array");
    let [block] = &content[..] else {
        panic!("one content block: {result}");
    };
    assert_eq!(block["type"], "text", "{result}");
    let text = block["text"].as_str().expect("a text block").to_owned();
    assert!(!text.contains('\n'), "one compact line: {text}");
    let envelope = result["structuredContent"].take();
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("the text is JSON"),
        envelope,
        "the text block is the structured content"
    );
    result["structuredContent"] = envelope.clone();
    check_envelope(tool, &envelope);
    check_schema(tool, &envelope);
    assert_eq!(result["isError"], envelope["ok"] == false, "{result}");
    ToolCall {
        result,
        envelope,
        text,
    }
}

/// [`check_tool_result`] for another file's client: the result's envelope, checked.
pub(crate) fn checked_envelope(tool: &str, result: Value) -> Value {
    check_tool_result(tool, result).envelope
}

/// Checks an envelope of `tool` against the schema `schema_for_all` publishes: the whole of it
/// against `Envelope`'s, and a success's `result` against the response type [`TOOLS`] gives
/// the tool; then counts the tool as checked ([`CHECKED`]).
fn check_schema(tool: &str, envelope: &Value) {
    static ALL: OnceLock<Value> = OnceLock::new();
    let all = ALL.get_or_init(schema_for_all);
    let (_, _, response) = TOOLS
        .iter()
        .find(|(name, _, _)| *name == tool)
        .unwrap_or_else(|| panic!("{tool}: not in TOOLS"));

    // 1. The envelope, then a success's result, every error kept.
    let mut errors = schema_check::check(all, "Envelope", envelope)
        .err()
        .unwrap_or_default();
    if envelope["ok"] == true {
        let result = schema_check::check(all, response, &envelope["result"]);
        let result = result.err().unwrap_or_default();
        errors.extend(result.iter().map(|error| format!("/result{error}")));
    }
    assert!(
        errors.is_empty(),
        "{tool}: the envelope breaks its schema:\n{}\n{envelope}",
        errors.join("\n")
    );

    // 2. Counted.
    CHECKED.lock().unwrap().insert(tool.to_owned());
}

/// Checks an envelope of `tool` against the contract, as the CLI tests check the CLI's: `ok`
/// with a `result` and no `error`, or a failure with an `error` whose `exit` and `retryable`
/// are its code's row of the table, and no `result`; `api` 1, `op` the tool, and `meta`.
fn check_envelope(tool: &str, envelope: &Value) {
    assert_eq!(envelope["api"], 1, "{envelope}");
    assert_eq!(envelope["op"], tool, "{envelope}");
    assert!(envelope["meta"]["elapsed_ms"].is_u64(), "{envelope}");
    assert!(envelope["meta"]["resolved"].is_object(), "{envelope}");
    assert_eq!(envelope["meta"]["auth"], "trust", "{envelope}");
    if envelope["ok"] == true {
        assert!(envelope.get("result").is_some(), "{envelope}");
        assert!(envelope.get("error").is_none(), "{envelope}");
        return;
    }
    assert_eq!(envelope["ok"], false, "{envelope}");
    assert!(envelope.get("result").is_none(), "{envelope}");
    let error = &envelope["error"];
    let code = ErrorCode::ALL
        .iter()
        .find(|code| error["code"] == code.as_str())
        .unwrap_or_else(|| panic!("a known code: {envelope}"));
    assert_eq!(error["exit"], code.exit(), "{envelope}");
    assert_eq!(error["retryable"], code.retryable(), "{envelope}");
    assert!(error["message"].is_string(), "{envelope}");
    assert!(error["details"].is_object(), "{envelope}");
    assert!(
        error["hint"].is_string() || error["hint"].is_null(),
        "{envelope}"
    );
}

/// Checks the tool `name` lists: its request type's schema (`request`, as `schema_for_all`
/// gives it in `all`) standing alone, with no references; a title, a one-line description, and
/// the annotations of what it does to the store; and for `read_file` alone, the `_meta` that
/// raises the size of a result Claude Code keeps in the conversation to 200,000 characters.
fn check_tool(name: &str, request: &str, tool: &Value, all: &Value) {
    let keys: BTreeSet<&str> = tool
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut expected =
        BTreeSet::from(["name", "title", "description", "inputSchema", "annotations"]);
    if name == "read_file" {
        expected.insert("_meta");
        assert_eq!(
            tool["_meta"],
            json!({"anthropic/maxResultSizeChars": 200_000}),
            "{tool}"
        );
    }
    assert_eq!(keys, expected, "{tool}");
    for field in ["title", "description"] {
        let text = tool[field].as_str().unwrap();
        assert!(!text.is_empty() && !text.contains('\n'), "{name}: {text:?}");
    }
    let schema = &tool["inputSchema"];
    let original = &all[request];
    assert_eq!(schema["type"], "object", "{name}");
    assert_eq!(schema["title"], request, "{name}");
    assert_eq!(schema["$schema"], original["$schema"], "{name}");
    assert_eq!(schema["description"], original["description"], "{name}");
    assert_eq!(schema["required"], original["required"], "{name}");
    let fields = |schema: &Value| -> Vec<String> {
        schema["properties"]
            .as_object()
            .map_or_default(|properties| properties.keys().cloned().collect())
    };
    assert_eq!(fields(schema), fields(original), "{name}");
    assert_no_references(name, schema);
    let (read_only, destructive, idempotent, open_world) = match name {
        // A run of the checks (M31) is a run of its own each time, its logs beside the others.
        // A check record (M32-2) adds a record; the same record again is a replay, but a
        // record of its own time is another, as a commit without a key is.
        "commit" | "rebase" | "blob_put" | "ws_commit" | "check_run" | "queue_enqueue"
        | "check_record" => (false, false, false, false),
        // A land, a revert and a group land, and the workspaces' that find their work done when
        // run again (M5).
        "land" | "revert" | "land_group" | "ws_create" | "ws_rebase" | "ws_resolve" | "ws_land"
        | "ws_materialize" | "ws_snapshot" => (false, false, true, false),
        // A workspace's discard (M5) overwrites edits as these overwrite refs, and the
        // maintenance (M6) removes or replaces store files; run again, each finds its work done.
        // A queue's withdraw removes an entry; run again, it finds it removed.
        "ref_set" | "ref_delete" | "ref_txn" | "undo" | "ws_discard" | "gc" | "repair"
        | "upgrade" | "queue_withdraw" => (false, true, true, false),
        // The git remotes' (M13): a fetch or a push run again moves nothing new; a sync run
        // again after the remote moved lands again; all three reach the remote.
        "fetch" | "push" => (false, false, true, true),
        "sync" => (false, false, false, true),
        _ => (true, false, true, false),
    };
    assert_eq!(
        tool["annotations"],
        json!({
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": idempotent,
            "openWorldHint": open_world,
        }),
        "{name}"
    );
}

/// Asserts that `schema` holds no `$ref` and no `$defs` anywhere: it stands alone.
fn assert_no_references(name: &str, schema: &Value) {
    match schema {
        Value::Object(map) => {
            for key in ["$ref", "$defs", "definitions"] {
                assert!(!map.contains_key(key), "{name}: {key} in {schema}");
            }
            map.values()
                .for_each(|inner| assert_no_references(name, inner));
        }
        Value::Array(items) => items
            .iter()
            .for_each(|inner| assert_no_references(name, inner)),
        _ => {}
    }
}

/// Asserts a 2026-07-28 result's caching fields: a freshness in milliseconds, and a scope.
fn assert_cacheable(result: &Value) {
    assert!(result["ttlMs"].is_u64(), "{result}");
    assert_eq!(result["cacheScope"], "public", "{result}");
}

/// `result`'s server version, which every release bumps and no contract rests on, checked
/// against this build's and replaced by `[version]`, for a snapshot.
fn pin_server_version(result: &mut Value) {
    let server_info = &mut result["_meta"]["io.modelcontextprotocol/serverInfo"];
    assert_eq!(
        server_info["version"],
        env!("CARGO_PKG_VERSION"),
        "{server_info}"
    );
    server_info["version"] = json!("[version]");
}

/// `text`, an envelope as printed, with the number of its `elapsed_ms` replaced by 0: the one
/// field two runs of the same request differ in.
fn without_elapsed(text: &str) -> String {
    let key = "\"elapsed_ms\":";
    let at = text
        .find(key)
        .map(|at| at + key.len())
        .expect("an elapsed_ms");
    let digits = text[at..].bytes().take_while(u8::is_ascii_digit).count();
    format!("{}0{}", &text[..at], &text[at + digits..])
}

// ---------------------------------------------------------------------------------------------
// Golden transcripts.
// ---------------------------------------------------------------------------------------------

/// The keys whose numbers are times or durations, replaced by `[<key>]` in snapshots.
const TIME_KEYS: [&str; 6] = [
    "elapsed_ms",
    "created_at",
    "enqueued_at",
    "secs",
    "at",
    "age_s",
];

/// A server whose exchange a golden snapshot pins: the command line that started it, then each
/// message the client sent (`request`) with the server's reply (`response`, none for a
/// notification), with what changes from run to run replaced by stable names: ids as `[c1]` or
/// `[id3]`, the temp dir as `[tmp]`, times and `elapsed_ms` by their key, the server's version
/// as `[version]`.
struct Golden {
    server: Server,
    /// The command line after `swarmops`.
    args: String,
    steps: Vec<Value>,
    names: Names,
}

impl Golden {
    /// `swarmops mcp --repo <store> --as AGENT`.
    fn start(store: &Store) -> Golden {
        Golden::start_with(store, &[])
    }

    /// [`Golden::start`], the server's environment having `env` as well.
    fn start_with(store: &Store, env: &[(&str, &str)]) -> Golden {
        let args = ["--repo", store.path(), "--as", AGENT];
        let server = Server::start(&args, env);

        // The words have no character a shell would read, so they join as they are.
        let plain = |arg: &&str| {
            arg.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        };
        assert!(args.iter().all(plain), "{args:?}");

        let mut names = Names::default();
        names.add(store.tmp().to_str().expect("UTF-8 temp paths"), "[tmp]");
        Golden {
            server,
            args: format!("mcp {}", args.join(" ")),
            steps: Vec::new(),
            names,
        }
    }

    /// Sends request `method` with `params`: its reply, recorded with the request.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let reply = self.server.request(method, params.clone());
        let mut sent = json!({
            "jsonrpc": "2.0",
            "id": self.server.last_id,
            "method": method,
        });
        sent["params"] = params;
        self.steps
            .push(json!({"request": sent, "response": reply.clone()}));
        reply
    }

    /// Opens a 2025-11-25 session, as [`Server::initialize`] does, the server's version pinned.
    fn initialize(&mut self) {
        let params =
            json!({"protocolVersion": PREVIOUS, "capabilities": {}, "clientInfo": client_info()});
        let init = self.request("initialize", params);
        assert_eq!(init["result"]["protocolVersion"], PREVIOUS, "{init}");

        // The version every release bumps, which no contract rests on.
        let step = self.steps.last_mut().expect("the step just recorded");
        let version = &mut step["response"]["result"]["serverInfo"]["version"];
        assert_eq!(*version, env!("CARGO_PKG_VERSION"), "{init}");
        *version = json!("[version]");

        // The notification, which gets no reply.
        let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.server.send(&initialized);
        self.steps.push(json!({"request": initialized}));
    }

    /// The envelope of a `tools/call` of `tool`, which must succeed.
    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let mut params = json!({"name": tool});
        params["arguments"] = arguments;
        let reply = self.request("tools/call", params);
        let call = check_tool_result(tool, reply["result"].clone());
        assert_eq!(call.envelope["ok"], true, "{tool}: {}", call.envelope);
        call.envelope
    }

    /// The envelope of a `tools/call` of `tool`, which must fail with `code`.
    fn err(&mut self, tool: &str, arguments: Value, code: &str) -> Value {
        let mut params = json!({"name": tool});
        params["arguments"] = arguments;
        let reply = self.request("tools/call", params);
        let call = check_tool_result(tool, reply["result"].clone());
        assert_eq!(
            call.envelope["error"]["code"], code,
            "{tool}: {}",
            call.envelope
        );
        call.envelope
    }

    /// Names the string at `pointer` in `envelope` `[name]`; the string.
    fn name_at(&mut self, envelope: &Value, pointer: &str, name: &str) -> String {
        let value = envelope
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("no string at {pointer}: {envelope}"))
            .to_owned();
        self.names.add(&value, &format!("[{name}]"));
        value
    }

    /// Ends the session cleanly; the transcript, redacted: `{args, steps}`.
    fn transcript(mut self) -> Value {
        self.server.finish_clean();
        let mut steps = self.names.redact(Value::Array(self.steps));
        sort_result_texts(&mut steps);
        json!({"args": self.names.redact_str(&self.args), "steps": steps})
    }
}

/// Writes each tool result's text block again with its members in the order of their redacted
/// names. The text is the envelope as the server printed it, its `meta.resolved` members in the
/// order of the ids they stand for, which differs from run to run: a call that resolves several
/// revisions (the workspace tools do) would otherwise give a snapshot that changes with them.
fn sort_result_texts(steps: &mut Value) {
    for step in steps.as_array_mut().into_iter().flatten() {
        let Some(blocks) = step["response"]["result"]["content"].as_array_mut() else {
            continue;
        };
        for block in blocks {
            let Some(text) = block["text"].as_str() else {
                continue;
            };
            let Ok(envelope) = serde_json::from_str::<Value>(text) else {
                continue;
            };
            block["text"] = Value::String(envelope.to_string());
        }
    }
}

/// What changes from run to run, and the stable names that replace it in snapshots, as the CLI
/// tests' transcripts name it.
#[derive(Default)]
pub(crate) struct Names {
    /// Each value a test named, and its name.
    named: Vec<(String, String)>,
    /// Hex runs of 32 or more digits no test named, in the order they were met: `[id<n>]`.
    found: Vec<String>,
}

impl Names {
    /// Names `value` `name` wherever it is met.
    pub(crate) fn add(&mut self, value: &str, name: &str) {
        assert!(!value.is_empty(), "name {name} stands for nothing");
        self.named.push((value.to_owned(), name.to_owned()));

        // Longest first, so that an id is replaced before a prefix of it.
        self.named
            .sort_by_key(|(value, _)| std::cmp::Reverse(value.len()));
    }

    /// `json` with each string and key redacted ([`Names::redact_str`]) and each time key's
    /// number replaced by `[<key>]`.
    pub(crate) fn redact(&mut self, json: Value) -> Value {
        match json {
            Value::String(text) => Value::String(self.redact_str(&text)),
            Value::Array(items) => {
                Value::Array(items.into_iter().map(|j| self.redact(j)).collect())
            }
            Value::Object(members) => {
                let members = members.into_iter().map(|(key, value)| {
                    let value = match value {
                        Value::Number(_) if TIME_KEYS.contains(&key.as_str()) => {
                            Value::String(format!("[{key}]"))
                        }
                        value => self.redact(value),
                    };
                    (self.redact_str(&key), value)
                });
                Value::Object(members.collect())
            }
            other => other,
        }
    }

    /// `text` with each named value replaced by its name, each time key's number in JSON text (a
    /// tool result's text block) by `"[<key>]"`, each other operation id's checksum by `[crc]`,
    /// then each other run of 32 or more lowercase hex digits by `[id<n>]`.
    fn redact_str(&mut self, text: &str) -> String {
        // 1. Named values, times and checksums.
        let mut text = text.to_owned();
        for (value, name) in &self.named {
            text = text.replace(value.as_str(), name);
        }
        for key in TIME_KEYS {
            text = redact_number(&text, key);
        }
        text = support::redact_crcs(&text);

        // 2. Hex runs: each new one numbered in the order met.
        let mut out = String::with_capacity(text.len());
        let mut run = String::new();
        for c in text.chars().chain(std::iter::once('\0')) {
            if c.is_ascii_digit() || ('a'..='f').contains(&c) {
                run.push(c);
                continue;
            }
            if run.len() >= 32 {
                let n = if let Some(at) = self.found.iter().position(|seen| *seen == run) {
                    at + 1
                } else {
                    self.found.push(run.clone());
                    self.found.len()
                };
                let _ = write!(out, "[id{n}]");
            } else {
                out.push_str(&run);
            }
            run.clear();
            if c != '\0' {
                out.push(c);
            }
        }
        out
    }
}

/// `text`, compact JSON, with the number of each `"<key>":` replaced by `"[<key>]"`: for example
/// `"elapsed_ms":3` becomes `"elapsed_ms":"[elapsed_ms]"`.
fn redact_number(text: &str, key: &str) -> String {
    let pattern = format!("\"{key}\":");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(&pattern) {
        let after = at + pattern.len();
        let digits = rest[after..].bytes().take_while(u8::is_ascii_digit).count();
        out.push_str(&rest[..after]);

        // A key whose value is no number stays as it is.
        if digits == 0 {
            rest = &rest[after..];
            continue;
        }
        let _ = write!(out, "\"[{key}]\"");
        rest = &rest[after + digits..];
    }
    out.push_str(rest);
    out
}
