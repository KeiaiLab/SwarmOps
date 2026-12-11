//! `docs/reference/limits.md`: every limit of the contract, with the constant that sets it, its
//! value and unit, the commands that enforce it and the error a request past it gets; the bounds
//! a response keeps without an error; the paging defaults; the bounds the JSON Schema states; and,
//! apart, internal values that are not part of the contract.
//!
//! ```text
//! CONTRACT, BOUNDS (checked against the code) ─┬─▶ limits.md
//! DEFAULTS (checked against clap and schema) ──┤
//! schema_for_all ──────────────────────────────┤   Bounds in the JSON Schema
//! INTERNAL (checked against the code) ─────────┤   Internal values
//! notes/limits.md ─────────────────────────────┘   Details
//! ```
//!
//! A value is the constant's own where the constant is public, and otherwise the value its
//! declaration in the source gives: `values_match_the_code` reads each declaration and fails when
//! the value here is not its value.

use std::fmt::Write as _;
use std::fs;

use serde_json::Value;
use swarmops_api::ErrorCode;
use swarmops_core::bytes;

use super::command_page::{self, file_name};
use super::pages::{GENERATED, Page, all_leaves, cell, paragraphs, reference_dir, slug, trim_end};

/// The page's name in `docs/reference/`.
pub(super) const FILE: &str = "limits.md";

/// The hand-written note spliced under `## Details`, in `docs/reference/`.
const NOTE: &str = "notes/limits.md";

/// The schema-types page, which the schema bounds link to.
const SCHEMA_TYPES: &str = "schema-types.md";

/// The error cell of a contract limit that git enforces itself, with no SwarmOps error.
const NO_ERROR: &str = "git's own";

/// One binary unit of bytes: a kibibyte.
const KIB: u64 = 1024;

/// What a value counts.
#[derive(Clone, Copy)]
enum Unit {
    /// Bytes, shown also in KiB, MiB or GiB when a whole number of them.
    Bytes,
    /// Seconds.
    Seconds,
    /// Milliseconds.
    Millis,
    /// Things of one kind, by their plural: `levels`, `attempts`.
    Count(&'static str),
}

/// Where a row's value comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The public constant itself, read by this code.
    Code,
    /// The declaration in the source, which the test evaluates: the constant is private.
    Declared,
}

/// A constant: its path, its source file (from the repository root), its declaration as the
/// source writes it, and its value.
struct Constant {
    path: &'static str,
    file: &'static str,
    decl: &'static str,
    value: fn() -> u64,
    origin: Origin,
}

impl Constant {
    /// Its value.
    fn value(&self) -> u64 {
        (self.value)()
    }
}

/// A limit: its name, its constant and unit, the commands that enforce it, the errors a request
/// past it gets (none for a bound that cuts a response short instead), and what it bounds.
struct Limit {
    name: &'static str,
    constant: Constant,
    unit: Unit,
    commands: &'static [&'static str],
    errors: &'static [ErrorCode],
    what: &'static str,
}

/// A paging default: the request type and field it fills, the constant, the command and the
/// flag that sets it on the command line (none when the command has no flag).
struct DefaultRow {
    request: &'static str,
    field: &'static str,
    constant: Constant,
    unit: Unit,
    command: &'static str,
    flag: Option<&'static str>,
}

/// A constant whose value this code reads.
const fn code(
    path: &'static str,
    file: &'static str,
    decl: &'static str,
    value: fn() -> u64,
) -> Constant {
    Constant {
        path,
        file,
        decl,
        value,
        origin: Origin::Code,
    }
}

/// A private constant, whose value its declaration gives.
const fn declared(
    path: &'static str,
    file: &'static str,
    decl: &'static str,
    value: fn() -> u64,
) -> Constant {
    Constant {
        path,
        file,
        decl,
        value,
        origin: Origin::Declared,
    }
}

/// The file that declares the paging defaults.
const API: &str = "crates/swarmops-api/src/ops.rs";

/// The file that declares the check file's limits (M30).
const CHECK: &str = "crates/swarmops-ops/src/check.rs";

/// The file that declares the plan of a change's checks and its bounds (M30-4).
const CHECK_PLAN: &str = "crates/swarmops-ops/src/check/plan.rs";

/// The file that declares the lint of a tree's checks and its bound (M30-16).
const CHECK_LINT: &str = "crates/swarmops-ops/src/check/lint.rs";

/// The file that declares the environment a check gets (M31).
const CHECK_ENV: &str = "crates/swarmops-ops/src/check/env.rs";

/// The file that declares a check's log and its bounds (M31).
const CHECK_LOG: &str = "crates/swarmops-ops/src/check/log.rs";

/// The file that declares a run of the checks (M31).
const CHECK_RUN: &str = "crates/swarmops-ops/src/check/run.rs";

/// The file that declares the check log's request (M31).
const CHECK_API: &str = "crates/swarmops-api/src/check.rs";

/// The file that declares the reader of a check's log (M31).
const CHECK_FOLLOW: &str = "crates/swarmops-ops/src/check/follow.rs";

/// The file that declares the run lines' limits (M31-11).
const CHECK_LINES: &str = "crates/swarmops-ops/src/check/lines.rs";

/// The file that declares shadow selection's bound (M31-20).
const CHECK_SELECTION: &str = "crates/swarmops-ops/src/check/selection.rs";

/// The file that declares the process runner's values.
const WS_RUN: &str = "crates/swarmops-ws/src/run.rs";

/// A paging default of `command`'s `flag`, filling `request`'s `field`.
const fn paged(
    request: &'static str,
    field: &'static str,
    constant: Constant,
    unit: Unit,
    command: &'static str,
    flag: Option<&'static str>,
) -> DefaultRow {
    DefaultRow {
        request,
        field,
        constant,
        unit,
        command,
        flag,
    }
}

/// An internal value: no command enforces it, and no request gets an error of it.
const fn internal_value(
    name: &'static str,
    constant: Constant,
    unit: Unit,
    what: &'static str,
) -> Limit {
    Limit {
        name,
        constant,
        unit,
        commands: &[],
        errors: &[],
        what,
    }
}

// ---- The tables ----

/// The limits a request is refused past, with the error it gets.
static CONTRACT: [Limit; 57] = [
    Limit {
        name: "Request text",
        constant: code(
            "swarmops_ops::content::MAX_REQUEST_BYTES",
            "crates/swarmops-ops/src/content.rs",
            "pub const MAX_REQUEST_BYTES: u64 = 64 << 20;",
            || swarmops_ops::content::MAX_REQUEST_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["commit", "land", "mcp"],
        errors: &[ErrorCode::TooLarge],
        what: "The text of a request that a client reads: `commit`'s `--changes` file or \
                   stdin, `land`'s `--resolve` file, and each message line `mcp` reads. The \
                   command line refuses it before parsing it, with `details.scope` `request`; \
                   `mcp` answers a longer line with a JSON-RPC Invalid Request without an `id`, \
                   and reads on at the next line.",
    },
    Limit {
        name: "One content",
        constant: code(
            "swarmops_ops::content::MAX_CONTENT_BYTES",
            "crates/swarmops-ops/src/content.rs",
            "pub const MAX_CONTENT_BYTES: u64 = swarmops_store::MAX_OBJECT_LEN;",
            || swarmops_ops::content::MAX_CONTENT_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["commit", "land", "blob put"],
        errors: &[ErrorCode::TooLarge],
        what: "One put's content, inline, base64 (by the bytes it decodes to) or a file, in \
                   a commit's change list, a land's resolutions or a `blob put`: the most an \
                   object of the store holds. It is measured before it is converted, with \
                   `details.scope` `put`; a blob named by id counts nothing.",
    },
    Limit {
        name: "A commit's contents",
        constant: code(
            "swarmops_ops::content::MAX_COMMIT_CONTENT_BYTES",
            "crates/swarmops-ops/src/content.rs",
            "pub const MAX_COMMIT_CONTENT_BYTES: u64 = 1 << 30;",
            || swarmops_ops::content::MAX_COMMIT_CONTENT_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["commit", "land"],
        errors: &[ErrorCode::TooLarge],
        what: "The contents of a commit's change list together, or of a land's \
                   resolutions, with `details.scope` `commit`. The sizes the contents declare \
                   are checked before any file is read; a blob named by id counts nothing.",
    },
    Limit {
        name: "An object",
        constant: code(
            "swarmops_store::MAX_OBJECT_LEN",
            "crates/swarmops-store/src/fs_objects.rs",
            "pub const MAX_OBJECT_LEN: u64 = 512 << 20;",
            || swarmops_store::MAX_OBJECT_LEN,
        ),
        unit: Unit::Bytes,
        commands: &["commit"],
        errors: &[ErrorCode::TooLarge],
        what: "An object's payload in the store, with `details.store_limit` \
                   `object_bytes`: a commit's tree or changeset object past it, since a put's \
                   content is refused at the same size first.",
    },
    Limit {
        name: "Tree depth",
        constant: code(
            "swarmops_api::MAX_TREE_DEPTH",
            "crates/swarmops-api/src/ops.rs",
            "pub const MAX_TREE_DEPTH: u32 = 64;",
            || u64::from(swarmops_api::MAX_TREE_DEPTH),
        ),
        unit: Unit::Count("levels"),
        commands: &["ls"],
        errors: &[ErrorCode::InvalidArg],
        what: "How many levels `ls --depth` (`read_tree`'s `depth`) lists below a \
                   directory: 1 to this many, with `details.depth`.",
    },
    Limit {
        name: "Land attempts",
        constant: code(
            "swarmops_api::MAX_LAND_ATTEMPTS",
            "crates/swarmops-api/src/ops.rs",
            "pub const MAX_LAND_ATTEMPTS: u32 = 32;",
            || u64::from(swarmops_api::MAX_LAND_ATTEMPTS),
        ),
        unit: Unit::Count("attempts"),
        commands: &["land"],
        errors: &[ErrorCode::InvalidArg],
        what: "`land --max-attempts` (`max_attempts`): 1 to this many, checked before \
                   anything is resolved or read, with `details.max_attempts`.",
    },
    Limit {
        name: "Land key",
        constant: declared(
            "swarmops_ops::local::MAX_LAND_KEY",
            "crates/swarmops-ops/src/local.rs",
            "const MAX_LAND_KEY: usize = 64;",
            || 64,
        ),
        unit: Unit::Count("characters"),
        commands: &["land"],
        errors: &[ErrorCode::InvalidArg],
        what: "`land --key` (`idempotency_key`): 1 to this many ASCII letters, digits and \
                   `-`, a uuid v7 or a changeset id's 64 hex digits, with \
                   `details.idempotency_key`.",
    },
    Limit {
        name: "Agent name",
        constant: declared(
            "swarmops_api::identity::MAX_AGENT_LEN",
            "crates/swarmops-api/src/identity.rs",
            "const MAX_AGENT_LEN: usize = 255;",
            || 255,
        ),
        unit: Unit::Bytes,
        commands: &[
            "whoami",
            "commit",
            "land",
            "land-group",
            "queue enqueue",
            "queue withdraw",
            "check record",
            "rebase",
            "revert",
            "blob put",
            "ref set",
            "ref delete",
            "ref txn",
            "op undo",
            "git import",
            "clone",
            "ws create",
            "sync",
            "mcp",
            "serve",
        ],
        errors: &[ErrorCode::InvalidArg],
        what: "The agent name of `--as` or `SWARMOPS_AGENT`, `<family>/<instance>`, which a \
                   ref move records with a one-byte length. `details.source` names where the \
                   name came from.",
    },
    Limit {
        name: "Ref name",
        constant: declared(
            "swarmops_store::meta::refs::MAX_NAME_LEN",
            "crates/swarmops-store/src/meta/refs.rs",
            "const MAX_NAME_LEN: usize = 255;",
            || 255,
        ),
        unit: Unit::Bytes,
        commands: &[
            "commit",
            "land",
            "ref set",
            "ref delete",
            "ref txn",
            "git import",
            "git export",
        ],
        errors: &[ErrorCode::RefNameInvalid],
        what: "A ref's name, `main` or `release/<x>`, which a ref move records with a \
                   one-byte length: `commit --advance`, `land --target`, `ref set`, `ref \
                   delete`, `ref txn --move`, `git import --into` and `git export --ref`.",
    },
    Limit {
        name: "Repository name",
        constant: declared(
            "swarmops_repo::repo::MAX_NAME_LEN",
            "crates/swarmops-repo/src/repo.rs",
            "const MAX_NAME_LEN: usize = 255;",
            || 255,
        ),
        unit: Unit::Bytes,
        commands: &["init"],
        errors: &[ErrorCode::InvalidArg],
        what: "`init --name`, refused before anything is created, with \
                   `details.store_limit` `repo_name_bytes`.",
    },
    Limit {
        name: "Access file",
        constant: code(
            "swarmops_ops::serve::access::MAX_ACCESS_BYTES",
            "crates/swarmops-ops/src/serve/access.rs",
            "pub const MAX_ACCESS_BYTES: u64 = 1 << 20;",
            || swarmops_ops::serve::access::MAX_ACCESS_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["serve"],
        errors: &[ErrorCode::PolicyDenied],
        what: "A store's `access.toml`, which `serve` reads on every connection: a longer one \
                   is invalid, and every request is refused with `details.reason` \
                   `access_file_invalid`.",
    },
    Limit {
        name: "Push size",
        constant: code(
            "swarmops_ops::serve::receive::MAX_PUSH_BYTES",
            "crates/swarmops-ops/src/serve/receive.rs",
            "pub const MAX_PUSH_BYTES: u64 = 2 << 30;",
            || swarmops_ops::serve::receive::MAX_PUSH_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["serve"],
        errors: &[],
        what: "The pack one push to `serve` may send, git's `receive.maxInputSize`: git \
                   refuses a longer one itself, before any ref moves.",
    },
    Limit {
        name: "Push commands",
        constant: code(
            "swarmops_ops::serve::hook::MAX_PUSH_COMMANDS",
            "crates/swarmops-ops/src/serve/hook.rs",
            "pub const MAX_PUSH_COMMANDS: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::serve::hook::MAX_PUSH_COMMANDS),
        ),
        unit: Unit::Count("commands"),
        commands: &["serve"],
        errors: &[ErrorCode::InvalidArg],
        what: "The refs one push to `serve` may update: past it, every command of the push is \
                   refused (`ng`), and no ref moves.",
    },
    Limit {
        name: "Revert range",
        constant: code(
            "swarmops_repo::MAX_REVERT_CHANGESETS",
            "crates/swarmops-repo/src/revert.rs",
            "pub const MAX_REVERT_CHANGESETS: usize = 256;",
            || bytes::to_u64(swarmops_repo::MAX_REVERT_CHANGESETS),
        ),
        unit: Unit::Count("changesets"),
        commands: &["revert"],
        errors: &[ErrorCode::TooLarge],
        what: "The changesets one `revert` takes back, from `--since` (`since`) to its \
                   changeset: a longer range is refused before anything is written, with \
                   `details.max_changesets`.",
    },
    Limit {
        name: "Revert reason",
        constant: code(
            "swarmops_repo::MAX_REVERT_REASON_BYTES",
            "crates/swarmops-repo/src/revert.rs",
            "pub const MAX_REVERT_REASON_BYTES: usize = 4096;",
            || bytes::to_u64(swarmops_repo::MAX_REVERT_REASON_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["revert"],
        errors: &[ErrorCode::InvalidArg],
        what: "`revert --reason` (`reason`): 1 to this many bytes, checked before anything is \
                   resolved or read, with `details.reason_bytes`.",
    },
    Limit {
        name: "Land check changes",
        constant: code(
            "swarmops_repo::land::MAX_GROUP_CHANGES",
            "crates/swarmops-repo/src/land/plan.rs",
            "pub const MAX_GROUP_CHANGES: usize = 32;",
            || bytes::to_u64(swarmops_repo::land::MAX_GROUP_CHANGES),
        ),
        unit: Unit::Count("changes"),
        commands: &["land-check"],
        errors: &[ErrorCode::TooLarge],
        what: "The changes one `land-check` (`changes`) plans in order: more are refused \
                   before anything is resolved or read, with `details.max_changes`; none is \
                   `E_INVALID_ARG`.",
    },
    Limit {
        name: "Group land changes",
        constant: code(
            "swarmops_repo::land::MAX_GROUP_CHANGES",
            "crates/swarmops-repo/src/land/plan.rs",
            "pub const MAX_GROUP_CHANGES: usize = 32;",
            || bytes::to_u64(swarmops_repo::land::MAX_GROUP_CHANGES),
        ),
        unit: Unit::Count("changes"),
        commands: &["land-group"],
        errors: &[ErrorCode::TooLarge],
        what: "The changes one `land-group` (`changes`) lands in order as one operation: more \
                   are refused before anything is resolved or read, with \
                   `details.max_changes`; none is `E_INVALID_ARG`.",
    },
    Limit {
        name: "Ref transaction moves",
        constant: code(
            "swarmops_api::MAX_REF_TXN_MOVES",
            "crates/swarmops-api/src/ops.rs",
            "pub const MAX_REF_TXN_MOVES: usize = 64;",
            || bytes::to_u64(swarmops_api::MAX_REF_TXN_MOVES),
        ),
        unit: Unit::Count("moves"),
        commands: &["ref txn"],
        errors: &[ErrorCode::TooLarge],
        what: "The refs one `ref txn` (`moves`) moves as one operation: more are refused \
                   before anything is resolved or read, with `details.max_moves`; none is \
                   `E_INVALID_ARG`.",
    },
    Limit {
        name: "Check file",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_FILE_BYTES",
            CHECK,
            "pub const MAX_CHECK_FILE_BYTES: u64 = 1 << 20;",
            || swarmops_ops::check::MAX_CHECK_FILE_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "A tree's `.swarmops/checks.toml`: a longer one is refused by its size, not \
                   read, with `details.reason` `too_large`, `bytes` and `limit`.",
    },
    Limit {
        name: "Checks of a file",
        constant: code(
            "swarmops_ops::check::MAX_CHECKS",
            CHECK,
            "pub const MAX_CHECKS: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::check::MAX_CHECKS),
        ),
        unit: Unit::Count("checks"),
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "The `[check.<name>]` tables of one check file: one more is refused with \
                   `details.reason` `too_many`, at its line.",
    },
    Limit {
        name: "Check name",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_NAME_BYTES",
            CHECK,
            "pub const MAX_CHECK_NAME_BYTES: usize = 64;",
            || bytes::to_u64(swarmops_ops::check::MAX_CHECK_NAME_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "A check's name, of `a-z`, `0-9`, `-` and `_`: a longer one is refused with \
                   `details.reason` `name`.",
    },
    Limit {
        name: "Check argv strings",
        constant: code(
            "swarmops_ops::check::MAX_ARGV_ITEMS",
            CHECK,
            "pub const MAX_ARGV_ITEMS: usize = 1_024;",
            || bytes::to_u64(swarmops_ops::check::MAX_ARGV_ITEMS),
        ),
        unit: Unit::Count("strings"),
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "A check's `argv`, the program and its arguments: more are refused with \
                   `details.reason` `value`.",
    },
    Limit {
        name: "Check argv size",
        constant: code(
            "swarmops_ops::check::MAX_ARGV_BYTES",
            CHECK,
            "pub const MAX_ARGV_BYTES: u64 = 64 * 1024;",
            || swarmops_ops::check::MAX_ARGV_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "A check's `argv` strings together: more are refused with `details.reason` \
                   `value`.",
    },
    Limit {
        name: "Check timeout",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_TIMEOUT_S",
            CHECK,
            "pub const MAX_CHECK_TIMEOUT_S: u64 = 86_400;",
            || swarmops_ops::check::MAX_CHECK_TIMEOUT_S,
        ),
        unit: Unit::Seconds,
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "A check's `timeout_s`, from 1: a longer one, or 0, is refused with \
                   `details.reason` `value`. `check run` kills a check's process group past it.",
    },
    Limit {
        name: "Check maximum age",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_MAX_AGE_S",
            CHECK,
            "pub const MAX_CHECK_MAX_AGE_S: u64 = 31_536_000;",
            || swarmops_ops::check::MAX_CHECK_MAX_AGE_S,
        ),
        unit: Unit::Seconds,
        commands: &[
            "check list",
            "check lint",
            "check plan",
            "check run",
            "check status",
        ],
        errors: &[ErrorCode::CheckFile],
        what: "A check's `max_age_s`, from 1: a longer one, or 0, is refused with \
                   `details.reason` `value`. `check status` reads a `passed` result older than it \
                   as `expired`.",
    },
    Limit {
        name: "Check clock skew",
        constant: code(
            "swarmops_ops::check::CLOCK_SKEW_S",
            CHECK,
            "pub const CLOCK_SKEW_S: i64 = 300;",
            || swarmops_ops::check::CLOCK_SKEW_S.unsigned_abs(),
        ),
        unit: Unit::Seconds,
        commands: &["check status"],
        errors: &[],
        what: "How far past the clock a check record's time may be: a result recorded later than \
                   that reads `expired` (`clock`), never `passed`.",
    },
    Limit {
        name: "Check status outside results",
        constant: code(
            "swarmops_ops::check::MAX_STATUS_OUTSIDE",
            CHECK,
            "pub const MAX_STATUS_OUTSIDE: usize = 100;",
            || bytes::to_u64(swarmops_ops::check::MAX_STATUS_OUTSIDE),
        ),
        unit: Unit::Count("names"),
        commands: &["check status"],
        errors: &[],
        what: "The names under which `check status` lists a tree's results that no check file \
                   defines, by name; the rest are counted in `outside_omitted`.",
    },
    Limit {
        name: "Required list file",
        constant: code(
            "swarmops_ops::check::MAX_RULES_BYTES",
            CHECK,
            "pub const MAX_RULES_BYTES: u64 = 1 << 20;",
            || swarmops_ops::check::MAX_RULES_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check status", "check wait"],
        errors: &[ErrorCode::PolicyDenied],
        what: "A store's `rules.toml`, which `check status --target` and `check wait --target` read: a longer one is refused with `details.reason` `rules_file_invalid`.",
    },
    Limit {
        name: "Required list refs",
        constant: code(
            "swarmops_ops::check::MAX_RULE_REFS",
            CHECK,
            "pub const MAX_RULE_REFS: usize = 64;",
            || bytes::to_u64(swarmops_ops::check::MAX_RULE_REFS),
        ),
        unit: Unit::Count("patterns"),
        commands: &["check status", "check wait"],
        errors: &[ErrorCode::PolicyDenied],
        what: "The ref patterns of one `[[target]]` of `rules.toml`.",
    },
    Limit {
        name: "Required list names",
        constant: code(
            "swarmops_ops::check::MAX_RULE_REQUIRE",
            CHECK,
            "pub const MAX_RULE_REQUIRE: usize = 64;",
            || bytes::to_u64(swarmops_ops::check::MAX_RULE_REQUIRE),
        ),
        unit: Unit::Count("names"),
        commands: &["check status", "check wait"],
        errors: &[ErrorCode::PolicyDenied],
        what: "The check names one `[[target]]` of `rules.toml` may require.",
    },
    Limit {
        name: "Required name",
        constant: code(
            "swarmops_ops::check::MAX_RULE_NAME_BYTES",
            CHECK,
            "pub const MAX_RULE_NAME_BYTES: usize = 128;",
            || bytes::to_u64(swarmops_ops::check::MAX_RULE_NAME_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check status", "check wait"],
        errors: &[ErrorCode::PolicyDenied],
        what: "One name in a `require` of `rules.toml`: ASCII graphic characters only (`!` to `~`), so no space, no control character and no non-ASCII character.",
    },
    Limit {
        name: "MCP wait timeout (default)",
        constant: declared(
            "swarmops_cli::mcp::MCP_WAIT_DEFAULT_S",
            "crates/swarmops-cli/src/mcp.rs",
            "const MCP_WAIT_DEFAULT_S: u64 = 60;",
            || 60,
        ),
        unit: Unit::Seconds,
        commands: &["mcp"],
        errors: &[],
        what: "The `timeout_s` of the MCP tools that wait, `queue_wait` and `check_wait`, when a \
                   call names none: the server answers nothing else while it waits.",
    },
    Limit {
        name: "MCP wait timeout (most)",
        constant: declared(
            "swarmops_cli::mcp::MCP_WAIT_MAX_S",
            "crates/swarmops-cli/src/mcp.rs",
            "const MCP_WAIT_MAX_S: u64 = 600;",
            || 600,
        ),
        unit: Unit::Seconds,
        commands: &["mcp"],
        errors: &[ErrorCode::InvalidArg],
        what: "The most a call of `queue_wait` or `check_wait` may name as `timeout_s`: more is \
                   refused before the store is opened, with `details.reason` `timeout_s` and \
                   `details.max`.",
    },
    Limit {
        name: "Check wait timeout (default)",
        constant: code(
            "swarmops_ops::check::CHECK_WAIT_DEFAULT_S",
            CHECK,
            "pub const CHECK_WAIT_DEFAULT_S: u64 = 3_600;",
            || swarmops_ops::check::CHECK_WAIT_DEFAULT_S,
        ),
        unit: Unit::Seconds,
        commands: &["check wait"],
        errors: &[],
        what: "How long `check wait` waits when `--timeout` names no time, and the request's \
                   `timeout_s` when it is omitted. Over MCP the default is 60 seconds.",
    },
    Limit {
        name: "Check wait timeout and stall (most)",
        constant: code(
            "swarmops_ops::check::CHECK_WAIT_MAX_S",
            CHECK,
            "pub const CHECK_WAIT_MAX_S: u64 = 86_400;",
            || swarmops_ops::check::CHECK_WAIT_MAX_S,
        ),
        unit: Unit::Seconds,
        commands: &["check wait"],
        errors: &[ErrorCode::InvalidArg],
        what: "The most a `check wait` may name for its timeout or its stall: more is refused \
                   with `details.reason` `timeout_s` or `stall_s`, and `details.max`. 0 looks \
                   once.",
    },
    Limit {
        name: "Check wait stall (default)",
        constant: code(
            "swarmops_ops::check::CHECK_STALL_DEFAULT_S",
            CHECK,
            "pub const CHECK_STALL_DEFAULT_S: u64 = 600;",
            || swarmops_ops::check::CHECK_STALL_DEFAULT_S,
        ),
        unit: Unit::Seconds,
        commands: &["check wait"],
        errors: &[ErrorCode::CheckPending],
        what: "How long no required check's result may stay unchanged before `check wait` gives \
                   up with `E_CHECK_PENDING` (`details.reason` `stalled`), when `--stall` names \
                   no time.",
    },
    Limit {
        name: "Check wait poll",
        constant: code(
            "swarmops_ops::check::CHECK_WAIT_POLL_MS",
            CHECK,
            "pub const CHECK_WAIT_POLL_MS: u64 = 2_000;",
            || swarmops_ops::check::CHECK_WAIT_POLL_MS,
        ),
        unit: Unit::Millis,
        commands: &["check wait"],
        errors: &[],
        what: "The time between two looks of `check wait`, each a `check status`; the last sleep \
                   is cut to the time the timeout leaves.",
    },
    Limit {
        name: "Check wait listed checks",
        constant: code(
            "swarmops_ops::check::MAX_WAIT_LISTED",
            CHECK,
            "pub const MAX_WAIT_LISTED: usize = 32;",
            || bytes::to_u64(swarmops_ops::check::MAX_WAIT_LISTED),
        ),
        unit: Unit::Count("checks"),
        commands: &["check wait"],
        errors: &[],
        what: "The checks `E_CHECK_FAILED` (`details.failed`) and `E_CHECK_PENDING` \
                   (`details.waiting`) of a wait list by name; the rest are counted in \
                   `failed_omitted` or `waiting_omitted`.",
    },
    Limit {
        name: "Group wait",
        constant: code(
            "swarmops_ops::check::MAX_GROUP_WAIT_S",
            CHECK,
            "pub const MAX_GROUP_WAIT_S: u64 = 86_400;",
            || swarmops_ops::check::MAX_GROUP_WAIT_S,
        ),
        unit: Unit::Seconds,
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "A group's `wait_s`, from 0: a longer one is refused with `details.reason` \
                   `value`, at its line. `check run` waits for the group's lock on the host up to \
                   it; 0 tries once and does not wait.",
    },
    Limit {
        name: "Group wait default",
        constant: code(
            "swarmops_ops::check::DEFAULT_GROUP_WAIT_S",
            CHECK,
            "pub const DEFAULT_GROUP_WAIT_S: u64 = 900;",
            || swarmops_ops::check::DEFAULT_GROUP_WAIT_S,
        ),
        unit: Unit::Seconds,
        commands: &["check run"],
        errors: &[],
        what: "The wait for a check's group when its `group` names no `wait_s`.",
    },
    Limit {
        name: "Check reports",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_REPORTS",
            CHECK,
            "pub const MAX_CHECK_REPORTS: usize = 16;",
            || bytes::to_u64(swarmops_ops::check::MAX_CHECK_REPORTS),
        ),
        unit: Unit::Count("reports"),
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "The reports one check's `reports` declares, from 1: more are refused with \
                   `details.reason` `value` at the line of the first past it.",
    },
    Limit {
        name: "Check inputs",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_INPUTS",
            CHECK,
            "pub const MAX_CHECK_INPUTS: usize = 256;",
            || bytes::to_u64(swarmops_ops::check::MAX_CHECK_INPUTS),
        ),
        unit: Unit::Count("patterns"),
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "The path patterns one check's `inputs` declares, from 1: more are refused with \
                   `details.reason` `value` at the line of the first past it.",
    },
    Limit {
        name: "Check record summary",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_SUMMARY_BYTES",
            CHECK,
            "pub const MAX_CHECK_SUMMARY_BYTES: usize = 255;",
            || bytes::to_u64(swarmops_ops::check::MAX_CHECK_SUMMARY_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check record"],
        errors: &[ErrorCode::InvalidArg],
        what: "A check record's summary, one line from 1 byte with no control character: a \
                   longer one is refused with `details.reason` `summary`.",
    },
    Limit {
        name: "Check record report",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_REPORT_BLOB_BYTES",
            CHECK,
            "pub const MAX_CHECK_REPORT_BLOB_BYTES: u64 = 1 << 20;",
            || swarmops_ops::check::MAX_CHECK_REPORT_BLOB_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check record"],
        errors: &[ErrorCode::InvalidArg],
        what: "A check record's report, as its file holds it (measured before it is read) and as \
                   its blob is encoded: a larger one is refused with `details.reason` `report`.",
    },
    Limit {
        name: "Check retention",
        constant: code(
            "swarmops_ops::check::MAX_RETENTION_DAYS",
            CHECK,
            "pub const MAX_RETENTION_DAYS: u32 = 3_650;",
            || u64::from(swarmops_ops::check::MAX_RETENTION_DAYS),
        ),
        unit: Unit::Count("days"),
        commands: &["serve", "check record", "check status"],
        errors: &[ErrorCode::PolicyDenied],
        what: "`[checks] retention_days` of the access file, from 1: a larger value, or 0, makes \
                   the file invalid (`access_file_invalid`, with its line).",
    },
    Limit {
        name: "Check retention default",
        constant: code(
            "swarmops_ops::check::DEFAULT_RETENTION_DAYS",
            CHECK,
            "pub const DEFAULT_RETENTION_DAYS: u32 = 90;",
            || u64::from(swarmops_ops::check::DEFAULT_RETENTION_DAYS),
        ),
        unit: Unit::Count("days"),
        commands: &["serve", "check record", "check status"],
        errors: &[],
        what: "The days results stay in the roll-ups when the access file names no \
                   `retention_days`.",
    },
    Limit {
        name: "Check record findings",
        constant: code(
            "swarmops_ops::check::MAX_RECORD_FINDINGS",
            CHECK,
            "pub const MAX_RECORD_FINDINGS: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::check::MAX_RECORD_FINDINGS),
        ),
        unit: Unit::Count("findings"),
        commands: &["check record"],
        errors: &[ErrorCode::InvalidArg],
        what: "The findings a check record's report lists: more are refused with \
                   `details.reason` `report`; `findings_total` counts every one.",
    },
    Limit {
        name: "Check input pattern",
        constant: code(
            "swarmops_ops::check::MAX_INPUT_PATTERN_BYTES",
            CHECK,
            "pub const MAX_INPUT_PATTERN_BYTES: usize = 4 * 1024;",
            || bytes::to_u64(swarmops_ops::check::MAX_INPUT_PATTERN_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "One pattern of a check's `inputs`: a longer one is refused with \
                   `details.reason` `value`, at its line.",
    },
    Limit {
        name: "Check needs",
        constant: code(
            "swarmops_ops::check::MAX_CHECK_NEEDS",
            CHECK,
            "pub const MAX_CHECK_NEEDS: usize = 32;",
            || bytes::to_u64(swarmops_ops::check::MAX_CHECK_NEEDS),
        ),
        unit: Unit::Count("checks"),
        commands: &["check list", "check lint", "check plan", "check run"],
        errors: &[ErrorCode::CheckFile],
        what: "The checks one check's `needs` names, from 1: more are refused with \
                   `details.reason` `value` at the line of the first past it.",
    },
    Limit {
        name: "Lint faults",
        constant: code(
            "swarmops_ops::check::lint::MAX_LINT_FAULTS",
            CHECK_LINT,
            "pub const MAX_LINT_FAULTS: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::check::lint::MAX_LINT_FAULTS),
        ),
        unit: Unit::Count("faults"),
        commands: &["check lint"],
        errors: &[ErrorCode::CheckFile],
        what: "The faults one `check lint` answer returns, ordered by check, kind and value: \
                   the rest are counted in `faults_omitted`.",
    },
    Limit {
        name: "Changed paths of a plan",
        constant: code(
            "swarmops_ops::check::plan::MAX_PLAN_CHANGED_PATHS",
            CHECK_PLAN,
            "pub const MAX_PLAN_CHANGED_PATHS: usize = 100_000;",
            || bytes::to_u64(swarmops_ops::check::plan::MAX_PLAN_CHANGED_PATHS),
        ),
        unit: Unit::Count("paths"),
        commands: &["check plan"],
        errors: &[],
        what: "The changed paths one plan reads: more are not read, and every check of the plan \
                   runs, `widened_by` `changes_truncated`.",
    },
    Limit {
        name: "Changed paths file",
        constant: code(
            "swarmops_ops::check::plan::MAX_PLAN_CHANGED_BYTES",
            CHECK_PLAN,
            "pub const MAX_PLAN_CHANGED_BYTES: u64 = 16 << 20;",
            || swarmops_ops::check::plan::MAX_PLAN_CHANGED_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check plan"],
        errors: &[],
        what: "The list of changed paths `--changed-from` reads, from a file or standard input: \
                   more is not read, and every check of the plan runs, `widened_by` \
                   `changes_truncated`.",
    },
    Limit {
        name: "Selection checks listed",
        constant: code(
            "swarmops_ops::check::selection::MAX_SELECTION_CHECKS",
            CHECK_SELECTION,
            "pub const MAX_SELECTION_CHECKS: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::check::selection::MAX_SELECTION_CHECKS),
        ),
        unit: Unit::Count("checks"),
        commands: &["check runs"],
        errors: &[],
        what: "The checks `check runs --selection` counts one by one: the 1,000 smallest names, \
                   sorted bytewise; the shadow lines of the others are counted in \
                   `checks_omitted`.",
    },
    Limit {
        name: "Variables passed",
        constant: code(
            "swarmops_ops::check::env::MAX_PASS",
            CHECK_ENV,
            "pub const MAX_PASS: usize = 64;",
            || bytes::to_u64(swarmops_ops::check::env::MAX_PASS),
        ),
        unit: Unit::Count("names"),
        commands: &["check run"],
        errors: &[ErrorCode::InvalidArg],
        what: "The `--pass` names of one `check run`: more are refused with `details.reason` \
                   `pass`, before anything runs.",
    },
    Limit {
        name: "Variable name passed",
        constant: code(
            "swarmops_ops::check::env::MAX_PASS_NAME_BYTES",
            CHECK_ENV,
            "pub const MAX_PASS_NAME_BYTES: usize = 128;",
            || bytes::to_u64(swarmops_ops::check::env::MAX_PASS_NAME_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[ErrorCode::InvalidArg],
        what: "A `--pass` name, of `[A-Za-z_][A-Za-z0-9_]*`: a longer one is refused with \
                   `details.reason` `pass`.",
    },
    Limit {
        name: "Check log tail",
        constant: code(
            "swarmops_api::MAX_CHECK_LOG_TAIL",
            CHECK_API,
            "pub const MAX_CHECK_LOG_TAIL: usize = 100_000;",
            || bytes::to_u64(swarmops_api::MAX_CHECK_LOG_TAIL),
        ),
        unit: Unit::Count("lines"),
        commands: &["check log"],
        errors: &[ErrorCode::InvalidArg],
        what: "`check log --tail` (`tail`), from 1: more are refused with `details.reason` \
                   `tail`.",
    },
    Limit {
        name: "Check runs page",
        constant: code(
            "swarmops_api::MAX_CHECK_RUNS_LIMIT",
            CHECK_API,
            "pub const MAX_CHECK_RUNS_LIMIT: usize = 1_000;",
            || bytes::to_u64(swarmops_api::MAX_CHECK_RUNS_LIMIT),
        ),
        unit: Unit::Count("lines"),
        commands: &["check runs"],
        errors: &[ErrorCode::InvalidArg],
        what: "`check runs --limit` (`limit`), from 1: more are refused with `details.reason` \
                   `limit`.",
    },
];

/// The bounds a response keeps without an error: what it leaves out, and how it says so.
static BOUNDS: [Limit; 28] = [
    Limit {
        name: "Lossy commits listed",
        constant: code(
            "swarmops_git::import::MAX_LOSSY_LISTED",
            "crates/swarmops-git/src/import.rs",
            "pub const MAX_LOSSY_LISTED: usize = 100;",
            || bytes::to_u64(swarmops_git::import::MAX_LOSSY_LISTED),
        ),
        unit: Unit::Count("commits"),
        commands: &["git import"],
        errors: &[],
        what: "`git import`'s `lossy` lists the first this many commits it took lossily, \
                   in the order imported; `lossy_total` counts them all.",
    },
    Limit {
        name: "Line diff lines",
        constant: code(
            "swarmops_merge::line_diff::MAX_DIFF_LINES",
            "crates/swarmops-merge/src/line_diff.rs",
            "pub const MAX_DIFF_LINES: usize = 48 << 10;",
            || bytes::to_u64(swarmops_repo::merge::line_diff::MAX_DIFF_LINES),
        ),
        unit: Unit::Count("lines"),
        commands: &["diff", "merge-base", "land"],
        errors: &[],
        what: "The most lines a side of a file may have to be diffed by lines. Past it, \
                   `diff` gives the file no line counts and no hunks, with `hunks_truncated`, \
                   and a land that must merge the file by lines reports a `binary` conflict.",
    },
    Limit {
        name: "Line diff bytes",
        constant: code(
            "swarmops_merge::line_diff::MAX_DIFF_BYTES",
            "crates/swarmops-merge/src/line_diff.rs",
            "pub const MAX_DIFF_BYTES: usize = 8 << 20;",
            || bytes::to_u64(swarmops_repo::merge::line_diff::MAX_DIFF_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["diff", "merge-base", "land"],
        errors: &[],
        what: "The most bytes a side of a file may have to be diffed by lines, as for the \
                   lines above.",
    },
    Limit {
        name: "Text probe",
        constant: declared(
            "swarmops_merge::line_diff::TEXT_PROBE",
            "crates/swarmops-merge/src/line_diff.rs",
            "const TEXT_PROBE: usize = 8_000;",
            || 8_000,
        ),
        unit: Unit::Bytes,
        commands: &["diff", "merge-base", "land"],
        errors: &[],
        what: "How many leading bytes are searched for a NUL, as git does: a side that is \
                   not UTF-8, or holds a NUL there, is binary, which gets no line counts and no \
                   hunks.",
    },
    Limit {
        name: "Conflict report entries",
        constant: declared(
            "swarmops_ops::conflict::MAX_ENTRY_BYTES",
            "crates/swarmops-ops/src/conflict.rs",
            "const MAX_ENTRY_BYTES: u64 = 24 * 1024;",
            || 24 * KIB,
        ),
        unit: Unit::Bytes,
        commands: &["land"],
        errors: &[],
        what: "The most bytes an `E_CONFLICT` report's files and hunks take as JSON, their \
                   texts aside (`--max-conflict-bytes` bounds those). The first file always \
                   goes in; from the first file left out none follows, and `truncated` says \
                   so.",
    },
    Limit {
        name: "Conflict touches listed",
        constant: code(
            "swarmops_repo::land::MAX_TOUCHES_PER_FILE",
            "crates/swarmops-repo/src/land/landing.rs",
            "pub const MAX_TOUCHES_PER_FILE: usize = 16;",
            || bytes::to_u64(swarmops_repo::land::MAX_TOUCHES_PER_FILE),
        ),
        unit: Unit::Count("changesets"),
        commands: &["land", "revert"],
        errors: &[],
        what: "The most changesets an `E_CONFLICT` report's file lists in \
                   `theirs_changesets`, newest first, of those on the target since the base \
                   that touched its path; `theirs_changesets_truncated` says there were more.",
    },
    Limit {
        name: "Land check paths listed",
        constant: code(
            "swarmops_repo::land::MAX_CHECK_PATHS",
            "crates/swarmops-repo/src/land/plan.rs",
            "pub const MAX_CHECK_PATHS: usize = 1000;",
            || bytes::to_u64(swarmops_repo::land::MAX_CHECK_PATHS),
        ),
        unit: Unit::Count("paths"),
        commands: &["land-check", "land"],
        errors: &[],
        what: "The paths a clean change of `land-check` or `land --dry-run` lists in `paths`, \
                   in path order; `paths_truncated` says it changes more.",
    },
    Limit {
        name: "Verify findings",
        constant: code(
            "swarmops_api::VERIFY_MAX_FINDINGS",
            API,
            "pub const VERIFY_MAX_FINDINGS: u32 = 1_000;",
            || u64::from(swarmops_api::VERIFY_MAX_FINDINGS),
        ),
        unit: Unit::Count("problems"),
        commands: &["verify"],
        errors: &[],
        what: "The most problems a `verify` report lists, and `--max-findings` \
                   (`max_findings`) its default: the first ones found, with `truncated`; \
                   `found` counts them all.",
    },
    Limit {
        name: "Land conflict lines",
        constant: code(
            "swarmops_ops::serve::land::MAX_CONFLICT_LINES",
            "crates/swarmops-ops/src/serve/land.rs",
            "pub const MAX_CONFLICT_LINES: usize = 50;",
            || bytes::to_u64(swarmops_ops::serve::land::MAX_CONFLICT_LINES),
        ),
        unit: Unit::Count("paths"),
        commands: &["serve"],
        errors: &[],
        what: "The most conflicting paths the report of a push to `refs/land/<target>` lists \
                   on git's `remote:` lines; `… and <k> more` counts the rest.",
    },
    Limit {
        name: "Check log",
        constant: code(
            "swarmops_ops::check::log::MAX_CHECK_LOG_BYTES",
            CHECK_LOG,
            "pub const MAX_CHECK_LOG_BYTES: u64 = 64 << 20;",
            || swarmops_ops::check::log::MAX_CHECK_LOG_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A check's log: past it one `run cut` line is written, later output is counted \
                   in `dropped_bytes` and not written, and the `end` line is still written. The \
                   outcome stands. Not measured.",
    },
    Limit {
        name: "Check log line",
        constant: code(
            "swarmops_ops::check::log::MAX_CHECK_LOG_LINE_BYTES",
            CHECK_LOG,
            "pub const MAX_CHECK_LOG_LINE_BYTES: usize = 16 * 1024;",
            || bytes::to_u64(swarmops_ops::check::log::MAX_CHECK_LOG_LINE_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "One line of a check's output, as its log keeps it: the rest of a longer one is \
                   left out and counted in `dropped_bytes`.",
    },
    Limit {
        name: "Check sections",
        constant: code(
            "swarmops_ops::check::log::MAX_CHECK_SECTIONS",
            CHECK_LOG,
            "pub const MAX_CHECK_SECTIONS: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::check::log::MAX_CHECK_SECTIONS),
        ),
        unit: Unit::Count("sections"),
        commands: &["check run"],
        errors: &[],
        what: "The sections one check opens with `swarmops:section` lines: past them a marker \
                   is an ordinary line of output.",
    },
    Limit {
        name: "Section title",
        constant: code(
            "swarmops_ops::check::log::MAX_SECTION_TITLE_BYTES",
            CHECK_LOG,
            "pub const MAX_SECTION_TITLE_BYTES: usize = 200;",
            || bytes::to_u64(swarmops_ops::check::log::MAX_SECTION_TITLE_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A section's title: a longer one is cut at a character's end, with `…`.",
    },
    Limit {
        name: "Check runs kept",
        constant: code(
            "swarmops_ops::check::run::KEPT_CHECK_RUNS",
            CHECK_RUN,
            "pub const KEPT_CHECK_RUNS: usize = 20;",
            || bytes::to_u64(swarmops_ops::check::run::KEPT_CHECK_RUNS),
        ),
        unit: Unit::Count("runs"),
        commands: &["check run"],
        errors: &[],
        what: "The runs a directory (by its canonical path) or a workspace keeps, the new one \
                   among them: when a run starts the older ones are removed, but never one whose \
                   lock is held.",
    },
    Limit {
        name: "Run lines kept",
        constant: code(
            "swarmops_ops::check::lines::MAX_RUN_LINES_BYTES",
            CHECK_LINES,
            "pub const MAX_RUN_LINES_BYTES: u64 = 64 << 20;",
            || swarmops_ops::check::lines::MAX_RUN_LINES_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "The run lines' file, `run-lines.jsonl`: the append that takes it past this \
                   renames it to the one older file, `run-lines.1.jsonl`, replacing that one, \
                   and the next line starts a new file.",
    },
    Limit {
        name: "Run line",
        constant: code(
            "swarmops_ops::check::lines::MAX_RUN_LINE_BYTES",
            CHECK_LINES,
            "pub const MAX_RUN_LINE_BYTES: usize = records::MAX_LINE;",
            || bytes::to_u64(swarmops_ops::check::lines::MAX_RUN_LINE_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "One run line, its line end included: what one append writes whole. A run writes \
                   none longer; one that would be is not written, with a warning.",
    },
    Limit {
        name: "Run line's run directory",
        constant: code(
            "swarmops_ops::check::lines::MAX_RUN_LINE_DIR_BYTES",
            CHECK_LINES,
            "pub const MAX_RUN_LINE_DIR_BYTES: usize = 1_024;",
            || bytes::to_u64(swarmops_ops::check::lines::MAX_RUN_LINE_DIR_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "The run's directory a run line names in `run_dir`: a longer path is left out of \
                   the line.",
    },
    Limit {
        name: "Failed checks' logs",
        constant: code(
            "swarmops_api::MAX_FAILED_LOGS",
            CHECK_API,
            "pub const MAX_FAILED_LOGS: usize = 20;",
            || bytes::to_u64(swarmops_api::MAX_FAILED_LOGS),
        ),
        unit: Unit::Count("logs"),
        commands: &["check log"],
        errors: &[],
        what: "The logs one answer of `check log --failed` gives, the first failed checks' in \
                   run order, and no more of them than keep `--tail` times their count within \
                   100,000 lines: the rest are named in `failed` and counted in `logs_omitted`.",
    },
    Limit {
        name: "Followed lines",
        constant: code(
            "swarmops_ops::check::follow::MAX_FOLLOW_LINES",
            CHECK_FOLLOW,
            "pub const MAX_FOLLOW_LINES: usize = 1_000;",
            || bytes::to_u64(swarmops_ops::check::follow::MAX_FOLLOW_LINES),
        ),
        unit: Unit::Count("lines"),
        commands: &["check log"],
        errors: &[],
        what: "The most lines one envelope of `check log --follow` gives after its first: \
                   the rest come in the next ones.",
    },
    Limit {
        name: "Findings of a run",
        constant: code(
            "swarmops_ops::check::MAX_RUN_FINDINGS",
            CHECK,
            "pub const MAX_RUN_FINDINGS: usize = 10_000;",
            || bytes::to_u64(swarmops_ops::check::MAX_RUN_FINDINGS),
        ),
        unit: Unit::Count("findings"),
        commands: &["check run"],
        errors: &[],
        what: "The findings one run returns, its checks' together in run order: from the one \
                   that would pass it on, every finding is counted in its check's \
                   `findings_total` and in the run's `findings_omitted`, and none is returned. \
                   Not measured.",
    },
    Limit {
        name: "Findings' text of a run",
        constant: code(
            "swarmops_ops::check::MAX_RUN_FINDING_BYTES",
            CHECK,
            "pub const MAX_RUN_FINDING_BYTES: u64 = 4 << 20;",
            || swarmops_ops::check::MAX_RUN_FINDING_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "The titles, groups, messages and paths of the findings one run returns, \
                   together: from the finding that would pass it on, every finding is counted \
                   and none is returned, as past the count of findings. Not measured.",
    },
    Limit {
        name: "Report file",
        constant: code(
            "swarmops_ops::check::MAX_REPORT_BYTES",
            CHECK,
            "pub const MAX_REPORT_BYTES: u64 = 64 << 20;",
            || swarmops_ops::check::MAX_REPORT_BYTES,
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A check's report file (`SWARMOPS_CHECK_REPORT`): past it, its whole lines up to \
                   the bound are read, the rest is not, and its report says `cut`. A JUnit or \
                   SARIF report a check declares past it is `refused`, `too_large`, and none of \
                   it is read.",
    },
    Limit {
        name: "Report nesting",
        constant: code(
            "swarmops_ops::check::MAX_REPORT_DEPTH",
            CHECK,
            "pub const MAX_REPORT_DEPTH: usize = 64;",
            || bytes::to_u64(swarmops_ops::check::MAX_REPORT_DEPTH),
        ),
        unit: Unit::Count("levels"),
        commands: &["check run"],
        errors: &[],
        what: "How deep a declared report may nest its XML elements (JUnit) or its arrays and \
                   objects (SARIF): a deeper one is `refused`, `too_deep`, its findings not \
                   taken. Counted before the SARIF parser's own bound applies.",
    },
    Limit {
        name: "Report file line",
        constant: code(
            "swarmops_ops::check::MAX_FINDING_LINE_BYTES",
            CHECK,
            "pub const MAX_FINDING_LINE_BYTES: usize = 64 * 1024;",
            || bytes::to_u64(swarmops_ops::check::MAX_FINDING_LINE_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "One line of a check's report file: a longer one is invalid, counted in its \
                   report's `invalid_lines`, and the next line is read.",
    },
    Limit {
        name: "Finding title",
        constant: code(
            "swarmops_ops::check::MAX_FINDING_TITLE_BYTES",
            CHECK,
            "pub const MAX_FINDING_TITLE_BYTES: usize = 200;",
            || bytes::to_u64(swarmops_ops::check::MAX_FINDING_TITLE_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A finding's title, one line: a longer one is cut at a character's end, with `…`.",
    },
    Limit {
        name: "Finding group",
        constant: code(
            "swarmops_ops::check::MAX_FINDING_GROUP_BYTES",
            CHECK,
            "pub const MAX_FINDING_GROUP_BYTES: usize = 200;",
            || bytes::to_u64(swarmops_ops::check::MAX_FINDING_GROUP_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A finding's group, a JUnit case's class or suite or a SARIF run's tool, one \
                   line: a longer one is cut at a character's end, with `…`.",
    },
    Limit {
        name: "Finding message",
        constant: code(
            "swarmops_ops::check::MAX_FINDING_MESSAGE_BYTES",
            CHECK,
            "pub const MAX_FINDING_MESSAGE_BYTES: usize = 4 * 1024;",
            || bytes::to_u64(swarmops_ops::check::MAX_FINDING_MESSAGE_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A finding's message: a longer one is cut at a character's end, with `…`.",
    },
    Limit {
        name: "Finding path",
        constant: code(
            "swarmops_ops::check::MAX_FINDING_PATH_BYTES",
            CHECK,
            "pub const MAX_FINDING_PATH_BYTES: usize = 4 * 1024;",
            || bytes::to_u64(swarmops_ops::check::MAX_FINDING_PATH_BYTES),
        ),
        unit: Unit::Bytes,
        commands: &["check run"],
        errors: &[],
        what: "A finding's path, a repository path: a longer one makes its line of the report \
                   file invalid; a JUnit or SARIF report's longer one is left out, and its \
                   finding kept.",
    },
];

/// The paging defaults a request takes when it does not say.
static DEFAULTS: [DefaultRow; 17] = [
    paged(
        "CheckLogReq",
        "tail",
        code(
            "swarmops_api::DEFAULT_CHECK_LOG_TAIL",
            CHECK_API,
            "pub const DEFAULT_CHECK_LOG_TAIL: usize = 1_000;",
            || bytes::to_u64(swarmops_api::DEFAULT_CHECK_LOG_TAIL),
        ),
        Unit::Count("lines"),
        "check log",
        Some("tail"),
    ),
    paged(
        "CheckRunsReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_CHECK_RUNS_LIMIT",
            CHECK_API,
            "pub const DEFAULT_CHECK_RUNS_LIMIT: usize = 100;",
            || bytes::to_u64(swarmops_api::DEFAULT_CHECK_RUNS_LIMIT),
        ),
        Unit::Count("lines"),
        "check runs",
        Some("limit"),
    ),
    paged(
        "ReadFileReq",
        "max_bytes",
        code(
            "swarmops_api::DEFAULT_MAX_BYTES",
            API,
            "pub const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;",
            || swarmops_api::DEFAULT_MAX_BYTES,
        ),
        Unit::Bytes,
        "cat",
        Some("max-bytes"),
    ),
    paged(
        "ReadTreeReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_READ_TREE_LIMIT",
            API,
            "pub const DEFAULT_READ_TREE_LIMIT: usize = 250;",
            || bytes::to_u64(swarmops_api::DEFAULT_READ_TREE_LIMIT),
        ),
        Unit::Count("entries"),
        "ls",
        Some("limit"),
    ),
    paged(
        "ShowReq",
        "max_changes",
        code(
            "swarmops_api::DEFAULT_MAX_CHANGES",
            API,
            "pub const DEFAULT_MAX_CHANGES: usize = 400;",
            || bytes::to_u64(swarmops_api::DEFAULT_MAX_CHANGES),
        ),
        Unit::Count("changes"),
        "show",
        Some("max-changes"),
    ),
    paged(
        "LogReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_LOG_LIMIT",
            API,
            "pub const DEFAULT_LOG_LIMIT: usize = 50;",
            || bytes::to_u64(swarmops_api::DEFAULT_LOG_LIMIT),
        ),
        Unit::Count("changesets"),
        "log",
        Some("limit"),
    ),
    paged(
        "PathHistoryReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_PATH_HISTORY_LIMIT",
            API,
            "pub const DEFAULT_PATH_HISTORY_LIMIT: usize = 50;",
            || bytes::to_u64(swarmops_api::DEFAULT_PATH_HISTORY_LIMIT),
        ),
        Unit::Count("changesets"),
        "history",
        Some("limit"),
    ),
    paged(
        "DiffReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_DIFF_LIMIT",
            API,
            "pub const DEFAULT_DIFF_LIMIT: usize = 500;",
            || bytes::to_u64(swarmops_api::DEFAULT_DIFF_LIMIT),
        ),
        Unit::Count("files"),
        "diff",
        Some("limit"),
    ),
    paged(
        "DiffReq",
        "max_bytes",
        code(
            "swarmops_api::DEFAULT_DIFF_MAX_BYTES",
            API,
            "pub const DEFAULT_DIFF_MAX_BYTES: u64 = 32_768;",
            || swarmops_api::DEFAULT_DIFF_MAX_BYTES,
        ),
        Unit::Bytes,
        "diff",
        Some("max-bytes"),
    ),
    paged(
        "DiffReq",
        "context",
        code(
            "swarmops_api::DEFAULT_DIFF_CONTEXT",
            API,
            "pub const DEFAULT_DIFF_CONTEXT: u32 = 3;",
            || u64::from(swarmops_api::DEFAULT_DIFF_CONTEXT),
        ),
        Unit::Count("lines"),
        "diff",
        Some("context"),
    ),
    paged(
        "MergeBaseReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_DIFF_LIMIT",
            API,
            "pub const DEFAULT_DIFF_LIMIT: usize = 500;",
            || bytes::to_u64(swarmops_api::DEFAULT_DIFF_LIMIT),
        ),
        Unit::Count("files"),
        "merge-base",
        Some("limit"),
    ),
    paged(
        "MergeBaseReq",
        "max_bytes",
        code(
            "swarmops_api::DEFAULT_DIFF_MAX_BYTES",
            API,
            "pub const DEFAULT_DIFF_MAX_BYTES: u64 = 32_768;",
            || swarmops_api::DEFAULT_DIFF_MAX_BYTES,
        ),
        Unit::Bytes,
        "merge-base",
        Some("max-bytes"),
    ),
    paged(
        "LandReq",
        "max_attempts",
        code(
            "swarmops_api::DEFAULT_MAX_ATTEMPTS",
            API,
            "pub const DEFAULT_MAX_ATTEMPTS: u32 = 8;",
            || u64::from(swarmops_api::DEFAULT_MAX_ATTEMPTS),
        ),
        Unit::Count("attempts"),
        "land",
        Some("max-attempts"),
    ),
    paged(
        "LandReq",
        "max_conflict_bytes",
        code(
            "swarmops_api::DEFAULT_MAX_CONFLICT_BYTES",
            API,
            "pub const DEFAULT_MAX_CONFLICT_BYTES: u64 = 32 * 1024;",
            || swarmops_api::DEFAULT_MAX_CONFLICT_BYTES,
        ),
        Unit::Bytes,
        "land",
        Some("max-conflict-bytes"),
    ),
    paged(
        "OpLogReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_OP_LOG_LIMIT",
            API,
            "pub const DEFAULT_OP_LOG_LIMIT: usize = 50;",
            || bytes::to_u64(swarmops_api::DEFAULT_OP_LOG_LIMIT),
        ),
        Unit::Count("operations"),
        "op log",
        Some("limit"),
    ),
    paged(
        "OpLogReq",
        "max_changesets",
        code(
            "swarmops_api::DEFAULT_MAX_CHANGESETS",
            API,
            "pub const DEFAULT_MAX_CHANGESETS: usize = 20;",
            || bytes::to_u64(swarmops_api::DEFAULT_MAX_CHANGESETS),
        ),
        Unit::Count("changesets"),
        "op log",
        Some("max-changesets"),
    ),
    paged(
        "DeriveReq",
        "limit",
        code(
            "swarmops_api::DEFAULT_DERIVE_LIMIT",
            API,
            "pub const DEFAULT_DERIVE_LIMIT: usize = 1000;",
            || bytes::to_u64(swarmops_api::DEFAULT_DERIVE_LIMIT),
        ),
        Unit::Count("frames"),
        "derive",
        None,
    ),
];

/// Values that tune the implementation, or bound the store's layout where no request reaches:
/// no option sets them, and they are not part of the contract.
static INTERNAL: [Limit; 48] = [
    internal_value(
        "Writer lock wait",
        declared(
            "swarmops_store::meta::store::DEFAULT_LOCK_TIMEOUT",
            "crates/swarmops-store/src/meta/store.rs",
            "const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(10);",
            || 10,
        ),
        Unit::Seconds,
        "How long a write waits for the store's lock; a write that waits it out with its \
             request still unclaimed in the write queue fails with `E_BUSY`, and nothing of it \
             is recorded. A write that the lock's holder claimed into its batch waits past it \
             for its answer, up to the claimed write wait.",
    ),
    internal_value(
        "Claimed write wait",
        code(
            "swarmops_store::meta::queue::CLAIMED_WAIT",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const CLAIMED_WAIT: Duration = Duration::from_secs(60);",
            || swarmops_store::meta::queue::CLAIMED_WAIT.as_secs(),
        ),
        Unit::Seconds,
        "How long past the writer lock wait a write that the lock's holder claimed into its \
             batch waits for its answer: a holder stopped, or stuck, after its claim answers \
             nothing, and the write then fails with `E_BUSY`.",
    ),
    internal_value(
        "Index sync threads",
        declared(
            "swarmops_store::meta::store::DEFAULT_PARALLELISM",
            "crates/swarmops-store/src/meta/store.rs",
            "const DEFAULT_PARALLELISM: usize = 6;",
            || 6,
        ),
        Unit::Count("threads"),
        "How many threads a write transaction syncs the index files from: the six of a \
             FORMAT 3 store, the five of FORMAT 1 and 2.",
    ),
    internal_value(
        "Import frame",
        code(
            "swarmops_git::import::DEFAULT_FRAME_CHANGESETS",
            "crates/swarmops-git/src/import.rs",
            "pub const DEFAULT_FRAME_CHANGESETS: usize = 8_192;",
            || bytes::to_u64(swarmops_git::import::DEFAULT_FRAME_CHANGESETS),
        ),
        Unit::Count("changesets"),
        "How many changesets a journal frame of `git import` holds at most.",
    ),
    internal_value(
        "Import step budget",
        code(
            "swarmops_git::import::IMPORT_STEP_BUDGET",
            "crates/swarmops-git/src/import.rs",
            "pub const IMPORT_STEP_BUDGET: Duration = Duration::from_millis(100);",
            || {
                u64::try_from(swarmops_git::import::IMPORT_STEP_BUDGET.as_millis())
                    .unwrap_or(u64::MAX)
            },
        ),
        Unit::Millis,
        "How long one frame's commit of `git import`, and of the objects-only import of a \
             fetch or a `serve` push, may hold the writer lock: each frame after the first is \
             sized from the last one's cost to take about this long.",
    ),
    internal_value(
        "Import first frame",
        code(
            "swarmops_git::import::IMPORT_FIRST_FRAME",
            "crates/swarmops-git/src/import.rs",
            "pub const IMPORT_FIRST_FRAME: usize = 64;",
            || bytes::to_u64(swarmops_git::import::IMPORT_FIRST_FRAME),
        ),
        Unit::Count("changesets"),
        "How many changesets the first journal frame of `git import` holds: the frames \
             after it are sized by the step budget.",
    ),
    internal_value(
        "Import object batch",
        code(
            "swarmops_git::import::DEFAULT_OBJECT_BATCH_BYTES",
            "crates/swarmops-git/src/import.rs",
            "pub const DEFAULT_OBJECT_BATCH_BYTES: usize = 64 << 20;",
            || bytes::to_u64(swarmops_git::import::DEFAULT_OBJECT_BATCH_BYTES),
        ),
        Unit::Bytes,
        "How many bytes of new trees and blobs `git import` gathers before it stores \
             them.",
    ),
    internal_value(
        "Import busy retries",
        declared(
            "swarmops_git::import::BUSY_RETRIES",
            "crates/swarmops-git/src/import.rs",
            "const BUSY_RETRIES: usize = 3;",
            || 3,
        ),
        Unit::Count("retries"),
        "How many times `git import` makes a store call again that found the writer lock \
             held for its whole wait.",
    ),
    internal_value(
        "Raw batch",
        code(
            "swarmops_repo::MAX_RAW_BATCH",
            "crates/swarmops-repo/src/raw.rs",
            "pub const MAX_RAW_BATCH: usize = 65_535;",
            || bytes::to_u64(swarmops_repo::MAX_RAW_BATCH),
        ),
        Unit::Count("changesets"),
        "The most changesets one journal frame of `git import` holds, whatever its frame \
             size asks; one less in a FORMAT 3 store, whose frames end in a nonce.",
    ),
    internal_value(
        "Export branch walk",
        declared(
            "swarmops_git::export::BRANCH_WALK",
            "crates/swarmops-git/src/export.rs",
            "const BRANCH_WALK: usize = 1_000;",
            || 1_000,
        ),
        Unit::Count("commits"),
        "How many first parents of the branch's commit `git export` reads, looking for \
             the export of the head or of an ancestor of it, before it says the branch moved.",
    ),
    internal_value(
        "Export branch lock",
        declared(
            "swarmops_git::gix_sink::LOCK_TIMEOUT",
            "crates/swarmops-git/src/gix_sink.rs",
            "const LOCK_TIMEOUT: Duration = Duration::from_millis(100);",
            || 100,
        ),
        Unit::Millis,
        "How long `git export` tries a branch's lock, git's `core.filesRefLockTimeout` \
             default, so that two exports racing to one branch take turns.",
    ),
    internal_value(
        "Git file read whole",
        declared(
            "swarmops_git::gix_source::MAX_WHOLE_LEN",
            "crates/swarmops-git/src/gix_source.rs",
            "const MAX_WHOLE_LEN: u64 = 16 << 20;",
            || 16 * KIB * KIB,
        ),
        Unit::Bytes,
        "The longest file of the git directory (`HEAD` and other ref files, `config`, \
             `objects/info/alternates`) that `git import` reads into memory whole; a longer \
             one is refused unread.",
    ),
    internal_value(
        "Held conflict hunks",
        declared(
            "swarmops_repo::merge::MAX_HELD_HUNKS",
            "crates/swarmops-repo/src/merge.rs",
            "const MAX_HELD_HUNKS: usize = 128;",
            || 128,
        ),
        Unit::Count("hunks"),
        "The most conflict hunks a merge holds over all its files; past them, each \
             file's hunks are held as one that spans them.",
    ),
    internal_value(
        "Commit inline content",
        declared(
            "swarmops_ws::commit::INLINE_BYTES",
            "crates/swarmops-ws/src/commit.rs",
            "const INLINE_BYTES: u64 = 64 << 20;",
            || 64 * KIB * KIB,
        ),
        Unit::Bytes,
        "The most content bytes, as sent (inline or base64 text), that one commit request of \
             a workspace carries; a missing blob past what is left is stored with `blob_put` \
             first. \"A commit's contents\" still binds the whole commit.",
    ),
    internal_value(
        "MCP line buffer",
        declared(
            "swarmops_cli::mcp::LINE_KEEP",
            "crates/swarmops-cli/src/mcp.rs",
            "const LINE_KEEP: usize = 64 * 1024;",
            || 64 * KIB,
        ),
        Unit::Bytes,
        "The most bytes `mcp`'s line buffer keeps between messages.",
    ),
    internal_value(
        "Parents",
        declared(
            "swarmops_store::meta::parents::MAX_PARENTS",
            "crates/swarmops-store/src/meta/parents.rs",
            "pub(crate) const MAX_PARENTS: usize = 255;",
            || 255,
        ),
        Unit::Count("parents"),
        "The most parents a changeset's record holds (`details.store_limit` `parents`): \
             a commit has one parent.",
    ),
    internal_value(
        "Actor",
        declared(
            "swarmops_store::meta::store::MAX_ACTOR_LEN",
            "crates/swarmops-store/src/meta/store.rs",
            "const MAX_ACTOR_LEN: usize = 255;",
            || 255,
        ),
        Unit::Bytes,
        "The most bytes a ref move's actor takes (`details.store_limit` `actor_bytes`): \
             the agent name's limit keeps a request within it.",
    ),
    internal_value(
        "Records",
        declared(
            "swarmops_store::meta::frame::MAX_RECORDS",
            "crates/swarmops-store/src/meta/frame.rs",
            "pub(crate) const MAX_RECORDS: usize = 65_535;",
            || 65_535,
        ),
        Unit::Count("records"),
        "The most records one journal frame holds (`details.store_limit` `records`); in a \
             FORMAT 3 store each frame's nonce takes one of them, leaving 65,534 to the caller.",
    ),
    internal_value(
        "Features",
        code(
            "swarmops_store::MAX_FEATURES",
            "crates/swarmops-store/src/meta/features.rs",
            "pub const MAX_FEATURES: usize = 32;",
            || bytes::to_u64(swarmops_store::MAX_FEATURES),
        ),
        Unit::Count("features"),
        "The most features a FORMAT 3 store's `meta/features` lists: the optional record \
             kinds it holds.",
    ),
    internal_value(
        "Fact body",
        code(
            "swarmops_store::MAX_FACT_BODY",
            "crates/swarmops-store/src/meta/frame.rs",
            "pub const MAX_FACT_BODY: usize = 4_096;",
            || bytes::to_u64(swarmops_store::MAX_FACT_BODY),
        ),
        Unit::Bytes,
        "The longest body of a fact, a FORMAT 3 journal record: its free text lives in a blob \
             it names.",
    ),
    internal_value(
        "Run minimum",
        code(
            "swarmops_store::RUN_MIN",
            "crates/swarmops-store/src/meta/runs.rs",
            "pub const RUN_MIN: u64 = Index::COMPACT_THRESHOLD;",
            || swarmops_store::RUN_MIN,
        ),
        Unit::Count("records"),
        "How many index records past a FORMAT 3 store's sorted runs make a run of their own: \
             fewer stay a tail that lookups scan.",
    ),
    internal_value(
        "Run fan-out",
        code(
            "swarmops_store::RUN_FANOUT",
            "crates/swarmops-store/src/meta/runs.rs",
            "pub const RUN_FANOUT: u64 = 4;",
            || swarmops_store::RUN_FANOUT,
        ),
        Unit::Count("times"),
        "How many times longer than the run after it a FORMAT 3 sorted run stays apart; a \
             shorter one is merged with it.",
    ),
    internal_value(
        "Runs",
        code(
            "swarmops_store::MAX_RUNS",
            "crates/swarmops-store/src/meta/runs.rs",
            "pub const MAX_RUNS: usize = 64;",
            || bytes::to_u64(swarmops_store::MAX_RUNS),
        ),
        Unit::Count("runs"),
        "The most sorted runs a FORMAT 3 store's manifest lists.",
    ),
    internal_value(
        "Run backlog",
        code(
            "swarmops_store::RUN_BACKLOG_MAX",
            "crates/swarmops-store/src/meta/runs.rs",
            "pub const RUN_BACKLOG_MAX: u64 = 8 * RUN_MIN;",
            || swarmops_store::RUN_BACKLOG_MAX,
        ),
        Unit::Count("records"),
        "How many index records past a FORMAT 3 store's sorted runs a commit leaves before it \
             builds their run itself, once it unlocked; below it the caller or gc does.",
    ),
    internal_value(
        "Temp file grace",
        code(
            "swarmops_store::GC_TEMP_GRACE",
            "crates/swarmops-store/src/gc.rs",
            "pub const GC_TEMP_GRACE: Duration = Duration::from_hours(24);",
            || swarmops_store::GC_TEMP_GRACE.as_secs(),
        ),
        Unit::Seconds,
        "How old a temp file in `objects/tmp/` or `meta/derived/tmp/` must be before `gc` \
             removes it: a write in progress holds a younger one.",
    ),
    internal_value(
        "Read window",
        declared(
            "swarmops_store::meta::READ_WINDOW",
            "crates/swarmops-store/src/meta.rs",
            "pub(crate) const READ_WINDOW: u64 = 4_096;",
            || 4_096,
        ),
        Unit::Count("entries"),
        "How many entries of `journal.off`, an index column or a sorted view one read of the \
             store takes, so that no read allocates by a file's length.",
    ),
    internal_value(
        "Lookup hits",
        declared(
            "swarmops_store::meta::MAX_LOOKUP_HITS",
            "crates/swarmops-store/src/meta.rs",
            "pub(crate) const MAX_LOOKUP_HITS: usize = 4_096;",
            || 4_096,
        ),
        Unit::Count("changesets"),
        "The most changesets a lookup by id prefix or by delta hash gathers before it says \
             its answer was cut.",
    ),
    internal_value(
        "Serve refresh attempts",
        code(
            "swarmops_ops::serve::refresh::SERVE_REFRESH_ATTEMPTS",
            "crates/swarmops-ops/src/serve/refresh.rs",
            "pub const SERVE_REFRESH_ATTEMPTS: u32 = 8;",
            || u64::from(swarmops_ops::serve::refresh::SERVE_REFRESH_ATTEMPTS),
        ),
        Unit::Count("attempts"),
        "How many times `serve` reads a store ref again when the move of its export in \
             `serve.git` met another writer's, before the connection is refused, and the rounds \
             a refresh takes its snapshot in, the last with the lock held.",
    ),
    internal_value(
        "Serve pack cache",
        code(
            "swarmops_ops::serve::MAX_PACK_CACHE_BYTES",
            "crates/swarmops-ops/src/serve/packcache.rs",
            "pub const MAX_PACK_CACHE_BYTES: u64 = 4 << 30;",
            || swarmops_ops::serve::MAX_PACK_CACHE_BYTES,
        ),
        Unit::Bytes,
        "The packs `serve` keeps together in a store's `git/serve-cache/`, one for each \
             request of a fetch it answered: past it the least recently used are removed, \
             and a larger pack is sent and not kept.",
    ),
    internal_value(
        "Serve records",
        code(
            "swarmops_ops::serve::MAX_SERVE_RECORDS_BYTES",
            "crates/swarmops-ops/src/serve/records.rs",
            "pub const MAX_SERVE_RECORDS_BYTES: u64 = 64 << 20;",
            || swarmops_ops::serve::MAX_SERVE_RECORDS_BYTES,
        ),
        Unit::Bytes,
        "The records `serve` appends to a store's `git/serve-records.jsonl`, a line per \
             request it served: past it the file becomes `serve-records.1.jsonl`, replacing \
             the one older file.",
    ),
    internal_value(
        "Serve lock wait",
        declared(
            "swarmops_ops::serve::refresh::SERVE_LOCK_WAIT",
            "crates/swarmops-ops/src/serve/refresh.rs",
            "pub(crate) const SERVE_LOCK_WAIT: Duration = Duration::from_secs(10);",
            || 10,
        ),
        Unit::Seconds,
        "How long a refresh of `serve.git`, a push's or a land's export, and a preparation \
             wait for `git/serve.lock`, as long as the writer lock wait: past it the request \
             fails with `E_BUSY`.",
    ),
    internal_value(
        "Serve repair lock wait",
        declared(
            "swarmops_git::serve::repo::REPAIR_WAIT",
            "crates/swarmops-git/src/serve/repo.rs",
            "const REPAIR_WAIT: Duration = Duration::from_secs(10);",
            || 10,
        ),
        Unit::Seconds,
        "How long `serve` waits for `git/serve.lock` to make or repair `serve.git` when it \
             opens it, as long as the writer lock wait.",
    ),
    internal_value(
        "Batch members",
        code(
            "swarmops_store::meta::queue::MAX_BATCH",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const MAX_BATCH: usize = 32;",
            || bytes::to_u64(swarmops_store::MAX_BATCH),
        ),
        Unit::Count("members"),
        "The most writes the lock's holder commits in one batch, its own included, a journal \
             frame each, with one sync of the journal.",
    ),
    internal_value(
        "Batch planning budget",
        code(
            "swarmops_store::meta::queue::PLAN_BUDGET",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const PLAN_BUDGET: Duration = Duration::from_millis(50);",
            || u64::try_from(swarmops_store::PLAN_BUDGET.as_millis()).unwrap_or(u64::MAX),
        ),
        Unit::Millis,
        "How long the lock's holder plans the writes waiting in the queue, from the end of \
             its recovery: a write it has not planned by then waits for the next holder.",
    ),
    internal_value(
        "Queue request",
        code(
            "swarmops_store::meta::queue::REQUEST_MAX",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const REQUEST_MAX: usize = 64 * 1024;",
            || bytes::to_u64(swarmops_store::REQUEST_MAX),
        ),
        Unit::Bytes,
        "The longest request a write leaves in `meta/queue/` while it waits for the lock; a \
             longer one waits for the lock alone.",
    ),
    internal_value(
        "Queue answer",
        code(
            "swarmops_store::meta::queue::ANSWER_MAX",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const ANSWER_MAX: usize = 1024 * 1024;",
            || bytes::to_u64(swarmops_store::ANSWER_MAX),
        ),
        Unit::Bytes,
        "The longest answer the lock's holder writes to a write it committed for it; a write \
             whose answer would be longer is declined, and runs alone.",
    ),
    internal_value(
        "Answer poll",
        code(
            "swarmops_store::meta::queue::ANSWER_POLL",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const ANSWER_POLL: Duration = Duration::from_millis(1);",
            || u64::try_from(swarmops_store::ANSWER_POLL.as_millis()).unwrap_or(u64::MAX),
        ),
        Unit::Millis,
        "How often a write waiting in the queue looks for its answer.",
    ),
    internal_value(
        "Group lock poll",
        code(
            "swarmops_ops::check::GROUP_LOCK_POLL",
            CHECK,
            "pub const GROUP_LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(250);",
            || u64::try_from(swarmops_ops::check::GROUP_LOCK_POLL.as_millis()).unwrap_or(u64::MAX),
        ),
        Unit::Millis,
        "How long `check run` pauses between two tries of a group's lock that another run holds; \
             a group's wait is counted in these pauses, four to the second.",
    ),
    internal_value(
        "Queue manifest",
        code(
            "swarmops_store::meta::queue::MANIFEST_MAX",
            "crates/swarmops-store/src/meta/queue.rs",
            "pub const MANIFEST_MAX: usize = (MAX_BATCH - 1) * (ANSWER_MAX + 64) + 64;",
            || bytes::to_u64(swarmops_store::meta::queue::MANIFEST_MAX),
        ),
        Unit::Bytes,
        "The longest manifest the lock's holder leaves in `meta/queue/` before it claims the \
             other members of its batch: per member at most an answer and 64 bytes. The next \
             holder settles a dead one's batch from it, and reads no more of it.",
    ),
    internal_value(
        "Wire protocol",
        code(
            "swarmops_api::WIRE_PROTOCOL",
            "crates/swarmops-api/src/wire.rs",
            "pub const WIRE_PROTOCOL: u32 = 1;",
            || u64::from(swarmops_api::WIRE_PROTOCOL),
        ),
        Unit::Count("version"),
        "The protocol of the native wire between two stores that this build speaks: a \
             request names its protocol, and a peer refuses one it does not take before it \
             reads the request.",
    ),
    internal_value(
        "Wire line",
        code(
            "swarmops_api::MAX_WIRE_LINE",
            "crates/swarmops-api/src/wire.rs",
            "pub const MAX_WIRE_LINE: usize = 1024 * 1024;",
            || bytes::to_u64(swarmops_api::MAX_WIRE_LINE),
        ),
        Unit::Bytes,
        "The longest request or answer line of the native wire: a longer request is refused \
             before a byte is sent, and a longer answer ends the session.",
    ),
    internal_value(
        "Check memory, first sample",
        declared(
            "swarmops_ws::run::MEM_SAMPLE_FIRST",
            WS_RUN,
            "const MEM_SAMPLE_FIRST: Duration = Duration::from_millis(100);",
            || 100,
        ),
        Unit::Millis,
        "How long after a check of `check run` starts its process group's resident memory is \
             first sampled, on Linux: a check over before then has no `peak_rss_kib` in its run \
             line.",
    ),
    internal_value(
        "Check memory, sample interval",
        declared(
            "swarmops_ws::run::MEM_SAMPLE_EVERY",
            WS_RUN,
            "const MEM_SAMPLE_EVERY: Duration = Duration::from_secs(1);",
            || 1,
        ),
        Unit::Seconds,
        "How long after one sample of a running check's memory the next is taken: each is a \
             pass over `/proc`, and what the group held between two is not seen. Not measured.",
    ),
    internal_value(
        "Wire ids",
        code(
            "swarmops_api::MAX_WIRE_IDS",
            "crates/swarmops-api/src/wire.rs",
            "pub const MAX_WIRE_IDS: usize = 10_000;",
            || bytes::to_u64(swarmops_api::MAX_WIRE_IDS),
        ),
        Unit::Count("ids"),
        "The most ids one list of a native wire request or result carries; longer lists \
             page.",
    ),
    internal_value(
        "Wire chunk",
        code(
            "swarmops_api::MAX_CHUNK_BYTES",
            "crates/swarmops-api/src/wire.rs",
            "pub const MAX_CHUNK_BYTES: u64 = 64 * 1024 * 1024;",
            || swarmops_api::MAX_CHUNK_BYTES,
        ),
        Unit::Bytes,
        "The most record bytes one chunk of objects on the native wire holds; one object \
             alone may be longer, up to the store's object bound. A longer chunk is refused \
             before its records are read.",
    ),
    internal_value(
        "Wire stall",
        code(
            "swarmops_api::WIRE_STALL_SECS",
            "crates/swarmops-api/src/wire.rs",
            "pub const WIRE_STALL_SECS: u64 = 300;",
            || swarmops_api::WIRE_STALL_SECS,
        ),
        Unit::Seconds,
        "How long a native wire session waits for a byte from its peer: past it, the session \
             ends with `E_REMOTE_UNREACHABLE`, `details.cause` `timeout`, retryable.",
    ),
    internal_value(
        "Tag batch",
        code(
            "swarmops_repo::TAG_BATCH",
            "crates/swarmops-repo/src/tag.rs",
            "pub const TAG_BATCH: usize = 64;",
            || bytes::to_u64(swarmops_repo::TAG_BATCH),
        ),
        Unit::Count("tags"),
        "The most tags one journal frame creates, as many as a `ref txn` moves: a batch of \
             tags is a frame, and a write transaction, for each this many.",
    ),
    internal_value(
        "Report time slack",
        code(
            "swarmops_ops::check::REPORT_FRESH_SLACK",
            "crates/swarmops-ops/src/check/intake.rs",
            "pub const REPORT_FRESH_SLACK: Duration = Duration::from_secs(1);",
            || swarmops_ops::check::REPORT_FRESH_SLACK.as_secs(),
        ),
        Unit::Seconds,
        "How much earlier than its check's start a declared report's modification time may be \
             and the report still be this run's: an older one, or one that did not change \
             during the check, is `stale` and not read. A file system's clock may be coarser \
             than the wall clock's.",
    ),
];

// ---- The page ----

/// Renders `limits.md`.
pub(super) fn page() -> Page {
    Page {
        name: FILE.to_owned(),
        text: render(),
    }
}

/// The page's text.
fn render() -> String {
    let mut out = String::new();

    // 1. Title and how to read the page.
    let _ = writeln!(out, "{GENERATED}\n");
    let _ = writeln!(out, "# Limits\n");
    let _ = writeln!(
        out,
        "The limits of the SwarmOps contract: what a request may hold, with the error a request \
         past a limit gets, and how far a response goes before it leaves the rest out. Each \
         limit names the constant that sets it, so a value here is the code's. Then the \
         defaults a paged request takes, the bounds the JSON Schema states, and, apart, \
         internal values that are not part of the contract.\n"
    );

    // 2. The limits a request is refused past.
    let _ = writeln!(out, "## Contract limits\n");
    limits_table(&mut out, &CONTRACT, Column::Error);
    for limit in &CONTRACT {
        limit_section(&mut out, limit);
    }

    // 3. The bounds a response keeps without an error.
    let _ = writeln!(out, "## Bounds without an error\n");
    let _ = writeln!(
        out,
        "A response past these leaves the rest out, and says so in its fields; nothing \
         fails.\n"
    );
    limits_table(&mut out, &BOUNDS, Column::Commands);
    for limit in &BOUNDS {
        limit_section(&mut out, limit);
    }

    // 4. The defaults, the schema's bounds, the internal values, the note.
    defaults_section(&mut out);
    schema_bounds(&mut out);
    internal_section(&mut out);
    details(&mut out);
    trim_end(out)
}

/// The last column of a limits table: the error, or the commands for a bound without one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Error,
    Commands,
}

/// The table of `limits`, each linked to its section.
fn limits_table(out: &mut String, limits: &[Limit], last: Column) {
    let header = match last {
        Column::Error => "Error",
        Column::Commands => "Commands",
    };
    let _ = writeln!(out, "| Limit | Value | Constant | {header} |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    for limit in limits {
        let tail = match last {
            Column::Error if limit.errors.is_empty() => NO_ERROR.to_owned(),
            Column::Error => error_links(limit.errors),
            Column::Commands => command_links(limit.commands),
        };
        let _ = writeln!(
            out,
            "| [{0}](#{1}) | {2} | `{3}` | {tail} |",
            limit.name,
            slug(limit.name),
            amount(limit.constant.value(), limit.unit),
            limit.constant.path
        );
    }
    out.push('\n');
}

/// One limit's section: what it bounds, then its facts.
fn limit_section(out: &mut String, limit: &Limit) {
    let _ = writeln!(out, "### {}\n", limit.name);
    paragraphs(out, limit.what);

    // The facts, one a line.
    let constant = &limit.constant;
    let _ = writeln!(out, "- Value: {}.", amount(constant.value(), limit.unit));
    let _ = writeln!(
        out,
        "- Constant: `{}`, in `{}`.",
        constant.path, constant.file
    );
    let _ = writeln!(out, "- Commands: {}.", command_links(limit.commands));
    if !limit.errors.is_empty() {
        let _ = writeln!(out, "- Error: {}.", error_links(limit.errors));
    }
    out.push('\n');
}

/// The paging defaults, each with the request field and the flag that set it.
fn defaults_section(out: &mut String) {
    let _ = writeln!(out, "## Defaults\n");
    let _ = writeln!(
        out,
        "What a paged request takes when it does not say. The command line's flag has the same \
         default, and a request over MCP that leaves the field out takes it too.\n"
    );
    let _ = writeln!(
        out,
        "| Command | Flag | Request field | Default | Constant |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for row in &DEFAULTS {
        let flag = row
            .flag
            .map_or_else(|| "none".to_owned(), |flag| format!("`--{flag}`"));
        let _ = writeln!(
            out,
            "| {} | {flag} | [`{}`]({SCHEMA_TYPES}#{}) `{}` | {} | `{}` |",
            command_links(&[row.command]),
            row.request,
            slug(row.request),
            row.field,
            amount(row.constant.value(), row.unit),
            row.constant.path
        );
    }
    out.push('\n');
}

/// Every bound a request type's JSON Schema states: a minimum above 0, a maximum, a length, a
/// pattern.
fn schema_bounds(out: &mut String) {
    let _ = writeln!(out, "## Bounds in the JSON Schema\n");
    let _ = writeln!(
        out,
        "The bounds `swarmops schema` states on a field, beside the integer formats' own. A \
         request that breaks one is `E_INVALID_ARG`.\n"
    );
    let _ = writeln!(out, "| Type | Field | Bound |");
    let _ = writeln!(out, "| --- | --- | --- |");
    for (name, field, bound) in stated_bounds() {
        let _ = writeln!(
            out,
            "| [`{name}`]({SCHEMA_TYPES}#{}) | `{field}` | {} |",
            slug(&name),
            cell(&bound)
        );
    }
    out.push('\n');
}

/// The bounds the schema states, by type and field in name order: `(type, field, bound)`.
fn stated_bounds() -> Vec<(String, String, String)> {
    let all = swarmops_api::schema_for_all();
    let mut rows = Vec::new();
    let Some(types) = all.as_object() else {
        return rows;
    };
    for (name, schema) in types {
        let Some(properties) = schema["properties"].as_object() else {
            continue;
        };
        for (field, property) in properties {
            let bound = schema_bound(property);
            if bound.is_empty() {
                continue;
            }
            rows.push((name.clone(), field.clone(), bound));
        }
    }
    rows
}

/// A field's stated bound as a phrase, or nothing: the minimum 0 of an unsigned format is the
/// format's, not a bound.
fn schema_bound(property: &Value) -> String {
    let mut parts = Vec::new();

    // 1. A range of numbers.
    let minimum = property["minimum"].as_u64().filter(|min| *min > 0);
    let maximum = property["maximum"].as_u64();
    match (minimum, maximum) {
        (Some(min), Some(max)) => parts.push(format!("{min} to {max}")),
        (Some(min), None) => parts.push(format!("at least {min}")),
        (None, Some(max)) => parts.push(format!("at most {max}")),
        (None, None) => {}
    }

    // 2. A string's length and grammar.
    if let Some(max) = property["maxLength"].as_u64() {
        parts.push(format!("at most {max} characters"));
    }
    if let Some(pattern) = property["pattern"].as_str() {
        parts.push(format!("matches `{pattern}`"));
    }
    parts.join("; ")
}

/// The internal values, apart from the contract.
fn internal_section(out: &mut String) {
    let _ = writeln!(out, "## Internal values\n");
    let _ = writeln!(
        out,
        "Not part of the contract: these tune the implementation, or bound the store's layout \
         where no request reaches. No option sets them; they are listed for operators, and a \
         release can change them.\n"
    );
    let _ = writeln!(out, "| Value | Amount | Constant | What it does |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    for value in &INTERNAL {
        let _ = writeln!(
            out,
            "| {} | {} | `{}` | {} |",
            value.name,
            amount(value.constant.value(), value.unit),
            value.constant.path,
            cell(value.what)
        );
    }
    out.push('\n');
}

/// The hand-written note, under `## Details`, its links a folder higher.
fn details(out: &mut String) {
    let Ok(note) = fs::read_to_string(reference_dir().join(NOTE)) else {
        return;
    };
    let _ = writeln!(out, "## Details\n");
    let _ = writeln!(out, "{}\n", relink(note.trim()));
}

/// A note's text as the page shows it, a folder higher: `](../` becomes `](`.
fn relink(note: &str) -> String {
    note.replace("](../", "](")
}

// ---- Words ----

/// A value with its unit: `67,108,864 bytes (64 MiB)`, `64 levels`, `10 s`.
fn amount(value: u64, unit: Unit) -> String {
    let number = grouped(value);
    match unit {
        Unit::Bytes => match binary(value) {
            Some(short) => format!("{number} bytes ({short})"),
            None => format!("{number} bytes"),
        },
        Unit::Seconds => format!("{number} s"),
        Unit::Millis => format!("{number} ms"),
        Unit::Count(things) => format!("{number} {things}"),
    }
}

/// A byte count in the largest binary unit that divides it, from KiB: `64 MiB`.
fn binary(value: u64) -> Option<String> {
    let units = [("GiB", KIB * KIB * KIB), ("MiB", KIB * KIB), ("KiB", KIB)];
    units
        .iter()
        .find(|(_, size)| value >= *size && value.is_multiple_of(*size))
        .map(|(name, size)| format!("{} {name}", grouped(value / size)))
}

/// A number with a comma between each three digits: `65,535`.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        let left = digits.len() - i;
        if i > 0 && left.is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Each command linked to its page: `[`commit`](commands/commit.md)`.
fn command_links(commands: &[&str]) -> String {
    let links: Vec<String> = commands
        .iter()
        .map(|command| {
            let path: Vec<String> = command.split(' ').map(str::to_owned).collect();
            format!("[`{command}`]({}/{})", command_page::DIR, file_name(&path))
        })
        .collect();
    links.join(", ")
}

/// Each error code linked to its section of `errors.md`.
fn error_links(errors: &[ErrorCode]) -> String {
    let links: Vec<String> = errors
        .iter()
        .map(|code| format!("[`{0}`](errors.md#{1})", code.as_str(), slug(code.as_str())))
        .collect();
    links.join(", ")
}

// ---- Tests ----

/// The value of a declaration's right-hand side: an integer (`65_535`), two joined by `*` or
/// `<<`, or `Duration::from_secs(n)` / `Duration::from_millis(n)` by its `n`. `None` for
/// anything else.
fn evaluate(decl: &str) -> Option<u64> {
    let (_, rhs) = decl.split_once(" = ")?;
    let rhs = rhs.strip_suffix(';')?.trim();

    // 1. A duration, by its number.
    let duration = ["Duration::from_secs(", "Duration::from_millis("]
        .iter()
        .find_map(|call| rhs.strip_prefix(call)?.strip_suffix(')'));
    if let Some(n) = duration {
        return integer(n);
    }

    // 2. Two integers joined by an operator, or one.
    if let Some((a, b)) = rhs.split_once(" << ") {
        return integer(a)?.checked_shl(u32::try_from(integer(b)?).ok()?);
    }
    if let Some((a, b)) = rhs.split_once(" * ") {
        return integer(a)?.checked_mul(integer(b)?);
    }
    integer(rhs)
}

/// An integer literal, `_` between its digits allowed.
fn integer(text: &str) -> Option<u64> {
    text.trim().replace('_', "").parse().ok()
}

/// Every constant of the page, by the name of its row.
fn constants() -> Vec<(String, &'static Constant)> {
    let limits = CONTRACT.iter().chain(&BOUNDS).chain(&INTERNAL);
    let mut out: Vec<(String, &'static Constant)> = limits
        .map(|limit| (limit.name.to_owned(), &limit.constant))
        .collect();
    for row in &DEFAULTS {
        out.push((format!("{} {}", row.request, row.field), &row.constant));
    }
    out
}

/// Each constant is declared as the page says, in the file it names, and a private one's value
/// is its declaration's.
#[test]
fn values_match_the_code() {
    let root = reference_dir().join("../..");
    for (name, constant) in constants() {
        // 1. The declaration is in its file, and names the constant the path does.
        let text = fs::read_to_string(root.join(constant.file))
            .unwrap_or_else(|e| panic!("{name}: {}: {e}", constant.file));
        assert!(
            text.contains(constant.decl),
            "{name}: {} does not declare `{}`",
            constant.file,
            constant.decl
        );
        let item = constant.path.rsplit("::").next().unwrap();
        assert!(
            constant.decl.contains(&format!("const {item}:")),
            "{name}: `{}` declares no {item}",
            constant.decl
        );

        // 2. A private constant's value is what its declaration gives.
        if constant.origin == Origin::Declared {
            assert_eq!(
                evaluate(constant.decl),
                Some(constant.value()),
                "{name}: `{}`",
                constant.decl
            );
        }
    }
}

/// The limits that public functions check hold at their values: 255 bytes pass, 256 fail.
#[test]
fn checked_limits_hold() {
    let name = |len: usize| format!("a/{}", "b".repeat(len - 2));
    assert!(swarmops_api::Identity::parse(&name(255)).is_ok());
    assert!(swarmops_api::Identity::parse(&name(256)).is_err());

    let release = |len: usize| format!("release/{}", "x".repeat(len - "release/".len()));
    assert!(swarmops_store::check_ref_name(&release(255)).is_ok());
    assert!(swarmops_store::check_ref_name(&release(256)).is_err());
}

/// Each command a row names exists, and each default is the command's flag default and the
/// schema's.
#[test]
fn defaults_and_commands_match() {
    let leaves = all_leaves();
    let find = |command: &str| {
        leaves
            .iter()
            .find(|leaf| leaf.path.join(" ") == command)
            .unwrap_or_else(|| panic!("{command}: no such command"))
    };

    // 1. Every named command exists.
    let limits = CONTRACT.iter().chain(&BOUNDS);
    for limit in limits {
        for command in limit.commands {
            find(command);
        }
    }

    // 2. A default is the flag's and the schema's.
    let all = swarmops_api::schema_for_all();
    for row in &DEFAULTS {
        let field = &all[row.request]["properties"][row.field];
        assert_eq!(
            field["default"].as_u64(),
            Some(row.constant.value()),
            "{} {}: the schema's default",
            row.request,
            row.field
        );
        let leaf = find(row.command);
        let Some(flag) = row.flag else {
            continue;
        };
        let arg = leaf
            .cmd
            .get_arguments()
            .find(|arg| arg.get_long() == Some(flag))
            .unwrap_or_else(|| panic!("{}: no --{flag}", row.command));
        let default: Vec<String> = arg
            .get_default_values()
            .iter()
            .map(|value| value.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            default,
            [row.constant.value().to_string()],
            "{} --{flag}",
            row.command
        );
    }
}

/// The agent name's commands are `whoami`, `mcp`, `serve` and every command whose page says it
/// needs an identity.
#[test]
fn identity_commands_match() {
    let agent = CONTRACT
        .iter()
        .find(|limit| limit.name == "Agent name")
        .unwrap();
    let mut want: Vec<String> = vec!["whoami".to_owned(), "mcp".to_owned(), "serve".to_owned()];
    for leaf in all_leaves() {
        let page = reference_dir()
            .join(command_page::DIR)
            .join(file_name(&leaf.path));
        let text = fs::read_to_string(&page).unwrap_or_default();
        if text.contains("\nidentity_required: true\n") {
            want.push(leaf.path.join(" "));
        }
    }
    let mut got: Vec<String> = agent.commands.iter().map(|c| (*c).to_owned()).collect();
    want.sort();
    got.sort();
    assert_eq!(got, want);
}

/// The bounds a write or a serve request can wait on, or hold in memory, have rows: the claimed
/// write's wait, the queue's manifest, `serve.lock`'s waits and a commit's inline content.
#[test]
fn waits_and_buffers_are_listed() {
    let listed: Vec<&str> = constants()
        .into_iter()
        .map(|(_, constant)| constant.path)
        .collect();
    let want = [
        "swarmops_store::meta::queue::CLAIMED_WAIT",
        "swarmops_store::meta::queue::MANIFEST_MAX",
        "swarmops_ops::serve::refresh::SERVE_LOCK_WAIT",
        "swarmops_git::serve::repo::REPAIR_WAIT",
        "swarmops_ws::commit::INLINE_BYTES",
    ];
    for path in want {
        assert!(listed.contains(&path), "{path}: no row");
    }
}

/// Numbers and declarations read as the page needs.
#[test]
fn words_are_sound() {
    assert_eq!(grouped(67_108_864), "67,108,864");
    assert_eq!(grouped(999), "999");
    assert_eq!(amount(64 << 20, Unit::Bytes), "67,108,864 bytes (64 MiB)");
    assert_eq!(amount(255, Unit::Bytes), "255 bytes");
    assert_eq!(
        amount(31_746 * KIB, Unit::Bytes),
        "32,507,904 bytes (31,746 KiB)"
    );
    assert_eq!(evaluate("const A: u64 = 24 * 1024;"), Some(24_576));
    assert_eq!(evaluate("const A: u64 = 16 << 20;"), Some(16 << 20));
    assert_eq!(
        evaluate("const A: Duration = Duration::from_secs(10);"),
        Some(10)
    );
    assert_eq!(evaluate("const A: usize = 8_000;"), Some(8000));
    assert_eq!(
        relink("[a](../errors.md) [b](#b)"),
        "[a](errors.md) [b](#b)"
    );
}
