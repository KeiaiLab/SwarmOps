//! The command line (operations spec §1): global flags, one subcommand per operation, and the
//! operation's name each subcommand stands for in the envelope.

use std::ffi::OsString;
use std::path::Path;

use camino::Utf8PathBuf;
use clap::error::ErrorKind;
use clap::{
    ArgGroup, ArgMatches, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum,
};
use swarmops_api::remote::{DEFAULT_REMOTE, DEFAULT_SYNC_STATUS_LIMIT};
use swarmops_api::{
    CheckOutcome, CheckSelection, CheckStage, DEFAULT_CHECK_LOG_TAIL, DEFAULT_CHECK_RUNS_LIMIT,
    RefTxnMoveIn, Rev,
};
use swarmops_api::{
    DEFAULT_ANCESTRY_LIMIT, DEFAULT_DIFF_CONTEXT, DEFAULT_DIFF_LIMIT, DEFAULT_DIFF_MAX_BYTES,
    DEFAULT_LOG_LIMIT, DEFAULT_MAX_BYTES, DEFAULT_MAX_CHANGES, DEFAULT_MAX_CHANGESETS,
    DEFAULT_OP_LOG_LIMIT, DEFAULT_PATH_HISTORY_LIMIT, DEFAULT_READ_TREE_LIMIT, ForgeKind,
    LineRange, LossyClass,
};
use swarmops_api::{DEFAULT_BLOB_GET_MAX_BYTES, DEFAULT_CHECK_TIMEOUT_S, DEFAULT_WS_STATUS_LIMIT};
use swarmops_api::{DEFAULT_MAX_ATTEMPTS, DEFAULT_MAX_CONFLICT_BYTES};
use swarmops_ws::queue::QUEUE_INFLIGHT_DEFAULT;

use crate::{help, output};

/// The envelope's `op` for a command line that names no operation.
pub const NO_OP: &str = "swarmops";

/// The operations whose stdout carries a protocol, not an envelope: what they would print before
/// it goes to stderr. `auth git-credential`'s is git's credential protocol, which it writes
/// itself.
const PROTOCOL_OPS: [&str; 3] = ["mcp", "serve", "auth_git_credential"];

/// The operation `serve --prepare` names: no protocol on its stdout.
pub const SERVE_PREPARE: &str = "serve_prepare";

/// The operations besides [`PROTOCOL_OPS`] that automatic update never follows
/// ([`update_follows`]): the detached run a ref move starts, what an agent harness runs on its
/// own events, and `update` itself, which automatic update runs.
const NO_UPDATE_AFTER: [&str; 3] = [SERVE_PREPARE, "ws_hook", "update"];

/// Whether a run of operation `op` that went well is followed by automatic update's look for a
/// newer release: every operation but those whose stdout carries a protocol, which a program
/// starts and no person waits for, and those of [`NO_UPDATE_AFTER`].
pub(crate) fn update_follows(op: &str) -> bool {
    !PROTOCOL_OPS.contains(&op) && !NO_UPDATE_AFTER.contains(&op)
}

// The help of `--expect`, as `help` (`-h`) and `long_help` (`--help`) strings rather than doc
// comments, which rustdoc would read `<actual>` in as HTML.

/// `--expect`'s short help.
const EXPECT_HELP: &str = "The changeset the ref holds now: a full id, not a ref name";

/// `ref set --expect`'s long help.
const SET_EXPECT_LONG_HELP: &str = "The changeset the ref holds now.

Give the full changeset id you read (from ref list, show, log or a commit's result). A ref \
name or a relative revision such as main~1 is read from the store when the command runs \
instead of pinning the id you read: the ref's own name always matches (a deleted ref errors \
instead), so the compare-and-swap protects nothing, and main~1 on main never matches. An id \
prefix pins the id you read only until another changeset shares it; then it is E_AMBIGUOUS_ID.

After E_CAS_MISMATCH, land your change instead (swarmops land merges it onto the ref's head), or \
re-apply your edits to the content at the error's `actual`, commit with --parent <actual>, then \
retry with --expect <actual>. Do not re-send your old whole-file puts: they would revert the \
winner's edits to shared files.";

/// `ref delete --expect`'s long help.
const DELETE_EXPECT_LONG_HELP: &str = "The changeset the ref holds now.

Give the full changeset id you read (from ref list, show, log or a commit's result). A ref \
name or a relative revision such as main~1 is read from the store when the command runs \
instead of pinning the id you read: the ref's own name always matches (a deleted ref errors \
instead), so the compare-and-swap protects nothing, and main~1 on main never matches. An id \
prefix pins the id you read only until another changeset shares it; then it is E_AMBIGUOUS_ID.

After E_CAS_MISMATCH, the ref holds the error's `actual`, which someone else moved it to: look \
at it (swarmops show <actual>) before you delete it with --expect <actual>.";

/// `commit --advance`'s short help.
const ADVANCE_HELP: &str =
    "Also move REF to the new changeset, in the same transaction, if REF still names --parent";

/// `commit --advance`'s long help.
const ADVANCE_LONG_HELP: &str = "Also move REF (main or release/<name>, and in a FORMAT 2 \
store a branch such as feature/x; never a tag) to the new changeset, in the same transaction: \
both are recorded, or neither.

The move happens only if REF still names --parent (for a root commit, only if REF does not exist \
yet), so it is always a one-step fast-forward. Give --parent as the full changeset id you read \
REF at (from ref list, show, log or a commit's result): a ref name resolves when the command \
runs, and without --parent the commit builds on REF's head as it is then, so the move catches \
only a race from that moment on.

After E_CAS_MISMATCH nothing was recorded, neither the changeset nor the move: commit your \
change without --advance and land it (swarmops land merges it onto REF's head), or re-apply your \
edits to the content at the error's `actual` and commit with --parent <actual> --advance REF. Do \
not re-send your old whole-file puts: they would revert the winner's edits to shared files.";

/// `git import`'s short help.
const GIT_IMPORT_HELP: &str = "Bring a git repository's history in: every commit --ref reaches \
that the store does not hold, then move --into to it";

/// `git import`'s long help.
const GIT_IMPORT_LONG_HELP: &str = "Bring a git repository's history in: every commit --ref \
reaches that the store does not hold becomes a changeset, parents first, and --into moves to the \
changeset of --ref's commit, created if it does not exist.

The repository is read on this host, at PATH, relative to the working directory: a work tree, \
which holds .git, or a bare repository. Each changeset keeps its git commit's id in its git.oid \
metadata, and its author and committer in its signatures; it records no agent. Run again, it takes \
only the commits after the one --into's head holds, and writes nothing when that is --ref's \
commit. A head that holds no git commit, or one --ref does not reach, fails with \
E_GIT_IMPORT_DIVERGED (exit 3), and nothing is written. In the result, imported counts the \
commits that became changesets, and skipped counts the commits the store held already that the \
walk stopped at (1 for an import run again), not every commit the store holds.

Content a changeset cannot hold as git has it is refused by class (E_GIT_IMPORT_LOSSY, naming \
the commit, the path and the class) unless --lossy allows that class: then it is dropped or \
normalized, and the changeset names the class in its git.lossy metadata. A commit the store holds \
already is reused as it is, even one an earlier import took with --lossy.

--into takes any ref name the store's format takes but a remote-tracking one (remote/<r>/<path>, \
E_REF_NAME_INVALID reserved); a FORMAT 2 name in a FORMAT 1 store is E_FORMAT_REQUIRED.";

/// `git import --ref`'s help.
const GIT_REF_HELP: &str =
    "The commit to import, with every commit it reaches: HEAD, a ref's name or a commit id";

/// `git import --into`'s help.
const GIT_INTO_HELP: &str = "The ref to move to that commit's changeset: main or release/<name>, \
and in a FORMAT 2 store a branch (feature/x) or a tag (tags/v1, created, never moved)";

/// `git import --lossy`'s help.
const GIT_LOSSY_HELP: &str =
    "A class of content to drop or normalize instead of refusing it, or all; repeatable";

/// `git import --gitlinks`'s help.
const GIT_GITLINKS_HELP: &str = "What to do with a submodule's entry: refuse it, or drop it as \
--lossy gitlinks does; given, it decides that class whatever --lossy says";

/// `git export`'s short help.
const GIT_EXPORT_HELP: &str = "Send the store's history to git: write every commit of --ref's \
history that --branch's last export does not reach into the git repository at PATH, then move \
--branch to it";

/// `git export`'s long help.
const GIT_EXPORT_LONG_HELP: &str = "Send the store's history to git: every commit of --ref's \
history that the last export into --branch does not reach is written into the git repository at \
PATH, parents first, made durable, and --branch moves to the export of --ref's head, created if it \
does not exist.

The repository is written on this host, at PATH, relative to the working directory: a bare \
repository (git init --bare makes one), or a work tree, which holds .git and whose checked-out \
branch is refused (E_INVALID_ARG). A changeset imported from git exports to the commit it came from, byte for byte; \
one made in the store exports to a commit with its own signatures and SwarmOps-* trailers, the \
same commit every time. Run again, it writes only what the branch does not reach, and nothing \
when the branch is at the export of --ref's head. It needs no identity. A new branch in a \
repository that holds its commits loose reads each object back before it trusts it \
(objects_checked), which can take seconds and write nothing; a packed repository (git gc) skips \
that.

A branch at a commit that is no export of --ref's head or of an ancestor of it fails with \
E_GIT_EXPORT_DIVERGED (exit 3), details.reason saying why, and nothing is written; --force moves \
it all the same, still by compare-and-swap. Then git push sends the branch on.

--ref takes any ref name the store's format takes but a remote-tracking one (remote/<r>/<path>, \
E_REF_NAME_INVALID reserved); a FORMAT 2 name in a FORMAT 1 store is E_FORMAT_REQUIRED.";

/// `git export --ref`'s help.
const GIT_EXPORT_REF_HELP: &str = "The store ref whose history to export: main or release/<name>, \
and in a FORMAT 2 store a branch (feature/x) or a tag (tags/v1)";

/// `git export --branch`'s help.
const GIT_EXPORT_BRANCH_HELP: &str = "The git branch to write, refs/heads/<BRANCH>: main, or a trunk named otherwise, such as stable";

/// `git export --force`'s help.
const GIT_EXPORT_FORCE_HELP: &str = "Move a branch that diverged all the same, replacing what git \
holds there (by compare-and-swap; never a checked-out branch)";

/// `commit --key`'s short help.
const KEY_HELP: &str =
    "A uuid v7 that makes a retry safe: the same commit run again replays (replayed: true)";

/// `commit --key`'s long help.
const KEY_LONG_HELP: &str = "A uuid v7 (RFC 9562) that makes a retry of this commit safe: make a \
new one for each commit, and give it again only to retry that commit.

The commit signs at the key's time, to the second, and records the key as its commit_key \
metadata, so the same command run again on the same parent makes the same changeset, which the \
store holds already: the result says replayed: true, with the first run's changeset, and \
nothing is written. A commit whose parent is the changeset its key made (without --parent, \
main's head, or REF's with --advance) replays that changeset instead of committing it again on \
top of itself.

Give --parent as the full changeset id you read: without it the commit builds on main's head \
(REF's, with --advance) as it is when the command runs, so a retry after that head moved to \
another changeset commits again, on the new head.";

/// `ref set NAME`'s help.
const REF_SET_NAME_HELP: &str =
    "main or release/<name>, and in a FORMAT 2 store a branch (feature/x) or a tag (tags/v1)";

/// `land --target`'s help.
const TARGET_HELP: &str =
    "The ref to land on: main or release/<name>, and in a FORMAT 2 store a branch (feature/x)";

/// `land --key`'s short help.
const LAND_KEY_HELP: &str =
    "Makes a retry safe: the same land run again replays it (status: replayed)";

/// `land --key`'s long help.
const LAND_KEY_LONG_HELP: &str = "Makes a retry of this land safe: 1 to 64 letters, digits and \
'-', such as a uuid v7. Make a new one for each change you land, and give it again only to retry \
that land.

A land with a key first looks down the ref's first parents, to the change's base, for a \
changeset landed with the same key: one squashed from this HEAD is the land made before, which \
the land replays (status: replayed) without writing anything; one from another head is \
E_INVALID_ARG. A key not found there is looked for on the other main, release and branch refs: \
one that landed on another target is E_INVALID_ARG too, and details.target names the ref. \
Without a key, the same land run again finds its change on the ref already: \
E_NOTHING_TO_LAND.";

/// `rebase --onto`'s help.
const ONTO_HELP: &str = "The ref to rebase onto: main or release/<name>, and in a FORMAT 2 \
store a branch (feature/x) or a tag (tags/v1)";

/// `rebase --key`'s help.
const REBASE_KEY_HELP: &str = "A uuid v7 that makes a retry safe: the same rebase onto the same \
head replays (status: replayed)";

/// `land --expect-target`'s help.
const EXPECT_TARGET_HELP: &str = "Publish only while the ref names this changeset, a full id: \
one attempt, and a ref that moved is E_CAS_MISMATCH with nothing written";

/// `land --resolve`'s short help.
const RESOLVE_HELP: &str =
    "Resolve the conflicts a report named: resolutions as JSON in FILE, or - for stdin";

/// `land --resolve`'s long help.
const RESOLVE_LONG_HELP: &str = "Resolve the conflicts an E_CONFLICT report named, without a \
checkout: resolutions as a JSON object in FILE, or - for stdin, at most 64 MiB (swarmops schema \
ResolutionsInput).

{\"against\": THEIRS, \"files\": {PATH: RESOLUTION, ...}}: THEIRS is the report's theirs, by its \
full id, and each RESOLUTION one of {\"take\": \"ours\"}, {\"take\": \"theirs\"}, {\"content\": \
CONTENT} with an optional \"mode\" (CONTENT as a commit's change gives it: inline, base64, a \
file, or a stored blob by id) and {\"delete\": true}. A resolution decides its path and every \
path below it; the rest of the merge stands.

A resolution applies while the ref holds its path as THEIRS did, whether the path conflicts or \
not. A path the ref changed since is stale: the land fails with E_CONFLICT again, its report \
naming the path in stale, as it does for each conflict left unresolved. Read the report's \
theirs, and resolve against it.";

/// `clone`'s short help.
const CLONE_HELP: &str = "Make a store from a git remote: fetch it, import its default branch \
into main, and record it as a remote";

/// `clone`'s long help.
const CLONE_LONG_HELP: &str = "Make a store from a git remote: a new store in --into, the remote \
recorded as --remote (origin), fetched, and its followed branch (--branch, else the remote's \
default branch) imported into main.

The URL is an https or ssh URL, or the scp form user@host:path; a plain http URL only to a \
loopback address. A URL holding a password is refused, and so is an http or https URL with a \
user part, whatever the user is: a token there cannot be told from a name (leave the token to \
git's credential helper, name its variable with --token-env, or log in with auth login). An ssh \
URL keeps its user. \
Git 2.39 or later runs the transfer, with the \
user's own credentials, proxies and ssh configuration. An https remote that names no --token-env \
goes with the token of the login kept for its host, when auth status lists one. It needs an identity, as git import does: it moves main. Run again into the \
same directory with the same URL, it continues an interrupted clone.";

/// `push`'s target's help.
const PUSH_TARGET_HELP: &str = "What to send, as <ref>[:<branch>]: the store ref (main, the \
default, release/<name>, or in a FORMAT 2 store a branch (feature/x), not a tag) and the remote \
branch (by default the remote's followed branch for main, the same name for any other ref)";

/// `push`'s long help.
const PUSH_LONG_HELP: &str = "Send a store ref to a remote branch by compare-and-swap, never by \
force: the remote moves only from the head the last fetch saw, to a descendant of it.

The ref is exported into the store's mirror on top of what the last fetch saw of the branch, so \
the export only appends, then git pushes it with a lease on that value. A remote that moved since \
fails with E_REMOTE_DIVERGED (exit 3) and nothing is sent: fetch, or sync. Run again, it sends \
nothing and starts no git. It needs no identity: a push is an export.";

/// `sync`'s long help.
const SYNC_LONG_HELP: &str = "Fetch the remote, land main's unpublished changes onto its head, \
move main there, and push it.

Changes the remote holds already (a SwarmOps-Changeset, SwarmOps-Squashed-From or \
SwarmOps-Land-Key line in one of its commits, or a change that merges as none) are dropped; the \
rest land onto the remote's head one by one, as land merges them. A remote that moved meanwhile \
makes it fetch and land again, up to --max-attempts. With --no-push it stops before the push, for \
a branch that takes pull requests only. It needs an identity: it moves main. In a store whose \
rules.toml marks main it is refused at its start, before any fetch, even when it has nothing to \
move (E_POLICY_DENIED, checks_required). sync status shows where main and the remote stand, \
offline.";

/// `serve`'s short help.
const SERVE_HELP: &str = "Serve the stores under --root to stock git: fetch, clone and push over \
ssh as a forced command, or over smart HTTP as a CGI program";

/// `serve`'s long help.
const SERVE_LONG_HELP: &str = "Serve the stores under --root to stock git: fetch, clone and push \
over ssh as a forced command, or over smart HTTP as a CGI program. One process per connection, \
no daemon.

Over ssh, an authorized_keys line runs it: command=\"swarmops serve --root /srv/so --as \
person/ada\",restrict ssh-ed25519 .... The client's git-upload-pack '<store>.git' or \
git-receive-pack '<store>.git' (SSH_ORIGINAL_COMMAND) names a store by its directory under \
--root: <name>, or <owner>/<name> for a store in an owner's directory. With --cgi, a web server \
runs it for smart HTTP, its PATH_INFO starting with the store's name; TLS and authentication are \
the web server's.

The caller is named by --as alone, or with --cgi by --user-family <family> as \
<family>/$REMOTE_USER: the global --as default, $SWARMOPS_AGENT, does not apply to serve, nor \
does $SWARMOPS_RUN_ID, so that the serving account's environment names no caller. A connection \
that names none is refused with E_AUTH (details.reason no_identity), whatever it asks for. The \
store's access.toml grants read, push, force and land; a caller it names but does not grant is \
refused with E_POLICY_DENIED.

The branches are served as refs/heads/<name>, main among them, and the tags as \
refs/tags/<path>. A push moves a store ref by compare-and-swap: main only forward along first \
parents. A push with one refused ref is refused whole, inside git's quarantine: every ref gets \
pre-receive hook declined, a remote: line per ref says why, and no object of it enters \
serve.git. A push to refs/land/<target> lands its commits onto <target> as swarmops land does, \
and reports a conflict on git's remote: lines.

A refusal before git starts prints one ERR pkt-line on stdout, which git shows as remote error: \
<CODE>: <message>, and the envelope on stderr; with --cgi, a Status: header and the same text. \
--hook pre-receive and --hook proc-receive are the entries git runs inside a push, from the \
hook files serve writes; they take no --as.

A store that reaches this one as a so:// remote asks, over ssh, for swarmops serve --stdio \
'<store>', the store-to-store sync: the key line's serve answers it as it answers git, under the \
same access.toml, with no git in between. --stdio on serve's own command line is refused \
(details.reason not_served): it is what a client asks for, never how serve is started.

A connection whose store has not moved since serve.git's last export takes no lock: git/serve.state names that export. serve --prepare makes serve.git ready for the store --repo names before a client connects, so that the connection finds it current and exports nothing; it needs no --root. With --seed-from <GIT_DIR>, the repository a git import read, it first fetches the imported commits' objects from it and packs them with a bitmap, so that the first clone after an import writes no object. --prepare-wait zero gives up at once when another refresh holds serve.git's lock, and marks it for that one to run again. It prints {\"op\": \"serve_prepare\", ...} on stdout, and exits 0 when it was skipped or found the lock held. Without the store's memo key, on a store whose main head is no imported commit, it exports nothing and warns: run it as the account the agents and serve run as.";

/// `update`'s long help.
const UPDATE_LONG_HELP: &str = "Replace this program, swarmops and so, with the latest release, \
or set automatic update. Touches no store and never runs upgrade.

Without a flag it reads the latest release from where GitHub's releases page redirects, and when \
that is newer than what is installed it downloads the release, checks it against the release's \
SHA256SUMS, runs the new binaries once, and renames them over the old ones, swarmops first: \
updated is true and previous is the version replaced. A latest release that is not newer \
installs nothing and is no error; an older version or a pre-release is never installed. Running \
MCP servers keep the program they started with until they are restarted.

It works on an install the installer made, which left a receipt beside the binaries \
(.swarmops-receipt), in a release's build. Any other install is refused as E_INVALID_ARG, \
details.reason no_receipt or not_a_release_build, and is updated the way it was installed: by \
its package, or by building again. Nothing that turns automatic update off stops this command.

It runs the host's curl for the one request of its own (SWARMOPS_CURL by an absolute path, else \
the first on PATH; none is details.reason curl_missing), and the installer built into this \
program, under /bin/sh, with the tools that needs: curl or wget, tar, and sha256sum or shasum. \
One update runs at a time for an install: a second is E_BUSY, details.reason update_running. A \
host that does not answer is E_REMOTE_UNREACHABLE, details.phase update. A download, check or \
replacement that fails is E_IO with details.step (install, verify, swap, lock or receipt): \
before the two renames nothing was replaced.

--auto off and --auto on write the receipt's auto_update, and --status says whether the install \
updates itself (auto_update: on, or what turned it off) and gives the note a run in the \
background left (pending). SWARMOPS_AUTO_UPDATE=off turns automatic update \
off for the processes that have it; CI and a container turn it off unless that variable is on; \
root's install, and one in another user's directory, never update themselves. --background does \
what automatic update does: with automatic update on, it installs the latest release only when \
that carries the mark for the installed minor line (auto-update-from-<major>.<minor>, a file of \
the release), and leaves a note beside the binaries; a release without the mark is noted at \
its second sighting, and a request that fails changes nothing and is no error.

Where automatic update is on, a command that went well starts update --background once a day, \
after its envelope is out, and waits for nothing: its output and exit code do not change. The \
next such command whose stderr is a terminal prints the note, one line on stderr after its \
envelope, once. mcp, serve, auth git-credential, ws hook and update itself start no such run and \
print no note.";

/// `serve --user-family`'s help.
const SERVE_USER_FAMILY_HELP: &str = "With --cgi: name the caller <FAMILY>/$REMOTE_USER, the user \
the web server authenticated";

/// Source control for coding-agent swarms.
///
/// Every command but mcp, serve, derive --follow, check log --follow and auth git-credential
/// prints one JSON
/// envelope on stdout, or at a terminal its text rendering; at a terminal, the program alone
/// or a command group alone prints its help screen instead of its usage error, unless --json
/// or SWARMOPS_FORMAT=json is given. The program's own help screen is laid out by the `help`
/// module, which shows the first line of this and says the rest under its own headings.
#[derive(Parser, Debug)]
#[command(name = "swarmops", version = crate::version::version())]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Command,
}

/// The flags every command takes, before or after its subcommand.
#[derive(Args, Debug, Default, Clone)]
pub struct Global {
    /// The store to use (default: $SWARMOPS_REPO).
    #[arg(long, global = true, value_name = "STORE")]
    pub repo: Option<String>,
    // Help given as `help` rather than a doc comment: rustdoc would take `<family>` for HTML.
    #[arg(
        long = "as",
        global = true,
        value_name = "AGENT",
        help = "The agent to act as, <family>/<instance> (default: $SWARMOPS_AGENT)"
    )]
    pub agent: Option<String>,
    /// Print the JSON envelope (default: when stdout is no terminal, or $SWARMOPS_FORMAT is json).
    #[arg(long, global = true, overrides_with = "human")]
    pub json: bool,
    /// Print a short text instead (default: at a terminal, or $SWARMOPS_FORMAT is human).
    #[arg(long, global = true, overrides_with = "json")]
    pub human: bool,
    /// Pretty-print the JSON, and print JSON (default: when stdout is a terminal).
    #[arg(
        long,
        global = true,
        value_name = "BOOL",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true"
    )]
    pub pretty: Option<bool>,
}

/// One operation.
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create a store in DIR, and describe it.
    Init {
        /// The directory to create the store in.
        dir: String,
        /// The repository's name, at most 255 bytes (default: the directory's name).
        #[arg(long)]
        name: Option<String>,
        /// The store format, 1, 2 or 3 (default: this build's, 3). Formats 2 and 3 take
        /// free-form branches and tags; v0.11.x and older open no format 3 store.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=3))]
        format: Option<u32>,
    },
    /// Describe the store.
    Info,
    /// Show the identity this caller's changes carry.
    ///
    /// An identified caller gets its agent, its run id when it has one, and auth "trust"; a
    /// caller without an identity gets auth "anonymous" and no agent field at all.
    Whoami,
    /// Print the JSON Schema of every request and response type, or of TYPE's.
    Schema {
        /// One type's name, such as CommitReq.
        #[arg(value_name = "TYPE")]
        name: Option<String>,
    },
    /// Record a changeset from a list of changes; with --advance, also move that ref to it.
    Commit {
        /// The commit message.
        #[arg(short, long)]
        message: String,
        /// A JSON file holding an array of changes, or - for stdin: at most 64 MiB.
        #[arg(long, value_name = "FILE")]
        changes: String,
        /// The changeset to commit on top of (default: main's head, if main exists).
        #[arg(long, value_name = "REV")]
        parent: Option<String>,
        /// Record the changeset even if it changes nothing.
        #[arg(long)]
        allow_empty: bool,
        #[arg(long, value_name = "REF", help = ADVANCE_HELP, long_help = ADVANCE_LONG_HELP)]
        advance: Option<String>,
        #[arg(long, value_name = "UUID", help = KEY_HELP, long_help = KEY_LONG_HELP)]
        key: Option<String>,
    },
    /// Merge a change three-way onto a ref and publish it there as one new changeset.
    ///
    /// The change is HEAD with its first-parent chain since the base, squashed: the new
    /// changeset's parent is the ref's head, it holds what the chain changed merged with what the
    /// ref gained since the base, and the ref moves to it in the same transaction. A ref that
    /// moves meanwhile makes the land merge again onto its new head and retry, up to
    /// --max-attempts times. A conflict is E_CONFLICT (exit 3), with each conflicting file in
    /// details.report, and nothing is recorded; land again with --resolve to resolve it without
    /// a checkout.
    Land {
        /// The changeset to land: the change's head, such as the changeset a commit made.
        #[arg(value_name = "HEAD")]
        head: String,
        /// Where the change starts: a first-parent ancestor of HEAD, whose own changes are not
        /// landed (default: the merge base of HEAD and the ref's head, along first parents).
        #[arg(long, value_name = "REV")]
        base: Option<String>,
        #[arg(long, value_name = "REF", default_value = "main", help = TARGET_HELP)]
        target: String,
        /// The new changeset's message (default: HEAD's).
        #[arg(short, long, value_name = "MSG")]
        message: Option<String>,
        #[arg(long, value_name = "KEY", help = LAND_KEY_HELP, long_help = LAND_KEY_LONG_HELP)]
        key: Option<String>,
        /// How many times to try to publish before E_CAS_RETRY_EXHAUSTED: 1 to 32.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_ATTEMPTS)]
        max_attempts: u32,
        /// The most bytes of hunk text an E_CONFLICT report carries: from the first hunk past
        /// them it leaves the texts out (truncated), and keeps the hunks' line positions and the
        /// blob ids.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_CONFLICT_BYTES)]
        max_conflict_bytes: u64,
        #[arg(long, value_name = "FILE", help = RESOLVE_HELP, long_help = RESOLVE_LONG_HELP)]
        resolve: Option<String>,
        #[arg(long, value_name = "ID", help = EXPECT_TARGET_HELP)]
        expect_target: Option<String>,
        /// A JSON file holding an array of changes to commit on HEAD first, or - for stdin: at
        /// most 64 MiB. The land commits them and lands that changeset in one transaction; needs
        /// --message, which both changesets take.
        #[arg(long, value_name = "FILE")]
        changes: Option<String>,
        /// Write nothing: say what the land would come to, as land-check does for HEAD alone
        /// (the envelope's op is land_check).
        #[arg(long, conflicts_with_all = ["changes", "resolve", "expect_target"])]
        dry_run: bool,
    },
    /// Say what landing changes in order onto a ref would come to, writing nothing.
    ///
    /// Each HEAD, with its first-parent chain since its merge base with the ref's head, is merged
    /// onto what the clean ones before it make, as land would land them one after another:
    /// clean, with the root tree its landed changeset would have and the paths it changes;
    /// replayed; nothing_to_land; or conflict, with the report land gives in E_CONFLICT. It takes
    /// no lock and writes nothing, and exits 0 whatever the outcomes. A HEAD not found, or a
    /// merge in a chain, fails the whole check as it fails a land.
    LandCheck {
        /// The changes' heads, in the order they would land: 1 to 32.
        #[arg(value_name = "HEAD", required = true, num_args = 1..)]
        heads: Vec<String>,
        /// The ref they would land on: main or a release ref (release/NAME).
        #[arg(long, value_name = "REF", default_value = "main")]
        onto: String,
        /// The most bytes of hunk text each conflicting change's report carries, as land's.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_CONFLICT_BYTES)]
        max_conflict_bytes: u64,
    },
    /// Land changes in order onto a ref as one operation: one changeset each, one move.
    ///
    /// Each HEAD, with its first-parent chain since its merge base with the ref's head, is merged
    /// onto what the clean ones before it make, as land-check plans them. The clean ones are
    /// recorded as a chain of landed changesets, each on the one before, with one move of the
    /// ref to the last: one operation in op log, all of it or none after a crash. A conflicting
    /// change is reported, as land reports it, and passed over; one with nothing to land lands
    /// nothing. With no clean change it is E_NOTHING_TO_LAND, each change's outcome in
    /// details.items. A ref that moves after the plan makes it plan again.
    LandGroup {
        /// The changes' heads, in the order they land: 1 to 32.
        #[arg(value_name = "HEAD", required = true, num_args = 1..)]
        heads: Vec<String>,
        /// The ref they land on: main or a release ref (release/NAME).
        #[arg(long, value_name = "REF", default_value = "main")]
        onto: String,
        /// How many times to plan and publish before E_CAS_RETRY_EXHAUSTED: 1 to 32.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_ATTEMPTS)]
        max_attempts: u32,
        /// The most bytes of hunk text each conflicting change's report carries, as land's.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_CONFLICT_BYTES)]
        max_conflict_bytes: u64,
    },
    /// Queue changes to land on a ref once a check of them passes.
    ///
    /// A queue's runner, one per ref, builds the open entries into a chain on the ref's head,
    /// checks prefixes of it with the repository's check (.swarmops/workspaces.json's
    /// check.argv) and moves the ref, in queue order, only to a checked tree. An entry whose
    /// check fails is removed, with its reason; the others land. enqueue starts the runner.
    #[command(subcommand)]
    Queue(QueueCommand),
    /// Merge a change three-way onto a ref's head and record the result there as one changeset,
    /// moving no ref.
    ///
    /// The change is HEAD with its first-parent chain since the base, merged as land merges it;
    /// the new changeset's parent is the ref's head, and the ref stays where it is. Build and
    /// test that changeset, then land it with --expect-target set to the head it was rebased
    /// onto: the landed tree is then the tested one. A conflict is E_CONFLICT (exit 3), as a
    /// land's, and nothing is recorded.
    Rebase {
        /// The changeset to rebase: the change's head.
        #[arg(value_name = "HEAD")]
        head: String,
        /// Where the change starts: a first-parent ancestor of HEAD (default: the merge base of
        /// HEAD and the ref's head, along first parents).
        #[arg(long, value_name = "REV")]
        base: Option<String>,
        #[arg(long, value_name = "REF", default_value = "main", help = ONTO_HELP)]
        onto: String,
        /// The new changeset's message (default: HEAD's).
        #[arg(short, long, value_name = "MSG")]
        message: Option<String>,
        #[arg(long, value_name = "UUID", help = REBASE_KEY_HELP)]
        key: Option<String>,
        /// The most bytes of hunk text an E_CONFLICT report carries, as land's.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_CONFLICT_BYTES)]
        max_conflict_bytes: u64,
        #[arg(long, value_name = "FILE", help = RESOLVE_HELP, long_help = RESOLVE_LONG_HELP)]
        resolve: Option<String>,
    },
    /// Take back a changeset, or a range of a ref's history, by landing its inverse.
    ///
    /// The land commits, on REV, every path the range (SINCE, REV] touched set to what SINCE held
    /// there, and lands that change from REV onto the ref: what the ref gained since stays, and
    /// a later change to the same lines is E_CONFLICT (exit 3), naming the changeset that made
    /// it, with nothing recorded. The landed changeset records the range as reverts and the
    /// reason as revert_reason; show prints both. Merges in the range are taken back against
    /// their first parents.
    Revert {
        /// The changeset to take back, the range's last: on the ref's first-parent chain.
        #[arg(value_name = "REV")]
        changeset: String,
        /// Why, 1 to 4,096 bytes: recorded, and the default message's body.
        #[arg(long, value_name = "TEXT")]
        reason: String,
        /// Take back the range after this first-parent ancestor of REV, at most 256 changesets
        /// (default: REV alone).
        #[arg(long, value_name = "REV")]
        since: Option<String>,
        /// The ref to land the revert on: main or a release ref (release/NAME).
        #[arg(long, value_name = "REF", default_value = "main")]
        onto: String,
        #[arg(long, value_name = "KEY", help = LAND_KEY_HELP, long_help = LAND_KEY_LONG_HELP)]
        key: Option<String>,
        /// The landed changeset's message (default: "Revert", 12 hex digits of REV and its
        /// title, then the reason).
        #[arg(short, long, value_name = "MSG")]
        message: Option<String>,
        #[arg(long, value_name = "ID", help = EXPECT_TARGET_HELP)]
        expect_target: Option<String>,
    },
    /// Store content as a blob for a commit to name by its id, or ask which blobs the store
    /// holds.
    #[command(subcommand)]
    Blob(BlobCommand),
    /// Work in a directory of your own: a workspace holds a sparse copy of a changeset's tree.
    ///
    /// Edit its files with any tool, build and test there, then commit, rebase and land with one
    /// command each. A command inside a workspace finds it and its store; --ws NAME or --ws-path
    /// DIR names another.
    #[command(subcommand)]
    Ws(WsCommand),
    /// List the checks a tree names in .swarmops/checks.toml, lint them, plan which a change
    /// needs, run one stage of them, read a log.
    #[command(subcommand)]
    Check(CheckCommand),
    /// Name the changeset REV names, and whether REV is a ref's name.
    Resolve {
        /// The revision: a ref name, a full changeset id or a unique prefix of 12 or more of its
        /// hex digits, then any number of ~N suffixes.
        rev: String,
    },
    /// Print one file at a revision, or part of it: from a byte, or a range of lines.
    Cat {
        // Split at the first ':' by commands::split_target: M1's revision grammar has no ':'.
        // `ws:<name>` and `cr:CR-n[@k]` arrive later, and the split must become prefix-aware.
        /// The revision and the file's path, split at the first ':'.
        #[arg(value_name = "REV:PATH")]
        target: String,
        /// Start at byte N of the file; a truncated result's next_offset reads on from there.
        #[arg(long, value_name = "N", default_value_t = 0, conflicts_with = "lines")]
        offset: u64,
        /// Print lines A to B only, numbered from 1, both included, such as 10-20.
        #[arg(long, value_name = "A-B", value_parser = line_range)]
        lines: Option<LineRange>,
        /// The most content bytes to print.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_BYTES)]
        max_bytes: u64,
    },
    /// List one directory at a revision (the root without a PATH), and with --depth the
    /// directories below it.
    Ls {
        // Split at the first ':' as `cat`'s target is (see there).
        /// The revision, and the directory's path after the first ':'.
        #[arg(value_name = "REV[:PATH]")]
        target: String,
        /// How many levels to list: 1 for the directory's own entries, 2 for theirs too, and so
        /// on, up to 64.
        #[arg(long, value_name = "N", default_value_t = 1)]
        depth: u32,
        /// The most entries to list.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_READ_TREE_LIMIT)]
        limit: usize,
        /// Resume a listing: the previous page's cursor, exactly as it was returned.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Show one changeset.
    Show {
        /// The changeset.
        rev: String,
        /// The most changes to list.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_CHANGES)]
        max_changes: usize,
        /// Also check the changeset's signature against signing.toml, with the user's
        /// ssh-keygen or gpg, and give the result as signed.
        #[arg(long)]
        signed: bool,
    },
    /// List history along first parents, newest first.
    Log {
        /// Where to start (default: main).
        rev: Option<String>,
        /// The most changesets to list.
        #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_LOG_LIMIT)]
        limit: usize,
        /// Resume a log: the previous page's cursor, exactly as it was returned.
        #[arg(long)]
        cursor: Option<String>,
        /// Only the changesets that change PATH, or anything below it; give it again for more.
        #[arg(long = "path", value_name = "PATH")]
        paths: Vec<String>,
        /// Also check each changeset's signature against signing.toml, with the user's
        /// ssh-keygen or gpg, and give the result as signed.
        #[arg(long)]
        signed: bool,
    },
    /// Compare two revisions' ancestry along every parent: whether FROM is an ancestor of TO,
    /// their merge bases, and a page of the changesets TO reaches and FROM does not.
    Ancestry {
        /// The first revision: the ancestor asked about, and the side the list leaves out.
        from: String,
        /// The second revision: the side whose changesets the list holds.
        to: String,
        /// The most changesets to list, 0 to 1,000: 0 lists none.
        #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_ANCESTRY_LIMIT)]
        limit: usize,
        /// Resume the list: the previous page's cursor, exactly as it was returned, with the same
        /// FROM and TO.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// List the changesets that changed a path, newest first, along first parents.
    History {
        // Split at the first ':' as `cat`'s target is (see there).
        /// The revision and the path (a file, or a directory), split at the first ':'.
        #[arg(value_name = "REV:PATH")]
        target: String,
        /// The most changesets to list.
        #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_PATH_HISTORY_LIMIT)]
        limit: usize,
        /// Resume a history: the previous page's cursor, exactly as it was returned.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// List the files that differ between two revisions, a page at a time.
    Diff(DiffArgs),
    /// Find where REV forks from ONTO along first parents, and list what REV changed since.
    ///
    /// Prints the merge base, both revisions as full ids, and the first page of the unified
    /// diff from the base to REV, read in one snapshot. Read the next pages with diff BASE
    /// REV-ID --format unified --cursor C: the ids keep them on this base when a ref moves.
    /// Revisions that share no first-parent ancestor are E_INVALID_ARG.
    MergeBase {
        /// The change's side: the revision whose changes the diff lists.
        rev: String,
        /// The side it would land on, such as main.
        onto: String,
        /// The most files of the first page.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_LIMIT)]
        limit: usize,
        /// The most bytes of the first page's files, as JSON (the first file comes all the
        /// same, its hunks cut to fit).
        #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_MAX_BYTES)]
        max_bytes: u64,
    },
    /// List refs, or move one by compare-and-swap.
    #[command(subcommand)]
    Ref(RefCommand),
    /// List the store's operations, or undo one.
    #[command(subcommand)]
    Op(OpCommand),
    /// Check the store's consistency.
    Verify {
        /// Re-hash every object, and check the derived values against the objects, too.
        #[arg(long)]
        deep: bool,
        /// List at most N problems, 1 to 1,000 (default: 1,000); found counts them all.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=1000))]
        max_findings: Option<u32>,
    },
    /// Remove the store's leftovers: temp files past a day, a crashed create's staging,
    /// derived values of older versions, what an upgrade left. Never an object or a changeset.
    Gc {
        /// List what it would remove, and remove nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Rebuild what the journal can rebuild, quarantine damaged objects, drop damaged cache
    /// entries, then verify; the journal itself is never cut.
    Repair {
        /// List what it would do, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Move the store to the latest format this build writes. Irreversible: older releases do
    /// not open it afterwards.
    Upgrade,
    /// Bring history in from git, or send it back.
    #[command(subcommand)]
    Git(GitCommand),
    /// Make a store from a git remote.
    #[command(about = CLONE_HELP, long_about = CLONE_LONG_HELP)]
    Clone {
        /// The remote's URL.
        url: String,
        /// The directory to make the store in: absent or empty.
        #[arg(long, value_name = "DIR")]
        into: String,
        /// The repository's name (default: the URL's last path component, without .git).
        #[arg(long)]
        name: Option<String>,
        /// The remote branch main follows (default: the remote's default branch).
        #[arg(long)]
        branch: Option<String>,
        /// The name to record the remote under.
        #[arg(long, value_name = "NAME", default_value = DEFAULT_REMOTE)]
        remote: String,
        /// The environment variable that holds a token for the remote, by its name.
        #[arg(long, value_name = "VAR")]
        token_env: Option<String>,
        /// A class of content the import may drop or normalize, as git import's.
        #[arg(long, value_name = "CLASS")]
        lossy: Vec<LossyArg>,
    },
    /// Add, change, remove or list the store's git remotes.
    #[command(subcommand)]
    Remote(RemoteCommand),
    /// Fetch a git remote into the store's mirror, and its followed branch into the store.
    ///
    /// Git 2.39 or later fetches the remote's branches and tags into the store's mirror; the
    /// followed branch's commits become changesets, with no ref moved: main never moves. Run
    /// again with nothing new on the remote, it imports nothing. It needs no identity.
    Fetch {
        /// The remote, by its name.
        remote: String,
    },
    /// Send a store ref to a git remote's branch by compare-and-swap, never by force.
    #[command(long_about = PUSH_LONG_HELP)]
    Push {
        /// The remote, by its name.
        remote: String,
        #[arg(value_name = "REF[:BRANCH]", help = PUSH_TARGET_HELP)]
        target: Option<String>,
    },
    /// Land main's unpublished changes onto a git remote's head, and push them.
    #[command(
        long_about = SYNC_LONG_HELP,
        args_conflicts_with_subcommands = true,
        subcommand_negates_reqs = true
    )]
    Sync {
        /// The remote, by its name.
        #[arg(required = true)]
        remote: Option<String>,
        /// Land onto the remote's head and move main, but push nothing.
        #[arg(long)]
        no_push: bool,
        /// How many times to fetch and land again when the remote or main moved meanwhile:
        /// 1 to 32.
        #[arg(
            long,
            value_name = "N",
            default_value_t = DEFAULT_MAX_ATTEMPTS,
            value_parser = clap::value_parser!(u32).range(1..=32)
        )]
        max_attempts: u32,
        /// `sync status`.
        #[command(subcommand)]
        status: Option<SyncCommand>,
    },
    /// Serve the store's operations to an agent as an MCP server on stdin and stdout.
    ///
    /// One tool per operation (repo_info, resolve_rev, read_file, read_tree, show, log, ancestry,
    /// path_history, diff, merge_base, op_log, ref_list, ref_set, ref_delete, ref_log, ref_txn,
    /// undo, commit, land, revert, land_check, land_group, check_list, check_lint, check_plan,
    /// check_record, check_status, check_wait,
    /// rebase,
    /// blob_put, blob_has, verify, the maintenance's gc, repair and upgrade, the git remotes'
    /// remote_list, fetch, push, sync and sync_status, the landing queue's queue_enqueue,
    /// queue_status, queue_withdraw and queue_wait, and the workspaces' ws_create, ws_status, ws_diff,
    /// ws_commit, ws_rebase, ws_resolve, ws_land, ws_materialize, ws_discard, ws_snapshot,
    /// ws_list, ws_info, check_run, check_log and check_runs), each
    /// taking the operation's request as its arguments and returning the envelope the other
    /// commands print. The store and the identity are the server's, --repo and --as or their
    /// variables, never a call's. Speaks MCP 2026-07-28, and 2025-11-25 and
    /// 2025-06-18 to clients that open with initialize. Prints no envelope: stdout carries the
    /// protocol until stdin ends, and a command line it refuses has its envelope on stderr. The
    /// derive command has no tool: it only fills ahead of time a cache that each read fills
    /// itself, so it changes no result an agent reads; nor have clone and remote add|remove, so
    /// that an agent cannot point the store at a URL of its choosing; nor has auth, whose login
    /// file is the user's, not the store's; nor has update, which replaces the program the
    /// server runs from.
    Mcp,
    #[command(about = SERVE_HELP, long_about = SERVE_LONG_HELP)]
    Serve(ServeArgs),
    /// Derive the eager derived values of new changesets, ahead of any reader.
    ///
    /// Once, it derives the values of the changesets the journal records in up to 1,000 frames,
    /// from its first frame or after --after N, and gives the last frame it read as next: run it
    /// with --after next to go on. With --follow it runs until it is killed: from the journal's
    /// end (from its first frame with --from-start, or after --after N) it derives the changesets
    /// as they are recorded, looking again every --interval-ms once it has caught up, and prints
    /// one envelope a line for each run that derived something, and nothing for a run that
    /// derived nothing, so a follower that has caught up prints nothing. A run that fails ends
    /// it with that run's envelope and exit code. Commits derive nothing.
    Derive {
        /// Go on after journal frame N, a previous run's next (default: the first frame; with
        /// --follow, the journal's end). A frame past the journal's last is E_INVALID_ARG.
        #[arg(long, value_name = "N", conflicts_with = "from_start")]
        after: Option<u64>,
        /// Keep deriving what the journal records, until killed.
        #[arg(long)]
        follow: bool,
        /// With --follow: how many milliseconds to wait before looking again, once caught up.
        #[arg(
            long,
            value_name = "N",
            default_value_t = 500,
            requires = "follow",
            value_parser = clap::value_parser!(u64).range(1..)
        )]
        interval_ms: u64,
        /// With --follow: start from the journal's first frame, not its end.
        #[arg(long, requires = "follow")]
        from_start: bool,
    },
    /// Keep, list or remove your logins, or hand one to git: a token per host, in one file of
    /// your own.
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Replace this program, swarmops and so, with the latest release, or set automatic
    /// update. Touches no store and never runs upgrade.
    #[command(long_about = UPDATE_LONG_HELP)]
    Update {
        /// Look for the latest release and say what it is: install nothing.
        #[arg(long, group = "form")]
        check: bool,
        /// Turn this install's automatic update on or off, in its receipt. Reaches no network.
        #[arg(long, value_name = "SWITCH", group = "form")]
        auto: Option<AutoArg>,
        /// Say whether this install updates itself, and what decided so. Reaches no network.
        #[arg(long, group = "form")]
        status: bool,
        /// Do what automatic update does: install the latest release only if it is marked
        /// for the installed line, and leave a note of what was done.
        #[arg(long, group = "form")]
        background: bool,
    },
}

/// `update --auto`'s value.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoArg {
    /// Automatic update on.
    On,
    /// Automatic update off.
    Off,
}

/// `serve`'s arguments.
#[derive(Args, Debug)]
pub struct ServeArgs {
    /// The directory whose subdirectories are the stores served, each by its name.
    #[arg(long, value_name = "DIR", required_unless_present_any = ["hook", "prepare"])]
    pub root: Option<Utf8PathBuf>,
    /// Serve one CGI request: smart HTTP behind a web server.
    #[arg(long, conflicts_with_all = ["hook", "stdio"])]
    pub cgi: bool,
    #[arg(
        long,
        value_name = "FAMILY",
        requires = "cgi",
        conflicts_with = "agent",
        help = SERVE_USER_FAMILY_HELP
    )]
    pub user_family: Option<String>,
    /// Run as a hook git runs inside a push (pre-receive, proc-receive: from the hook files
    /// serve writes) or a fetch (pack-objects: from the setting serve gives git).
    #[arg(long, value_enum, value_name = "HOOK", conflicts_with = "stdio")]
    pub hook: Option<HookKind>,
    /// With --hook pack-objects: the pack-objects line git appends.
    #[arg(
        value_name = "GIT_ARGS",
        requires = "hook",
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    pub hook_args: Vec<OsString>,
    /// What a so:// client asks a key line's serve for; refused on serve's own command line.
    #[arg(long)]
    pub stdio: bool,
    /// Make serve.git of the store --repo names ready before a client connects, then exit.
    #[arg(
        long,
        conflicts_with_all = ["cgi", "hook", "stdio", "agent", "user_family"]
    )]
    pub prepare: bool,
    /// With --prepare: the git repository an import read, to take the history's objects from.
    #[arg(long, value_name = "GIT_DIR", requires = "prepare")]
    pub seed_from: Option<Utf8PathBuf>,
    /// With --prepare: how long to wait for serve.git's lock.
    #[arg(
        long,
        value_enum,
        value_name = "WAIT",
        default_value = "bounded",
        requires = "prepare"
    )]
    pub prepare_wait: PrepareWait,
}

/// How long `serve --prepare` waits for `serve.git`'s lock.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrepareWait {
    /// Not at all: a held lock is marked for its holder to run again.
    Zero,
    /// As long as a refresh waits, then E_BUSY.
    Bounded,
}

/// The hooks `serve --hook` runs as.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookKind {
    /// git's `pre-receive`: it refuses the whole push while its objects are quarantined.
    PreReceive,
    /// git's `proc-receive`: it decides each command of a push.
    ProcReceive,
    /// git's pack-objects hook: it answers a fetch's pack from the pack cache.
    PackObjects,
}

/// `blob`'s operations.
#[derive(Subcommand, Debug)]
pub enum BlobCommand {
    /// Store FILE's content as a blob, outside any commit, and print its id, which a change
    /// names it by: {"blob": ID}. A change list holds at most 64 MiB and a commit's contents
    /// 1 GiB together; a blob named by id counts toward neither.
    Put {
        /// The file whose content to store, or - for stdin.
        #[arg(value_name = "FILE")]
        file: String,
    },
    /// Of the IDs given, list those the store holds blobs under.
    Has {
        /// Blob ids, 64 hex digits each.
        #[arg(value_name = "ID", required = true)]
        ids: Vec<String>,
    },
    /// Print the blobs the IDs name, each with its size and content as cat gives a file's.
    Get {
        /// Blob ids, 64 hex digits each.
        #[arg(value_name = "ID", required = true)]
        ids: Vec<String>,
        /// The most content bytes to print; the blobs past it are left out (truncated).
        #[arg(long, value_name = "N", default_value_t = DEFAULT_BLOB_GET_MAX_BYTES)]
        max_bytes: u64,
    },
}

/// `ws`'s operations (M5).
#[derive(Subcommand, Debug)]
pub enum WsCommand {
    /// Make a workspace NAME in a directory of its own, and bootstrap it.
    ///
    /// The directory holds the tree of --base under the --prefix paths, with the .gitignore and
    /// .swarmignore files of the directories above them (--all, or neither: the whole tree), and
    /// .swarmws/, its private state. The same command again is the same workspace
    /// (created: false). A new workspace gets the files .worktreeinclude lists from --from, and
    /// runs the repository's bootstrap command (.swarmops/workspaces.json) unless
    /// SWARMOPS_WS_BOOTSTRAP=skip. It needs an identity.
    Create {
        /// The workspace's name: 1 to 64 of a-z, 0-9, `.`, `_` and `-`, not starting with `.`.
        name: String,
        /// The directory to make it in (default: NAME in the working directory).
        #[arg(long, value_name = "DIR")]
        path: Option<String>,
        /// The changeset or ref whose tree it holds.
        #[arg(long, value_name = "REV", default_value = "main")]
        base: String,
        /// A repository path whose subtree to write out, with the .gitignore and .swarmignore
        /// files of the directories above it; give it again for more.
        #[arg(long = "prefix", value_name = "P", conflicts_with = "all")]
        prefixes: Vec<String>,
        /// Write out the whole tree.
        #[arg(long)]
        all: bool,
        /// A directory whose .worktreeinclude names files to copy in (default: none).
        #[arg(long, value_name = "DIR")]
        from: Option<String>,
        #[command(flatten)]
        after: WsAfter,
    },
    /// What changed in a workspace against its head, and how far its target has moved.
    Status {
        #[command(flatten)]
        at: WsAt,
        /// Only these repository paths, and what is below them.
        #[arg(value_name = "PATH")]
        paths: Vec<String>,
        /// Hash every file instead of trusting unchanged stats.
        #[arg(long)]
        full: bool,
        /// The most changes to print.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_WS_STATUS_LIMIT)]
        limit: usize,
        /// Where the previous page stopped.
        #[arg(long, value_name = "C")]
        cursor: Option<String>,
    },
    /// A workspace's edits against its head, as diff gives a diff.
    Diff {
        #[command(flatten)]
        at: WsAt,
        /// Only these repository paths, and what is below them.
        #[arg(value_name = "PATH")]
        paths: Vec<String>,
        /// What to say of each file.
        #[arg(long, value_enum, default_value_t = DiffFormatArg::Names)]
        format: DiffFormatArg,
        /// The unchanged lines around each change in a unified hunk.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_CONTEXT)]
        context: u32,
        /// The most files to print.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_LIMIT)]
        limit: usize,
        /// Where the previous page stopped.
        #[arg(long, value_name = "C")]
        cursor: Option<String>,
        /// The most bytes of unified text.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_MAX_BYTES)]
        max_bytes: u64,
    },
    /// Record a workspace's edits as one changeset on its head.
    Commit {
        #[command(flatten)]
        at: WsAt,
        /// The changeset's message.
        #[arg(short, long)]
        message: String,
        /// Only these repository paths (default: every change).
        #[arg(value_name = "PATH")]
        paths: Vec<String>,
        /// The kind to record for a path, where the volume cannot hold the executable bit:
        /// PATH=file, PATH=exec or PATH=symlink; repeatable.
        #[arg(long = "mode", value_name = "PATH=KIND", value_parser = path_mode)]
        modes: Vec<(String, ModeArg)>,
        #[command(flatten)]
        after: WsAfter,
    },
    /// Move a workspace's chain onto its target's head, and its files with it.
    ///
    /// Edits on disk are snapshotted first and carried onto the new head; those that do not
    /// apply take the new head's files and stay in the snapshot, named as kept. On a conflict
    /// the workspace holds markers: edit them, ws resolve, then ws rebase --continue. --abort
    /// leaves the rebase and restores the conflicting paths.
    Rebase {
        #[command(flatten)]
        at: WsAt,
        #[arg(long, value_name = "REF", default_value = "main", help = ONTO_HELP)]
        onto: String,
        /// Commit the workspace's edits first, with this message (default: a snapshot of them).
        #[arg(short, long, value_name = "MSG")]
        message: Option<String>,
        /// Rebase again once the conflicts are resolved.
        #[arg(long = "continue", conflicts_with = "abort")]
        resume: bool,
        /// Leave the rebase.
        #[arg(long)]
        abort: bool,
        #[command(flatten)]
        after: WsAfter,
    },
    /// Mark conflicting paths of a rebase resolved.
    Resolve {
        #[command(flatten)]
        at: WsAt,
        /// The paths resolved.
        #[arg(value_name = "PATH", required_unless_present = "all")]
        paths: Vec<String>,
        /// Every conflicting path.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// Take one side's content instead of the file's.
        #[arg(long, value_enum)]
        take: Option<SideArg>,
        /// Resolve a file that still holds a conflict marker line.
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        after: WsAfter,
    },
    /// Land a workspace's chain on its target; with --check, rebase, check and land the checked
    /// tree.
    ///
    /// Without --check the chain lands as it is (--mode merge). With it the workspace is rebased
    /// onto the target, the command runs in the workspace (the ARGV after --, else the
    /// repository's check in .swarmops/workspaces.json), and only the tree it ran on is
    /// published (--mode exact); a target that moved means rebase and check again, up to
    /// --max-attempts. --mode exact without --check publishes the tree of the last ws rebase.
    Land {
        #[command(flatten)]
        at: WsAt,
        /// The landed changeset's message, and the message to commit edits with first.
        #[arg(short, long, value_name = "MSG")]
        message: Option<String>,
        #[arg(long, value_name = "KEY", help = LAND_KEY_HELP, long_help = LAND_KEY_LONG_HELP)]
        key: Option<String>,
        /// The ref to land on (default: the workspace's target).
        #[arg(long, value_name = "REF")]
        target: Option<String>,
        /// Run a check on the rebased tree before it lands.
        #[arg(long)]
        check: bool,
        /// The most seconds the check runs before it is killed.
        #[arg(long, value_name = "S", requires = "check", default_value_t = DEFAULT_CHECK_TIMEOUT_S)]
        check_timeout: u64,
        /// merge or exact (default: exact with --check, else merge).
        #[arg(long, value_enum)]
        mode: Option<LandModeArg>,
        /// How many times to rebase, check and land before E_CAS_RETRY_EXHAUSTED: 1 to 32.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_ATTEMPTS)]
        max_attempts: u32,
        /// The check's command and arguments, after --.
        #[arg(last = true, value_name = "ARGV", requires = "check")]
        argv: Vec<String>,
        #[command(flatten)]
        after: WsAfter,
    },
    /// Write out more of a workspace's tree: the paths join its prefixes.
    ///
    /// The .gitignore and .swarmignore files of the directories above each path join too. A path
    /// the tree lacks joins as it is, nothing written, when it is on disk and its parent is the
    /// root, a directory of the tree or one above a prefix: a new file the hint of
    /// E_WS_OUTSIDE_PREFIXES names. Else it is E_PATH_NOT_FOUND.
    Materialize {
        #[command(flatten)]
        at: WsAt,
        /// The repository paths to write out.
        #[arg(value_name = "PATH", required = true)]
        paths: Vec<String>,
        #[command(flatten)]
        after: WsAfter,
    },
    /// Restore paths of a workspace from its head, every changed one without a PATH: the
    /// edits are lost.
    Discard {
        #[command(flatten)]
        at: WsAt,
        /// The repository paths to restore.
        #[arg(value_name = "PATH")]
        paths: Vec<String>,
        #[command(flatten)]
        after: WsAfter,
    },
    /// Record a workspace's edits as a changeset on its head, which moves no ref.
    ///
    /// The workspace keeps its head, its files and its edits. The same edits on the same head
    /// again write nothing and answer the same id; ws info names the latest.
    Snapshot {
        #[command(flatten)]
        at: WsAt,
        #[command(flatten)]
        after: WsAfter,
    },
    /// List the store's workspaces.
    List {
        /// Also open each, and report one whose directory is gone as an orphan.
        #[arg(long)]
        check: bool,
    },
    /// Describe one workspace: its directory, base, head and prefixes.
    Info {
        #[command(flatten)]
        at: WsAt,
    },
    /// Remove a workspace's directory, then its entry.
    ///
    /// Edits or commits not landed are E_WS_DIRTY without --force (delete anyway) or --rescue
    /// (commit the edits as a rescue changeset first).
    Delete {
        /// The workspace, by name.
        name: String,
        /// Delete it even with edits or unlanded commits.
        #[arg(long)]
        force: bool,
        /// Commit its edits as a rescue changeset first.
        #[arg(long)]
        rescue: bool,
    },
    /// The agent hosts' hooks: read the hook's JSON on stdin, print what the hook expects.
    ///
    /// worktree-create makes the session's workspace and prints its path on stdout;
    /// worktree-remove keeps uncommitted edits as a rescue changeset and deletes the
    /// workspace; config prints the settings entries that register both. Errors go to stderr as
    /// an envelope, with its exit code. The opencode-* verbs serve OpenCode: each prints one
    /// JSON object on stdout, its answer or the error's envelope with its exit code.
    Hook {
        /// Which hook.
        #[arg(value_enum)]
        verb: HookVerb,
    },
}

/// The workspace a `ws` command works on.
#[derive(Args, Debug, Default, Clone)]
pub struct WsAt {
    /// The workspace, by its name in the store's registry (default: the one around the working
    /// directory).
    #[arg(long = "ws", value_name = "NAME", conflicts_with = "ws_path")]
    pub name: Option<String>,
    /// The workspace's directory.
    #[arg(long, value_name = "DIR")]
    pub ws_path: Option<String>,
}

/// Whether a workspace mutation's result carries the status after it.
#[derive(Args, Debug, Default, Clone, Copy)]
pub struct WsAfter {
    /// page: the first page of the status follows the result; none: it is left out.
    #[arg(long, value_enum, default_value_t = StatusAfterArg::Page)]
    pub status_after: StatusAfterArg,
}

/// `--status-after`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusAfterArg {
    /// The first page of the status.
    #[default]
    Page,
    /// No status.
    None,
}

/// `ws resolve --take`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideArg {
    /// The workspace's own content.
    Ours,
    /// The target's content.
    Theirs,
}

/// `ws land --mode`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandModeArg {
    /// Merge onto the target's head, wherever it has moved.
    Merge,
    /// Publish only the tree the workspace was rebased to.
    Exact,
}

/// A check's stage, as `check list --stage` and `check run --stage` name it.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StageArg {
    /// Before a change lands: the gate.
    #[default]
    BeforeLand,
    /// After a change has landed.
    AfterLand,
    /// On a schedule.
    Scheduled,
    /// Before a release is cut.
    Release,
    /// Only when someone asks for it.
    Manual,
    /// Before a deployment.
    Deploy,
}

impl StageArg {
    /// The API's stage.
    pub fn stage(self) -> CheckStage {
        match self {
            StageArg::BeforeLand => CheckStage::BeforeLand,
            StageArg::AfterLand => CheckStage::AfterLand,
            StageArg::Scheduled => CheckStage::Scheduled,
            StageArg::Release => CheckStage::Release,
            StageArg::Manual => CheckStage::Manual,
            StageArg::Deploy => CheckStage::Deploy,
        }
    }
}

/// How a check of a run ended, as `check runs --outcome` names it: the outcomes that leave a run
/// line, in the words the lines hold.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeArg {
    /// It exited 0.
    Passed,
    /// It exited with another code, or a signal ended it.
    Failed,
    /// It ran past its timeout.
    #[value(name = "timed_out")]
    TimedOut,
    /// A signal stopped the run while it ran.
    Cancelled,
    /// Its directory is missing, or its program did not start.
    #[value(name = "not_started")]
    NotStarted,
}

impl OutcomeArg {
    /// The API's outcome.
    pub fn outcome(self) -> CheckOutcome {
        match self {
            OutcomeArg::Passed => CheckOutcome::Passed,
            OutcomeArg::Failed => CheckOutcome::Failed,
            OutcomeArg::TimedOut => CheckOutcome::TimedOut,
            OutcomeArg::Cancelled => CheckOutcome::Cancelled,
            OutcomeArg::NotStarted => CheckOutcome::NotStarted,
        }
    }
}

/// Which shadow lines `check runs --selection` lists.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionArg {
    /// Every line of a shadow run.
    All,
    /// The lines whose plan would have skipped the check.
    #[value(name = "would_skip")]
    WouldSkip,
    /// The lines that showed the plan wrong.
    Misses,
}

impl SelectionArg {
    /// The API's selection.
    pub fn selection(self) -> CheckSelection {
        match self {
            SelectionArg::All => CheckSelection::All,
            SelectionArg::WouldSkip => CheckSelection::WouldSkip,
            SelectionArg::Misses => CheckSelection::Misses,
        }
    }
}

/// A kind of file, as `ws commit --mode` gives it.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeArg {
    /// A regular file.
    File,
    /// An executable file.
    Exec,
    /// A symlink.
    Symlink,
}

/// Which hook `ws hook` serves.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookVerb {
    /// The `WorktreeCreate` hook.
    WorktreeCreate,
    /// The `WorktreeRemove` hook.
    WorktreeRemove,
    /// The settings entries that register both.
    Config,
    /// OpenCode's create: {source, destination, ref?, name?} to {path, name, head}.
    OpencodeCreate,
    /// OpenCode's remove: {directory, force?} to {removed, name, head, rescued}.
    OpencodeRemove,
    /// OpenCode's list: {source} to {entries: [{path, kind}]}.
    OpencodeList,
}

/// `ws commit --mode`: PATH=KIND.
fn path_mode(text: &str) -> Result<(String, ModeArg), String> {
    let Some((path, kind)) = text.rsplit_once('=') else {
        return Err("expected PATH=KIND, such as bin/run=exec".to_owned());
    };
    let kind = ModeArg::from_str(kind, true)
        .map_err(|_| format!("{kind:?} is not a kind: file, exec or symlink"))?;
    Ok((path.to_owned(), kind))
}

/// `diff`'s arguments.
#[derive(Args, Debug)]
pub struct DiffArgs {
    /// The revision to diff from.
    pub from: String,
    /// The revision to diff to.
    pub to: String,
    /// Only the files at or below this path; give it again for more.
    #[arg(long = "path", value_name = "P")]
    pub paths: Vec<String>,
    /// What to say of each file.
    #[arg(long, value_enum, default_value_t = DiffFormatArg::Names)]
    pub format: DiffFormatArg,
    /// The unchanged lines around each change in a unified hunk.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_CONTEXT)]
    pub context: u32,
    /// The most files to list.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_LIMIT)]
    pub limit: usize,
    /// Resume a diff: the previous page's cursor, exactly as it was returned.
    #[arg(long)]
    pub cursor: Option<String>,
    /// The most bytes of a unified page's files, as JSON (the first file comes all the same,
    /// its hunks cut to fit).
    #[arg(long, value_name = "N", default_value_t = DEFAULT_DIFF_MAX_BYTES)]
    pub max_bytes: u64,
}

/// What `diff` says of each file (`--format`).
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffFormatArg {
    /// Its path and status.
    Names,
    /// Also whether it is binary and, for text, the lines it inserts and deletes.
    Stat,
    /// Also its kinds, its blobs and, for text, its hunks.
    Unified,
}

/// `ref`'s operations.
#[derive(Subcommand, Debug)]
pub enum RefCommand {
    /// List every ref, or those whose names start with --prefix, each with its kind.
    List {
        /// Only the refs whose names start with this, such as release/ or tags/.
        #[arg(long, value_name = "TEXT")]
        prefix: Option<String>,
    },
    /// Point ref NAME at REV: move it from --expect, or --create it.
    ///
    /// main moves only forward: unless its head is a first-parent ancestor of REV, the move is
    /// E_REF_PROTECTED, and nothing is written; land a change that reverts it instead.
    #[command(group(ArgGroup::new("from").required(true).args(["expect", "create"])))]
    Set {
        #[arg(help = REF_SET_NAME_HELP)]
        name: String,
        /// The revision to point it at.
        rev: String,
        #[arg(long, value_name = "REV", help = EXPECT_HELP, long_help = SET_EXPECT_LONG_HELP)]
        expect: Option<String>,
        /// Create the ref; if it holds REV already that is a replay (already_applied), at
        /// another target E_CAS_MISMATCH.
        #[arg(long)]
        create: bool,
    },
    /// Delete ref NAME.
    Delete {
        /// The ref.
        name: String,
        #[arg(long, value_name = "REV", help = EXPECT_HELP, long_help = DELETE_EXPECT_LONG_HELP)]
        expect: String,
    },
    /// List ref NAME's moves, newest first: the op log filtered to the ref.
    ///
    /// A deleted ref lists its moves, the newest with no new value. A name the journal records
    /// no move of is E_REF_NOT_FOUND; finding that reads the whole journal.
    Log {
        /// The ref.
        name: String,
        /// List the moves of operations numbered below OP: the last op of a page reads on from
        /// there.
        #[arg(long, value_name = "OP")]
        before: Option<u64>,
        /// The most moves to list.
        #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_OP_LOG_LIMIT)]
        limit: usize,
    },
    /// Move several refs as one operation, each by compare-and-swap: all of them or none.
    ///
    /// Each --move is NAME=EXPECT:TO: EXPECT the full id NAME names now, or new to create it;
    /// TO the revision to point it at, or delete. Every expectation is checked under the store's
    /// lock before any ref moves: one or more stale ones are E_CAS_MISMATCH, each listed in
    /// details.mismatches, and nothing is written. Each move follows ref set's and ref delete's
    /// rules. op undo of the operation restores every ref at once.
    Txn {
        /// One move, NAME=EXPECT:TO, such as release/1=new:main; 1 to 64, each ref once.
        #[arg(long = "move", value_name = "NAME=EXPECT:TO", required = true, value_parser = txn_move)]
        moves: Vec<RefTxnMoveIn>,
    },
}

/// `queue`'s operations (the M22 core design §6).
#[derive(Subcommand, Debug)]
pub enum QueueCommand {
    /// Put a change in REF's landing queue, and start its runner.
    ///
    /// The change is HEAD with its first-parent chain since --base. The entry is durable when
    /// this answers; a runner then checks and lands it, with no other command. A store before
    /// format 3 is E_FORMAT_REQUIRED, a change REF holds already E_NOTHING_TO_LAND, and a REF
    /// whose head names no check E_INVALID_ARG (details.missing: check).
    Enqueue {
        /// The ref to land on, which must exist.
        #[arg(value_name = "REF")]
        target: String,
        /// The change's head.
        #[arg(long, value_name = "REV")]
        head: String,
        /// Where the change starts: a first-parent ancestor of --head (default: the merge base
        /// of --head and REF's head).
        #[arg(long, value_name = "REV")]
        base: Option<String>,
        /// Make a retry safe, at most 128 bytes: the same key with the same change answers the
        /// entry it made (replayed); with another change, E_INVALID_ARG (key_reused).
        #[arg(long, value_name = "KEY")]
        key: Option<String>,
    },
    /// List the queue's entries: REF's, or every ref's, open ones in queue order first.
    Status {
        /// Only this ref's queue.
        #[arg(value_name = "REF")]
        target: Option<String>,
        /// Only this entry, by its id.
        #[arg(long, value_name = "ID")]
        entry: Option<String>,
    },
    /// Take entry ID out of its queue (reason withdrawn). One that landed is E_INVALID_ARG
    /// (already_landed), and nothing is written.
    Withdraw {
        /// The entry's id.
        #[arg(value_name = "ID")]
        entry: String,
    },
    /// Wait for entry ID to land, starting its runner when none runs.
    ///
    /// A landed entry answers; a removed one is its removal's error (details.reason): a failed
    /// or timed-out check is E_CHECK_FAILED, a conflict E_CONFLICT, a deleted ref
    /// E_REF_NOT_FOUND, a withdrawal E_NOTHING_TO_LAND. An entry still open at --timeout is
    /// E_QUEUE_WAIT_TIMEOUT (exit 4): it stays queued.
    Wait {
        /// The entry's id.
        #[arg(value_name = "ID")]
        entry: String,
        /// The most seconds to wait (default: until it lands or is removed).
        #[arg(long, value_name = "S")]
        timeout: Option<u64>,
    },
    /// Run REF's queue until it holds no open entry; exit 0 at once when another runner does.
    ///
    /// enqueue, wait and the other queue commands start this when a queue has work and no
    /// runner: it needs no other driver. It answers the queue as it left it.
    Run {
        /// The ref whose queue it runs.
        #[arg(value_name = "REF")]
        target: String,
        /// How many candidates it checks at once: 1 to 32.
        #[arg(long, value_name = "N", default_value_t = QUEUE_INFLIGHT_DEFAULT)]
        inflight: u32,
        /// How long one check may run, in seconds.
        #[arg(long, value_name = "S", default_value_t = DEFAULT_CHECK_TIMEOUT_S)]
        check_timeout: u64,
    },
}

/// What `ref txn --move` takes for an EXPECT of a ref to create.
const TXN_CREATE: &str = "new";

/// What `ref txn --move` takes for a TO of a ref to delete.
const TXN_DELETE: &str = "delete";

/// `ref txn --move`: NAME=EXPECT:TO, split at the first `=` and then the first `:`. EXPECT
/// [`TXN_CREATE`] creates the ref, TO [`TXN_DELETE`] deletes it.
fn txn_move(text: &str) -> Result<RefTxnMoveIn, String> {
    const FORM: &str = "expected NAME=EXPECT:TO, such as release/1=new:main";
    let Some((name, pair)) = text.split_once('=') else {
        return Err(FORM.to_owned());
    };
    let Some((expect, to)) = pair.split_once(':') else {
        return Err(FORM.to_owned());
    };
    if name.is_empty() || expect.is_empty() || to.is_empty() {
        return Err(FORM.to_owned());
    }
    let mut moved = RefTxnMoveIn::new(name);
    moved.expect = (expect != TXN_CREATE).then(|| Rev::from(expect));
    moved.to = (to != TXN_DELETE).then(|| Rev::from(to));
    Ok(moved)
}

/// `git`'s operations.
#[derive(Subcommand, Debug)]
pub enum GitCommand {
    // Help given as `about` and the args' `help` rather than doc comments: rustdoc would take
    // `<name>` for HTML.
    #[command(about = GIT_IMPORT_HELP, long_about = GIT_IMPORT_LONG_HELP)]
    Import {
        /// The git repository's directory.
        path: String,
        #[arg(long = "ref", value_name = "GIT_REF", default_value = "HEAD", help = GIT_REF_HELP)]
        git_ref: String,
        #[arg(long, value_name = "REF", default_value = "main", help = GIT_INTO_HELP)]
        into: String,
        #[arg(long, value_name = "CLASS", help = GIT_LOSSY_HELP)]
        lossy: Vec<LossyArg>,
        #[arg(long, value_name = "WHAT", help = GIT_GITLINKS_HELP)]
        gitlinks: Option<Gitlinks>,
    },
    #[command(about = GIT_EXPORT_HELP, long_about = GIT_EXPORT_LONG_HELP)]
    Export {
        /// The git repository's directory.
        path: String,
        #[arg(long = "ref", value_name = "REF", default_value = "main", help = GIT_EXPORT_REF_HELP)]
        source_ref: String,
        #[arg(
            long,
            value_name = "BRANCH",
            default_value = "main",
            help = GIT_EXPORT_BRANCH_HELP
        )]
        branch: String,
        #[arg(long, help = GIT_EXPORT_FORCE_HELP)]
        force: bool,
    },
}

/// `check`'s operations (M30).
#[derive(Subcommand, Debug)]
pub enum CheckCommand {
    /// List the checks REV's tree describes, or those of a directory with --dir.
    ///
    /// A tree names its checks in .swarmops/checks.toml (version 1): one [check.NAME] table a
    /// check, each one command (argv) run with no shell, with a directory (dir), a timeout
    /// (timeout_s), the stages its answer is wanted at (stages, default before-land) and the
    /// paths it reads (inputs, default the whole tree: path patterns in which * is one whole
    /// segment and a last ** every depth below), the checks that run before it (needs, names of
    /// checks of the file; a check whose need did not pass is skipped), whether it runs even
    /// then (always, default false) and the group it belongs to (group, a table of name, scope
    /// host and wait_s: only one check of a group runs on a host at a time); any other key is
    /// refused at its line, and checks that need one another in a circle are refused. This
    /// reads .swarmops/checks.toml at REV (default main), resolved once; a tree without it lists
    /// check.argv of .swarmops/workspaces.json as the one check default, and a tree with neither
    /// lists no check. Each check comes with its argv, its directory, its timeout, the digest of
    /// its definition, its stages, the inputs, the needs and the group it declares, sorted by name; --stage
    /// lists only the checks of one stage. --dir DIR reads the files below DIR on this host instead, and
    /// opens no store: the answer says vouched, since only the caller stands behind them. A file
    /// that does not read is E_CHECK_FILE, naming its line and key. Reads only: no identity, no
    /// lock.
    List {
        /// The changeset whose tree's checks to list.
        #[arg(value_name = "REV")]
        rev: Option<String>,
        /// Read the check file below DIR on this host, not from the store.
        #[arg(long, value_name = "DIR", conflicts_with = "rev")]
        dir: Option<Utf8PathBuf>,
        /// List only the checks of this stage.
        #[arg(long, value_enum, value_name = "STAGE")]
        stage: Option<StageArg>,
    },
    /// Report what a tree's check file names that cannot work, without running anything.
    ///
    /// Reads .swarmops/checks.toml at REV (default main) as check list reads it, or the files
    /// below DIR with --dir, and looks at what each check names: a need that is no check of the
    /// file, or is not of every stage the check is of (check run would refuse it); an input
    /// pattern that matches no path of the tree (a pattern that names a directory matches
    /// nothing); a dir that is no directory of the tree. No fault is exit 0. A fault is
    /// E_CHECK_FILE with details.reason lint, the first fault's line and key, and every fault,
    /// ordered by check, kind and value, in details.lint (at most 1,000, the rest counted); the
    /// message counts them and names the first three. A file that does not read, or whose checks
    /// need one another in a circle, is refused as check list refuses it. --dir reads the host's
    /// files, follows no link and says vouched. Reads only: no identity, no lock, nothing is run.
    Lint {
        /// The changeset whose tree's checks to lint.
        #[arg(value_name = "REV")]
        rev: Option<String>,
        /// Read the check file and the tree below DIR on this host, not from the store.
        #[arg(long, value_name = "DIR", conflicts_with = "rev")]
        dir: Option<Utf8PathBuf>,
    },
    /// Say which checks a change needs, and why: a change in the store, a workspace or a directory.
    ///
    /// Each check of the tree the change lands comes with one state, run or not_applicable, and
    /// the one reason, the first rule that holds: its definition or its stages are not those of
    /// the check of the same name in the target's file (definition_changed), the plan could not
    /// tell (widened; so is a need that is no check of the file or of the stage asked), it
    /// declares no inputs and a path changed (whole_tree), a changed path is one of its inputs
    /// (input_changed), or none is (no_input_changed); a check that none of these runs, and that a
    /// check that runs needs, runs too (needed, with needed_by). Nothing is run. HEAD
    /// plans landing the changeset HEAD onto --target (default main) as land --dry-run
    /// plans it, with --base and --key as land takes them: the tree it lands, the paths it
    /// changes, and the checks of that tree's .swarmops/checks.toml, read as check list reads
    /// them; a change that is already on the target, or whose --key landed, has no changed path.
    /// Without HEAD, the workspace (--ws, --ws-path, else the one around the working directory)
    /// plans its chain onto its target and adds the edits in its files, read as ws status reads
    /// them: nothing is written and no store lock is taken, and an answer with edits says
    /// vouched, since no changeset holds them. --dir DIR plans the files below DIR on this host
    /// and opens no store: give the changed paths with --changed PATH, repeatable, and
    /// --changed-from FILE (- is stdin), one path a line, or with --nul separated by NUL as git
    /// diff --name-only -z writes them; both together are one list, and the answer says vouched.
    ///
    /// A plan fails closed: what it cannot read or tell makes the checks run, never skip. With
    /// no list of changed paths, an entry that is no repository path, a list cut at 16 MiB or
    /// past 100,000 paths, more than 1,000 changed paths in a land check, a change that
    /// conflicts, a check file that both the change and the target changed, or a sparse
    /// workspace's edits off its prefixes, every check runs (widened) and widened_by says why. A
    /// check whose definition is not the target's runs whatever its inputs say, so a change that
    /// narrows its own inputs cannot skip itself; a target whose file does not read, and a
    /// directory with a changed check file, change every definition. removed names the checks
    /// the target's file defines that the tree planned for does not: a deleted check, a renamed
    /// check's old name, a check moved out of the stage. A file that does not read is
    /// E_CHECK_FILE, never an empty plan. --stage keeps the checks of one stage, --check only
    /// the named ones, each of the stage, and the checks they need. It exits 0 whatever the plan says. Reads only: no
    /// identity, no store lock.
    Plan(Box<PlanArgs>),
    /// Run the checks of one stage of a clean workspace, or of a directory with --dir.
    ///
    /// Runs the checks of STAGE (default before-land) that .swarmops/checks.toml names, or the
    /// one check default of .swarmops/workspaces.json's check.argv, or only the NAMEs given (each
    /// of the stage), one at a time, each after the checks it needs (needs) and otherwise in name
    /// order: each with no shell and no stdin, in its own process group, under its timeout_s, in
    /// its dir. A named check brings the checks it needs, and a need that is no check of the
    /// stage refuses the run (E_CHECK_FILE). Every selected check runs, whatever an earlier one
    /// did, except a check whose need did not pass: it is skipped (and says which need), unless
    /// it says always. One envelope names each outcome: passed, failed, timed_out,
    /// not_started, cancelled, not_run or skipped. A run where any check did not pass is
    /// E_CHECK_FAILED, its details.run the whole result. A check gets the SWARMOPS_CHECK_* variables, HOME, LANG,
    /// LC_ALL, LC_CTYPE, LOGNAME, PATH, TMPDIR, TZ and USER of your environment, and the
    /// variables --pass names; nothing else (the check default keeps your whole environment).
    /// Its output goes to a log with a time on every line, which check log reads. Once it has
    /// ended, the findings it wrote as JSON lines to SWARMOPS_CHECK_REPORT, and those of the JUnit
    /// and SARIF reports its definition declares that this run wrote, come with its outcome, at
    /// most 10,000 a run, the rest counted; they change no outcome.
    ///
    /// The workspace form (--ws, --ws-path, else the workspace around the working directory)
    /// needs a clean workspace: no edits, not rebasing, not stale. It reads the check file from
    /// the store at the changeset the files stand for, holds the workspace's lock while the
    /// checks run, and never writes the store; its runs are kept in .swarmws/check-runs/. --dir
    /// DIR runs the checks of the files below DIR as they are, opens no store, and says vouched:
    /// its runs are kept below SWARMOPS_CHECK_RUNS_DIR, else the state directory's
    /// swarmops/check-runs; the newest 20 of each are kept. SIGINT, SIGTERM and SIGHUP kill the
    /// running check's process group and end the run. No identity.
    ///
    /// A check that names a group (group in its table: name, scope host, wait_s) takes the
    /// group's lock on this host before it starts, waits for another run's hold on it up to
    /// wait_s seconds (default 900, at most 86,400; 0 tries once), and holds it until the check
    /// has ended and its process group is gone: the check's processes hold it too, so a runner
    /// that is killed leaves the group held while the check lives. The lock is the file NAME.lock
    /// in DIR, DIR being --group-locks, else SWARMOPS_CHECK_GROUP_LOCKS_DIR (absolute; a directory
    /// the host's operator makes, never a default, so that accounts share one); a run with a
    /// check that names a group and no such directory is E_INVALID_ARG (group_locks_dir) before
    /// anything starts. A check whose wait ran out is not_started with the reason group: no
    /// process and no log, and the run goes on with the next check. A check whose dir is missing
    /// waits for nothing. In a workspace the wait is inside the workspace's lock, which a signal
    /// ends.
    ///
    /// --shadow runs every check as it would be run and makes a plan of the change first, as check
    /// plan does, so that misses can be counted before a plan is ever honoured: nothing is skipped
    /// because of it, and no outcome and no exit status changes. Each check's result and run line
    /// say what the plan said of it (plan, plan_reason), the answer's would_skip names the checks
    /// the plan would have skipped in run order and misses those of them that failed, timed out,
    /// or could not start for their program or their directory; a held group, a full disk, a stop
    /// and a failed need are no misses. A workspace plans the change its chain makes and its
    /// edits; --dir DIR takes the changed paths from --changed PATH and --changed-from FILE (-
    /// is stdin; --nul for NUL-separated entries), which need --shadow, and with none given the
    /// plan is widened and every check is run. A plan that cannot be made, or a file of paths that
    /// cannot be read, stops no check: it is in the answer's plan_error and on stderr, and every
    /// check is run (plan_reason widened). A plan that knows the changed paths writes them, sorted,
    /// to the file changed in the run's directory, and each check's SWARMOPS_CHECK_CHANGED names
    /// it; otherwise the variable is empty and a check takes the whole tree as changed.
    ///
    /// Each check the run reaches appends one run line, a JSON object of diagnostics (its name,
    /// run, stage, tree, wait, duration, outcome and, on Linux, sampled peak memory), to
    /// run-lines.jsonl in the directory --run-lines names, else SWARMOPS_CHECK_RUN_LINES_DIR,
    /// else beside the runs kept; nothing decides from it, and a line that cannot be written is
    /// a warning on stderr.
    Run {
        #[command(flatten)]
        at: WsAt,
        /// Run the checks of the files below DIR on this host, as they are.
        #[arg(long, value_name = "DIR", conflicts_with_all = ["name", "ws_path"])]
        dir: Option<Utf8PathBuf>,
        /// The stage whose checks to run.
        #[arg(long, value_enum, value_name = "STAGE", default_value_t = StageArg::BeforeLand)]
        stage: StageArg,
        /// A variable of your environment the checks also get; repeatable.
        #[arg(long = "pass", value_name = "NAME")]
        pass: Vec<String>,
        /// Append the run lines to run-lines.jsonl in DIR, not beside the runs.
        #[arg(long = "run-lines", value_name = "DIR")]
        run_lines: Option<Utf8PathBuf>,
        /// Take the locks of the checks' groups in DIR, which the host's operator makes.
        #[arg(long = "group-locks", value_name = "DIR")]
        group_locks: Option<Utf8PathBuf>,
        /// Run every check as usual and record beside each what a plan of the change says.
        #[arg(long)]
        shadow: bool,
        #[command(flatten)]
        changed: ChangedArgs,
        /// Only these checks, each of the stage.
        #[arg(value_name = "NAME")]
        names: Vec<String>,
    },
    /// List the run lines of a workspace's or a directory's checks, newest first.
    ///
    /// Each check a run of check run reaches leaves one run line on the host that ran it: its
    /// name, run, stage and tree, how long it waited and ran, how it ended and, on Linux, its
    /// sampled peak memory. This reads the lines of the workspace (--ws, --ws-path, else the one
    /// around the working directory) from its .swarmws/check-runs/, or those beside the runs of
    /// the directory --dir names, or the lines in the directory --run-lines names, else
    /// SWARMOPS_CHECK_RUN_LINES_DIR, whatever wrote them there. It gives those that match every
    /// filter given (--check and --outcome may be given several times), newest first by the
    /// time each check started, at most --limit of them, with a cursor when more match: pass it
    /// back as --cursor, with the same filters, for the page after. A line that does not read is
    /// passed over and counted in skipped. The lines are diagnostics, appended unsynced: nothing
    /// decides from them. Reads only: no identity, no lock, nothing written, no store operation.
    ///
    /// --selection[=WHICH] keeps the lines of shadow runs (check run --shadow) and counts them:
    /// WHICH is all (the default), would_skip (those the plan would have skipped) or misses
    /// (those of them that failed, timed out, or could not start for their program or directory).
    /// The answer's selection holds the counts of every shadow line the other filters take,
    /// whatever WHICH, the cursor and the limit are, in total and for each check (the 1,000
    /// smallest names, the rest counted in checks_omitted): lines read, not distinct keys.
    Runs(Box<RunsArgs>),
    /// Read a check's log of a run, or with --failed the logs of its checks that did not pass.
    ///
    /// The run is --run RUN, else the newest run that ran CHECK (with --follow, the newest still
    /// running first), of the workspace (--ws, --ws-path, else the one around the working
    /// directory) or of the directory --dir names, on this host. Gives the log's last --tail
    /// lines, each with its number, its time since the check's start, its stream (out, err, run
    /// for the runner's own lines, or other) and its text, and whether the log ended and how:
    /// end, with the check's outcome, or runner_gone. With --follow it then prints one envelope a
    /// line for each batch of lines the check writes, looking again every --interval-ms, and
    /// ends with the envelope that holds the log's end, exit 0; --human prints the lines as the
    /// log holds them. Reads only: no identity, nothing written, no store operation.
    ///
    /// --failed, in place of CHECK, reads the log of every check that did not pass in the run
    /// --run names, else in the newest run: the first one's log is the answer, as check log
    /// gives it for that check, failed names all of them in run order, and more holds the logs
    /// of the others, each its last --tail lines; at most 20 logs and 100,000 lines, the rest
    /// counted in logs_omitted. A run with one failed check answers that log alone. A run where
    /// none failed is E_INVALID_ARG. --human prints the logs one after another, a line
    /// ==> NAME <== before each when there are several. --run-lines DIR, with --run, finds the
    /// run through the run lines in DIR instead of a workspace or --dir: its line names where
    /// the run was kept.
    Log {
        #[command(flatten)]
        at: WsAt,
        /// Read a run of the checks of DIR on this host, as check run --dir kept it.
        #[arg(long, value_name = "DIR", conflicts_with_all = ["name", "ws_path"])]
        dir: Option<Utf8PathBuf>,
        /// The check whose log to read.
        #[arg(
            value_name = "CHECK",
            required_unless_present = "failed",
            conflicts_with = "failed"
        )]
        check: Option<String>,
        /// Read the logs of the checks of the run that did not pass, in place of CHECK's.
        #[arg(long, conflicts_with = "follow")]
        failed: bool,
        /// Find the run through the run lines in DIR, which name where it was kept.
        #[arg(
            long = "run-lines",
            value_name = "DIR",
            requires = "run",
            conflicts_with_all = ["name", "ws_path", "dir"]
        )]
        run_lines: Option<Utf8PathBuf>,
        /// The run, by its id (default: the newest that ran CHECK, or with --failed the newest).
        #[arg(long, value_name = "RUN")]
        run: Option<String>,
        /// The most lines to give first, the last ones; with --failed, of each log.
        #[arg(
            long,
            value_name = "N",
            default_value_t = DEFAULT_CHECK_LOG_TAIL,
            value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=100_000)
        )]
        tail: usize,
        /// Then print the lines the check writes as it writes them, until its log ends.
        #[arg(long)]
        follow: bool,
        /// With --follow: how many milliseconds to wait before looking again.
        #[arg(
            long,
            value_name = "N",
            default_value_t = 200,
            requires = "follow",
            value_parser = clap::value_parser!(u64).range(1..)
        )]
        interval_ms: u64,
    },
    /// Write a check's result on a tree as a check record, under the key the store computes.
    ///
    /// REV CHECK names the check CHECK of the check file of REV's tree; --tree TREE CHECK names
    /// it in the tree TREE (a full id) instead. The store computes the check's key from the
    /// tree, the check's definition and the keys of the checks it needs, and writes one Check
    /// record under it: the --state (pending, passed, failed, timed_out, cancelled, error or
    /// neutral), the --stage (default before-land, one of the check's stages), the --summary (one
    /// line of 1 to 255 bytes, no control character), when the check completed (--completed-at,
    /// Unix seconds, no later than now; default the record's own time), and the --report, a
    /// version 1 report file of at most 1 MiB (at most 1,000 findings), stored as a blob beside
    /// the record. --expect-key HEX refuses another key (E_INVALID_ARG key_mismatch,
    /// details.key the store's). The same record again is written once when it is the last under
    /// its key for its stage, completed at the same time (a result with no completion time
    /// completes when it is recorded, so only a repeat within the same second) and the held
    /// record is at most a day old: the answer is that record, replayed, and writes nothing; a
    /// re-run records a new result. The first record turns on the store's
    /// check feature, after which an older build refuses the store. A store below FORMAT 3 is
    /// E_FORMAT_REQUIRED. Needs an identity (--as or SWARMOPS_AGENT). Runs no check.
    Record {
        /// The changeset whose tree the result is about, then the check; with --tree, the check
        /// alone.
        #[arg(value_name = "REV|CHECK", num_args = 1..=2, required = true)]
        targets: Vec<String>,
        /// The tree the result is about, by its full id, in place of REV.
        #[arg(long, value_name = "TREE")]
        tree: Option<String>,
        /// The result: pending, passed, failed, timed_out, cancelled, error or neutral.
        #[arg(long, value_name = "STATE")]
        state: String,
        /// What the result was, in one line of 1 to 255 bytes.
        #[arg(long, value_name = "TEXT")]
        summary: String,
        /// The stage the result is for, one of the check's stages (default before-land).
        #[arg(long, value_name = "STAGE")]
        stage: Option<String>,
        /// A version 1 report file (JSON, at most 1 MiB) to store beside the record.
        #[arg(long, value_name = "FILE")]
        report: Option<Utf8PathBuf>,
        /// Refuse a key other than this one, 64 hex digits.
        #[arg(long = "expect-key", value_name = "HEX")]
        expect_key: Option<String>,
        /// When the check completed, in Unix seconds (default the record's own time).
        #[arg(long = "completed-at", value_name = "SECS")]
        completed_at: Option<i64>,
    },
    /// Roll up a tree's checks for a stage: each one's latest counting result, and a verdict.
    ///
    /// The tree is REV's, or --tree's (a full id), or the git commit's --git-commit (a full oid,
    /// found through the store's external id index: a commit the store neither imported nor
    /// exported is E_REV_NOT_FOUND, reason git_commit_unknown); at most one of them, else
    /// E_INVALID_ARG (subject). With none it is the head of --target, or of main. Which checks
    /// are required: with --target REF and a matching target table of the store's rules.toml
    /// for the --stage (default before-land), only the checks that rule requires (required_by
    /// rules), and only their removal fails the verdict; the stage's other checks are listed,
    /// not required. Without such a rule, every check of the stage in the tree's
    /// .swarmops/checks.toml is required (required_by stage). With a rules.toml, --target must
    /// name a ref (E_INVALID_ARG, reason target_not_a_ref); a rules.toml that cannot be read
    /// refuses the call (E_POLICY_DENIED, reason rules_file_invalid). With --target REF the file
    /// at REF's head is read too: a check of the stage it defines and the tree's file does not
    /// is listed in removed, and fails the verdict when it is required. Without --target there
    /// is no removed and no target in the answer.
    ///
    /// A check's result is its latest final record under its check key, on this tree or another
    /// with the same key, recorded by someone the access file grants that check now: a later
    /// record of another granted recorder replaces an earlier one, pass to fail or fail to pass. A pending record shows only where no final one
    /// counts, and only if it is of this tree. The state is passed, failed, timed_out,
    /// cancelled, error, neutral, pending, missing or expired; only passed passes. A result reads
    /// expired, never passed, when it is older than its check's max_age_s (a passed one), was
    /// recorded under a definition of the check since replaced, or is dated more than 300 seconds
    /// past the clock; this is worked out when read and never written. A record older than the
    /// access file's retention_days (90 by default) leaves the answer, and stays in the store.
    ///
    /// The verdict is passed only when something is required and every required check passed;
    /// none when nothing is required (never passed); failed when a required check's result is
    /// final and not a pass, or a required check was removed; else pending. It is the verdict of
    /// all the required checks, whatever --check lists. A red verdict is still ok: true, exit 0. Without
    /// a usable access file (none, or one that does not read) nothing counts: the answer says so
    /// in uncounted_because instead of failing. Reads only: no identity, no lock, nothing
    /// written, no check run; a store with no check record reads as every check missing.
    Status {
        /// The changeset whose tree to roll up (default: the head of --target, or of main).
        #[arg(value_name = "REV")]
        rev: Option<String>,
        /// The tree to roll up, by its full id (64 hex digits), in place of REV.
        #[arg(long, value_name = "TREE")]
        tree: Option<String>,
        /// The git commit whose tree to roll up, by its full oid (40 hex digits).
        #[arg(long = "git-commit", value_name = "OID")]
        git_commit: Option<String>,
        /// The stage to roll up (default before-land).
        #[arg(long, value_enum, value_name = "STAGE")]
        stage: Option<StageArg>,
        /// Compare the checks with those the head of this ref defines, and read the store's
        /// rules.toml for it: a matching rule names the required checks; none, every check of the
        /// stage. With a rules.toml it must be a ref. An unreadable rules.toml refuses the call.
        #[arg(long, value_name = "REF")]
        target: Option<String>,
        /// List only this check, a check of the stage or a name the rules require; repeatable.
        /// The verdict covers them all.
        #[arg(long = "check", value_name = "NAME")]
        checks: Vec<String>,
    },
    /// Wait until a tree's required checks have final results, then roll them up.
    ///
    /// The tree, the stage, --target and --check are `check status`'s, with its refusals; the
    /// tree is resolved once, at the first look. It looks at the roll-up every 2 seconds until it
    /// is final: when every required check passed it prints the roll-up, as `check status` does,
    /// listing only the checks --check names; with nothing required it prints it at once,
    /// its verdict none, which is not a pass; when a required check's result is final and not a
    /// pass, or a required check was removed (with --target and a matching rule in rules.toml,
    /// only the rule's checks are required; without one, every check of the stage), it is
    /// E_CHECK_FAILED (exit 1), whose details name the failing checks and the required checks
    /// removed. Still pending when --timeout seconds have passed, or when no required
    /// check's result changed for --stall seconds, it is E_CHECK_PENDING (exit 4, retryable;
    /// details.reason timeout or stalled, details.waiting the checks that are not final): run it
    /// again. The verdict, the failing and waiting checks and the stall always cover every
    /// required check: --check narrows only the checks a pass lists. A --timeout or --stall over 86,400 is E_INVALID_ARG (reason timeout_s or stall_s,
    /// details.max). 0 looks once and answers. Each look is a `check status` of its own: on a
    /// large tree, a wait costs that every 2 seconds. Reads only: no identity, no lock, nothing
    /// written, no check run.
    Wait {
        /// The changeset whose tree to wait on (default: the head of --target, or of main).
        #[arg(value_name = "REV")]
        rev: Option<String>,
        /// The tree to wait on, by its full id (64 hex digits), in place of REV.
        #[arg(long, value_name = "TREE")]
        tree: Option<String>,
        /// The git commit whose tree to wait on, by its full oid (40 hex digits).
        #[arg(long = "git-commit", value_name = "OID")]
        git_commit: Option<String>,
        /// The stage to wait on (default before-land).
        #[arg(long, value_enum, value_name = "STAGE")]
        stage: Option<StageArg>,
        /// Compare the checks with those the head of this ref defines, and read the store's
        /// rules.toml for it: a matching rule names the required checks; none, every check of the
        /// stage. With a rules.toml it must be a ref. An unreadable rules.toml refuses the call.
        #[arg(long, value_name = "REF")]
        target: Option<String>,
        /// List only this check in a pass, a check of the stage or a name the rules require;
        /// repeatable. The verdict, the failures and the waits cover every required check.
        #[arg(long = "check", value_name = "NAME")]
        checks: Vec<String>,
        /// The most seconds to wait: 3,600 by default, at most 86,400. 0 looks once.
        #[arg(long, value_name = "S")]
        timeout: Option<u64>,
        /// Give up as stalled when no required check's result changed for this many seconds: 600
        /// by default, at most 86,400.
        #[arg(long, value_name = "S")]
        stall: Option<u64>,
    },
}

/// What `check runs` takes: where the lines are, the filters, and the page. Boxed in its
/// command, so that the commands stay of one size.
#[derive(Args, Debug)]
pub struct RunsArgs {
    #[command(flatten)]
    pub at: WsAt,
    /// Read the lines beside the runs of the checks of DIR on this host.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["name", "ws_path"])]
    pub dir: Option<Utf8PathBuf>,
    /// Read the lines in DIR, whatever run wrote them there.
    #[arg(long = "run-lines", value_name = "DIR")]
    pub run_lines: Option<Utf8PathBuf>,
    /// Only the lines of this check; repeatable.
    #[arg(long = "check", value_name = "NAME")]
    pub checks: Vec<String>,
    /// Only the lines of the tree whose id starts with these 12 to 64 hex digits.
    #[arg(long, value_name = "TREE")]
    pub tree: Option<String>,
    /// Only the lines that ended this way; repeatable.
    #[arg(long = "outcome", value_enum, value_name = "OUTCOME")]
    pub outcomes: Vec<OutcomeArg>,
    /// Only the lines of this run, by its id.
    #[arg(long, value_name = "RUN")]
    pub run: Option<String>,
    /// Only the checks that started at or after this time, in Unix milliseconds.
    #[arg(long, value_name = "MS")]
    pub since: Option<u64>,
    /// Only the checks that started before this time, in Unix milliseconds.
    #[arg(long, value_name = "MS")]
    pub until: Option<u64>,
    /// List the lines of shadow runs only and count them: all (the default), would_skip, misses.
    #[arg(
        long,
        value_enum,
        value_name = "WHICH",
        num_args = 0..=1,
        default_missing_value = "all"
    )]
    pub selection: Option<SelectionArg>,
    /// The most lines to list, 1 to 1,000.
    #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_CHECK_RUNS_LIMIT)]
    pub limit: usize,
    /// Resume a list: the previous page's cursor, exactly as it was returned.
    #[arg(long)]
    pub cursor: Option<String>,
}

/// What `check plan` takes: the change, where it is, and the checks asked for. Boxed in its
/// command, so that the commands stay of one size.
#[derive(Args, Debug)]
pub struct PlanArgs {
    /// The changeset to plan landing: the change's head. Without it, the workspace or --dir.
    #[arg(
        value_name = "HEAD",
        conflicts_with_all = ["dir", "name", "ws_path", "changed", "changed_from"]
    )]
    pub head: Option<String>,
    #[command(flatten)]
    pub at: WsAt,
    /// Plan the files below DIR on this host, with the changed paths you give.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["head", "name", "ws_path"])]
    pub dir: Option<Utf8PathBuf>,
    /// Where the change starts: a first-parent ancestor of HEAD (default: the merge base of HEAD
    /// and the target's head, along first parents).
    #[arg(
        long,
        value_name = "REV",
        requires = "head",
        conflicts_with_all = ["dir", "name", "ws_path"]
    )]
    pub base: Option<String>,
    /// The ref the change would land on: main (the default), a release ref such as release/1.0,
    /// and in a FORMAT 2 store a branch (feature/x).
    #[arg(
        long,
        value_name = "REF",
        requires = "head",
        conflicts_with_all = ["dir", "name", "ws_path"]
    )]
    pub target: Option<String>,
    /// The change's land key, as land --key: a change the target holds a land of with it is
    /// replayed, and needs no check.
    #[arg(
        long,
        value_name = "KEY",
        requires = "head",
        conflicts_with_all = ["dir", "name", "ws_path"]
    )]
    pub key: Option<String>,
    /// Only the checks of this stage.
    #[arg(long, value_enum, value_name = "STAGE")]
    pub stage: Option<StageArg>,
    /// Only this check, which must be of the stage; repeatable.
    #[arg(long = "check", value_name = "NAME")]
    pub checks: Vec<String>,
    #[command(flatten)]
    pub changed: ChangedArgs,
}

/// The changed paths of a directory, as `check plan --dir` and `check run --dir --shadow` take
/// them: given one by one and read from a file of lines or of NUL-separated entries.
#[derive(Args, Debug, Clone, Default)]
pub struct ChangedArgs {
    /// A changed path; repeatable. With --dir. List both the old and the new name of a renamed
    /// path (git diff --name-only --no-renames does): a check that reads the old name would
    /// otherwise be not applicable.
    #[arg(long = "changed", value_name = "PATH", requires = "dir")]
    pub changed: Vec<String>,
    /// A file of changed paths, one a line; - is stdin. With --dir.
    #[arg(long, value_name = "FILE", requires = "dir")]
    pub changed_from: Option<String>,
    /// The entries of --changed-from are separated by NUL, not by a newline.
    #[arg(long, requires = "changed_from")]
    pub nul: bool,
}

impl ChangedArgs {
    /// Whether any of the three was given.
    pub fn given(&self) -> bool {
        !self.changed.is_empty() || self.changed_from.is_some() || self.nul
    }
}

/// `remote`'s operations.
#[derive(Subcommand, Debug)]
pub enum RemoteCommand {
    /// Record a git remote in the store.
    ///
    /// The name is 1 to 63 lowercase letters, digits, dots, underscores and dashes, starting with
    /// a letter or a digit, not ending in a dot, and not status. Without --branch the remote is
    /// asked for its default branch (a network call); an empty remote gives main, with a
    /// warning. The store holds no credential: --token-env records a variable's name, and an
    /// https remote without one goes with the login kept for its host, if any (auth login). A URL
    /// holding a password is refused, and so is an http or https URL with a user part, whatever
    /// the user is: a token there cannot be told from a name. An ssh URL keeps its user.
    /// --forge (github, forgejo or gitea) and --api, which come together, record the forge the
    /// remote lives on and the base address of its API: nothing is derived from the URL, and no
    /// request is made. A remote that names none is a plain git remote. --token-file names the
    /// file that holds the token of the forge's API, by an absolute path; it needs --forge, is
    /// not opened here, and no git transfer reads it. A --token-env variable serves both git and
    /// the forge's API. It needs no identity.
    Add {
        /// The remote's name.
        name: String,
        /// The remote's URL: an https or ssh URL, or the scp form user@host:path.
        url: String,
        /// The remote branch main follows (default: the remote's default branch).
        #[arg(long)]
        branch: Option<String>,
        /// The forge the remote lives on: github, forgejo or gitea. Comes with --api.
        #[arg(long, value_name = "KIND", requires = "api")]
        forge: Option<ForgeArg>,
        /// The base address of the forge's API: https, or http to a loopback address, with no
        /// user part, query or fragment. Comes with --forge.
        #[arg(long, value_name = "ADDRESS", requires = "forge")]
        api: Option<String>,
        /// The environment variable that holds a token for the remote, by its name.
        #[arg(long, value_name = "VAR")]
        token_env: Option<String>,
        /// The file that holds the token of the forge's API, by an absolute path. Needs --forge.
        #[arg(
            long,
            value_name = "PATH",
            requires = "forge",
            conflicts_with = "token_env"
        )]
        token_file: Option<String>,
        /// A class of content the import of the remote's commits may drop or normalize.
        #[arg(long, value_name = "CLASS")]
        lossy: Vec<LossyArg>,
    },
    /// Name, change or clear the forge a remote lives on, and its token's source.
    ///
    /// --forge (github, forgejo or gitea) and --api, which come together, record the forge and
    /// the base address of its API: https, or http to a loopback address, with no user part,
    /// query or fragment, and at most 255 bytes. --no-forge forgets both, and the remote is a
    /// plain git remote again. --token-env names the variable that holds the remote's token, or
    /// --token-file the file, by an absolute path, in place of the source the remote names;
    /// --no-token forgets it. A token file serves the forge's API alone, so it needs a forge;
    /// the file is not opened here. Nothing else of the remote changes: its URL and its branch
    /// are changed by remote remove and remote add, which also drop the mirror's refs of it. A
    /// so:// remote takes no forge. No request is made. It needs no identity.
    Set {
        /// The remote's name.
        name: String,
        /// The forge the remote lives on: github, forgejo or gitea. Comes with --api.
        #[arg(
            long,
            value_name = "KIND",
            requires = "api",
            conflicts_with = "no_forge"
        )]
        forge: Option<ForgeArg>,
        /// The base address of the forge's API: https, or http to a loopback address, with no
        /// user part, query or fragment. Comes with --forge.
        #[arg(
            long,
            value_name = "ADDRESS",
            requires = "forge",
            conflicts_with = "no_forge"
        )]
        api: Option<String>,
        /// Forget the remote's forge and API address.
        #[arg(long)]
        no_forge: bool,
        /// The environment variable that holds the remote's token, by its name.
        #[arg(long, value_name = "VAR", conflicts_with_all = ["token_file", "no_token"])]
        token_env: Option<String>,
        /// The file that holds the token of the forge's API, by an absolute path.
        #[arg(long, value_name = "PATH", conflicts_with = "no_token")]
        token_file: Option<String>,
        /// Forget the remote's token variable or token file.
        #[arg(long)]
        no_token: bool,
    },
    /// Forget a git remote, and the mirror's refs of it; no changeset is removed.
    Remove {
        /// The remote's name.
        name: String,
    },
    /// List the store's git remotes.
    List,
}

/// `auth`'s operations.
#[derive(Subcommand, Debug)]
pub enum AuthCommand {
    /// Log in to a provider, and keep its token in your login file.
    ///
    /// --gh is GitHub, at github.com. Without --with-token it runs GitHub's device flow: it
    /// prints a code and the page to enter it on (two lines on stderr), waits until you have
    /// approved the code there, and keeps the token GitHub grants, with the scopes it names.
    /// --scope names a scope to ask for and repeats; none asks for repo, which does not cover a
    /// push that changes a workflow file (add --scope repo --scope workflow). The requests are
    /// made by your curl (SWARMOPS_CURL by an absolute path, else the first on PATH), to
    /// github.com alone, in the name of the OAuth app whose client ID SWARMOPS_GH_CLIENT_ID
    /// holds: this build has none of its own, and without the variable the login is
    /// E_INVALID_ARG (details.reason client_id_unset). E_AUTH when GitHub refuses
    /// (details.reason access_denied, expired_token, device_flow_disabled, bad_client_id,
    /// expiring_token for a token that comes with a refresh token, unexpected_answer), and
    /// E_REMOTE_UNREACHABLE (details.phase login) when it does not answer; nothing is kept then.
    ///
    /// --with-token reads the token from stdin instead, and reaches no network: at most 1024
    /// visible ASCII characters, the white space around them dropped. No flag takes the token
    /// itself, which a process list would show. The token is not checked with the provider.
    ///
    /// The login file is the one SWARMOPS_AUTH_FILE names by an absolute path, else
    /// swarmops/auth.toml in your state directory ($XDG_STATE_HOME or ~/.local/state; on macOS
    /// ~/Library/Application Support). It is made with mode 0600, in a directory made with mode
    /// 0700, and holds the token in plain text. A login for a host replaces the one the file
    /// held for it (replaced). The result names the file and never holds the token. It uses no
    /// store and needs no identity.
    ///
    /// clone, fetch, push, sync and remote add send the token to an https remote at that host
    /// (or an http one, at a loopback address) which names no --token-env; a remote that names a
    /// variable goes with the variable alone.
    #[command(group(ArgGroup::new("provider").required(true).args(["gh"])))]
    Login {
        /// Log in to GitHub (github.com).
        #[arg(long)]
        gh: bool,
        /// Read the token from stdin, and ask the provider for none.
        #[arg(long)]
        with_token: bool,
        /// A scope to ask the provider for (repeatable); repo when none is named.
        #[arg(long, value_name = "SCOPE", conflicts_with = "with_token")]
        scope: Vec<String>,
    },
    /// List the logins your login file holds, without their tokens.
    ///
    /// It reads the login file alone, and reaches no network: no token is checked with its
    /// provider. No file is no logins. A login of a provider this build does not know is listed
    /// too. A file that is a symbolic link, that its group or others can read or write, or that
    /// is not a login file of this version is E_INVALID_ARG, with the file in details.auth_file.
    Status,
    /// Remove a provider's login from your login file.
    ///
    /// The token is forgotten here and not revoked at the provider: revoke it there if it may
    /// have leaked. Removing a login the file does not hold succeeds (removed is false).
    #[command(group(ArgGroup::new("provider").required(true).args(["gh"])))]
    Logout {
        /// Log out of GitHub (github.com).
        #[arg(long)]
        gh: bool,
    },
    /// Answer git's credential-helper protocol from your login file.
    ///
    /// For a plain git to use a login: git -c credential.helper='!so auth git-credential' push.
    /// git adds the operation as the last word and writes its request on stdin, key=value lines
    /// up to a blank line; at most 64 KiB are read. get prints two lines on stdout,
    /// username=x-access-token and password= with the login's token, when the request's protocol
    /// is https (or http to a loopback address) and its host is exactly a login's, port included,
    /// of a provider this build knows. For anything else it prints nothing and exits 0, and git
    /// asks its next helper. store, erase and any other word print nothing and change nothing: a
    /// remote that refuses the token does not remove the login.
    ///
    /// It prints no envelope: stdout belongs to git. A login file that is refused, a request
    /// that cannot be read and a command line it refuses have their envelope on stderr, with
    /// its exit code, and nothing on stdout. It uses no store and needs no identity. No other
    /// command prints a token.
    GitCredential {
        /// The operation git names: get, store or erase.
        #[arg(value_name = "OPERATION")]
        operation: String,
    },
}

/// `sync`'s operation besides syncing.
#[derive(Subcommand, Debug)]
pub enum SyncCommand {
    /// Show how main and a git remote's followed branch stand, as the last fetch saw it.
    ///
    /// Offline: it reads the store and its mirror only, takes no lock and runs no git. A branch
    /// never fetched gives fetched false.
    Status {
        /// The remote, by its name.
        remote: String,
        /// The most unpublished changesets to list.
        #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_SYNC_STATUS_LIMIT)]
        limit: usize,
    },
}

/// A class of git content `git import --lossy` allows, or all of them (`swarmops_api::LossyClass`
/// gives each class's meaning).
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum LossyArg {
    /// A submodule's entry: dropped.
    Gitlinks,
    /// A name that is no path component: not UTF-8, . or .., empty, or holding a /: dropped.
    Paths,
    /// A mode git does not write, such as 100664: normalized.
    Modes,
    /// A tree out of git's order, or naming an entry twice: put in order.
    TreeOrder,
    /// An entry naming an empty tree: dropped.
    EmptyTrees,
    /// A commit whose bytes the changeset cannot keep: kept as its fields hold it.
    Nonstandard,
    /// Every class.
    All,
}

/// A kind of forge a remote may live on (`swarmops_api::ForgeKind` gives each its word).
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum ForgeArg {
    /// GitHub.
    Github,
    /// Forgejo.
    Forgejo,
    /// Gitea.
    Gitea,
}

impl ForgeArg {
    /// The kind it names.
    pub fn kind(self) -> ForgeKind {
        match self {
            ForgeArg::Github => ForgeKind::Github,
            ForgeArg::Forgejo => ForgeKind::Forgejo,
            ForgeArg::Gitea => ForgeKind::Gitea,
        }
    }
}

/// What `git import --gitlinks` does with a submodule's entry.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gitlinks {
    /// Refuse the commit that holds one (E_GIT_IMPORT_LOSSY).
    Refuse,
    /// Drop it, and name the class in the changeset's git.lossy metadata.
    Drop,
}

impl LossyArg {
    /// The class it names; `None` for `all`.
    fn class(self) -> Option<LossyClass> {
        Some(match self {
            LossyArg::Gitlinks => LossyClass::Gitlinks,
            LossyArg::Paths => LossyClass::Paths,
            LossyArg::Modes => LossyClass::Modes,
            LossyArg::TreeOrder => LossyClass::TreeOrder,
            LossyArg::EmptyTrees => LossyClass::EmptyTrees,
            LossyArg::Nonstandard => LossyClass::Nonstandard,
            LossyArg::All => return None,
        })
    }
}

/// The classes a `git import` line allows, each once, in the order of [`LossyClass::ALL`]: those
/// its `--lossy` names (`all`: every one), but for gitlinks when `--gitlinks` is given, which then
/// decides that class alone.
pub fn lossy_classes(lossy: &[LossyArg], gitlinks: Option<Gitlinks>) -> Vec<LossyClass> {
    let named = |class: LossyClass| {
        (lossy.iter()).any(|&arg| arg == LossyArg::All || arg.class() == Some(class))
    };
    let allowed = |&class: &LossyClass| match gitlinks {
        Some(choice) if class == LossyClass::Gitlinks => choice == Gitlinks::Drop,
        _ => named(class),
    };
    LossyClass::ALL.into_iter().filter(allowed).collect()
}

/// `op`'s operations: the operation log, and undo.
#[derive(Subcommand, Debug, Clone)]
pub enum OpCommand {
    /// List the store's operations, newest first: each write transaction, its changesets and
    /// its ref moves.
    Log {
        /// List the operations numbered below OP: the last op of a page reads on from there.
        #[arg(long, value_name = "OP")]
        before: Option<u64>,
        /// The most operations to list.
        #[arg(short = 'n', long, value_name = "N", default_value_t = DEFAULT_OP_LOG_LIMIT)]
        limit: usize,
        /// The most changesets to list for each operation.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_CHANGESETS)]
        max_changesets: usize,
    },
    /// Move every ref operation OP moved back to what it named before, all or none.
    ///
    /// Each ref must still name what the operation set it to (or what it named before, which
    /// is skipped): one that was moved since stops the undo with E_CAS_MISMATCH, and nothing is
    /// written. An undo run again is a replay (already_applied). Changesets are never removed.
    ///
    /// main moves only forward: an undo that would move it back is E_REF_PROTECTED, and nothing
    /// is written; land a change that reverts it instead.
    Undo {
        // Help given as `help` rather than a doc comment: rustdoc would take `<op>` for HTML.
        #[arg(
            value_name = "OP",
            help = "The operation's id, as op log prints it: <op>:<crc> (4:9f3a01c2). A bare \
                    number is E_INVALID_ARG."
        )]
        op: String,
    },
}

/// What a command line asks for.
#[derive(Debug)]
pub enum Parsed {
    /// A command to run, and the operation it names.
    Run(Cli, &'static str),
    /// `--help` or `--version`: clap's text to print, which is not an envelope.
    Text(clap::Error),
    /// A usage error, with as much of the line as could be read despite it.
    Usage {
        /// clap's error, for the line with each control character in it escaped.
        error: clap::Error,
        /// The name the line invokes the program by, which clap's usage lines give: the file
        /// name of its first word, `so` or `swarmops`; `swarmops` if that has no UTF-8 file name.
        /// `None` leaves clap's own, `swarmops`.
        bin: Option<String>,
        /// The subcommands named, outermost first, as far as they could be read.
        path: Vec<String>,
        /// The global flags, as far as they could be read.
        global: Global,
    },
}

impl Parsed {
    /// Whether the line runs `swarmops mcp`, `swarmops serve` or `swarmops auth git-credential`,
    /// as far as it could be read: a command to run, or a usage error in its arguments. Their
    /// stdout belongs to a protocol. A usage error counts when the subcommands it could read
    /// name one of those operations: `auth` alone names none.
    pub fn runs_mcp(&self) -> bool {
        match self {
            Parsed::Run(_, op) => PROTOCOL_OPS.contains(op),
            Parsed::Usage { path, .. } => {
                let path: Vec<&str> = path.iter().map(String::as_str).collect();
                op_name(&path).is_some_and(|op| PROTOCOL_OPS.contains(&op))
            }
            Parsed::Text(_) => false,
        }
    }
}

/// Reads the command line `args`, the program's name first.
pub fn parse(args: &[OsString]) -> Parsed {
    // Parsing gives `grammar` the name the line invokes the program by, for its usage lines: the
    // file name of the first word, if it is UTF-8. Without one, clap's subcommand usage lines and
    // messages name no program (`Usage: ref set …`), so name it `swarmops` here.
    // The help screens the CLI lays out itself name the program the same way in their examples.
    let first = args.first().map(OsString::as_os_str);
    let mut grammar = help::shaped(command(), help::invoked(first));
    if first
        .and_then(|first| Path::new(first).file_name()?.to_str())
        .is_none()
    {
        grammar.set_bin_name(grammar.get_name().to_owned());
    }
    let parsed = grammar
        .try_get_matches_from_mut(args)
        .and_then(|matches| Ok((Cli::from_arg_matches(&matches)?, path(&matches))));
    match parsed {
        Ok((mut cli, path)) => {
            settle_format(&mut cli.global, args);
            // Every leaf names an operation (a unit test checks), so NO_OP is never used here.
            // `serve --prepare` is a store command of its own, its envelope on stdout.
            let op = match &cli.command {
                Command::Serve(serve) if serve.prepare => SERVE_PREPARE,
                _ => op_name(&path).unwrap_or(NO_OP),
            };
            Parsed::Run(cli, op)
        }
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            Parsed::Text(error)
        }
        Err(error) => {
            // Read the line again, ignoring errors, for what it names despite the one found.
            let partial = command().ignore_errors(true).try_get_matches_from(args);
            let (path, mut global) = partial.map_or_else(
                |_| (Vec::new(), Global::default()),
                |matches| {
                    let global = Global::from_arg_matches(innermost(&matches)).unwrap_or_default();
                    (path(&matches), global)
                },
            );
            settle_format(&mut global, args);
            Parsed::Usage {
                error: shown(args, error),
                bin: grammar.get_bin_name().map(str::to_owned),
                path,
                global,
            }
        }
    }
}

/// `error`, which refused the line `args`, as it is to be shown. clap echoes the line's words in
/// its text, and a newline in one would split that text where `commands::usage` reads it by its
/// lines and blank lines. So where a word holds a control character, the error of the line with
/// each such word escaped; `error` itself where none does, or where the escaped line is not
/// refused alike.
fn shown(args: &[OsString], error: clap::Error) -> clap::Error {
    let holds_control = |arg: &OsString| arg.to_string_lossy().chars().any(char::is_control);
    if !args.iter().any(holds_control) {
        return error;
    }
    let escaped = args.iter().map(|arg| {
        if holds_control(arg) {
            OsString::from(output::printable(&arg.to_string_lossy()))
        } else {
            arg.clone()
        }
    });
    match command().try_get_matches_from(escaped) {
        Err(again) if again.kind() == error.kind() => again,
        _ => error,
    }
}

/// The operation the subcommand path `path` names, as the envelope's `op` gives it: the
/// operations spec's library name (`cat` runs `read_file`), so that a local and a remote
/// store name it alike. `None` for a path that names no operation.
pub fn op_name<S: AsRef<str>>(path: &[S]) -> Option<&'static str> {
    let path: Vec<&str> = path.iter().map(AsRef::as_ref).collect();
    Some(match path[..] {
        ["init"] => "repo_init",
        ["info"] => "repo_info",
        ["whoami"] => "whoami",
        ["schema"] => "schema",
        ["commit"] => "commit",
        ["land"] => "land",
        ["land-check"] => "land_check",
        ["land-group"] => "land_group",
        ["queue", "enqueue"] => "queue_enqueue",
        ["queue", "status"] => "queue_status",
        ["queue", "withdraw"] => "queue_withdraw",
        ["queue", "wait"] => "queue_wait",
        ["queue", "run"] => "queue_run",
        ["rebase"] => "rebase",
        ["revert"] => "revert",
        ["resolve"] => "resolve_rev",
        ["blob", "put"] => "blob_put",
        ["blob", "has"] => "blob_has",
        ["blob", "get"] => "blob_get",
        ["ws", "create"] => "ws_create",
        ["ws", "status"] => "ws_status",
        ["ws", "diff"] => "ws_diff",
        ["ws", "commit"] => "ws_commit",
        ["ws", "rebase"] => "ws_rebase",
        ["ws", "resolve"] => "ws_resolve",
        ["ws", "land"] => "ws_land",
        ["ws", "materialize"] => "ws_materialize",
        ["ws", "discard"] => "ws_discard",
        ["ws", "snapshot"] => "ws_snapshot",
        ["ws", "list"] => "ws_list",
        ["ws", "info"] => "ws_info",
        ["ws", "delete"] => "ws_delete",
        ["ws", "hook"] => "ws_hook",
        ["check", "list"] => "check_list",
        ["check", "lint"] => "check_lint",
        ["check", "plan"] => "check_plan",
        ["check", "run"] => "check_run",
        ["check", "runs"] => "check_runs",
        ["check", "log"] => "check_log",
        ["check", "record"] => "check_record",
        ["check", "status"] => "check_status",
        ["check", "wait"] => "check_wait",
        ["cat"] => "read_file",
        ["ls"] => "read_tree",
        ["show"] => "show",
        ["log"] => "log",
        ["ancestry"] => "ancestry",
        ["history"] => "path_history",
        ["diff"] => "diff",
        ["merge-base"] => "merge_base",
        ["ref", "list"] => "ref_list",
        ["ref", "set"] => "ref_set",
        ["ref", "delete"] => "ref_delete",
        ["ref", "log"] => "ref_log",
        ["ref", "txn"] => "ref_txn",
        ["op", "log"] => "op_log",
        ["op", "undo"] => "undo",
        ["verify"] => "verify",
        ["gc"] => "gc",
        ["repair"] => "repair",
        ["upgrade"] => "upgrade",
        ["git", "import"] => "git_import",
        ["git", "export"] => "git_export",
        ["clone"] => "clone_repo",
        ["remote", "add"] => "remote_add",
        ["remote", "set"] => "remote_set",
        ["remote", "remove"] => "remote_remove",
        ["remote", "list"] => "remote_list",
        ["fetch"] => "fetch",
        ["push"] => "push",
        ["sync"] => "sync",
        ["sync", "status"] => "sync_status",
        ["mcp"] => "mcp",
        ["serve"] => "serve",
        ["derive"] => "derive",
        ["auth", "login"] => "auth_login",
        ["auth", "status"] => "auth_status",
        ["auth", "logout"] => "auth_logout",
        ["auth", "git-credential"] => "auth_git_credential",
        ["update"] => "update",
        _ => return None,
    })
}

/// `cat --lines A-B`: two line numbers, such as 10-20. Whether they make a range `read_file` takes
/// (numbered from 1, ending at or after its start) is the operation's to say, as for every client.
fn line_range(text: &str) -> Result<LineRange, String> {
    let number = |digits: &str| {
        let decimal = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        decimal.then(|| digits.parse().ok()).flatten()
    };
    let range = text
        .split_once('-')
        .and_then(|(first, last)| Some(LineRange::new(number(first)?, number(last)?)));
    range.ok_or_else(|| "expected two line numbers, A-B, such as 10-20".to_owned())
}

/// The usage line of the subcommand `path` names, or of the deepest part of it that names
/// one, with the program named `bin` as clap's own usage lines name it (see [`Parsed::Usage`]):
/// `Usage: so <path> …`.
pub fn usage(bin: Option<&str>, path: &[String]) -> String {
    located(command(), bin, path).render_usage().to_string()
}

/// The help screen of the subcommand `path` names (the program's own for no path), or of the
/// deepest part of it that names one, as `-h` prints it for the program named `bin`: what a
/// line that names no command prints at a terminal (`help::bare`).
pub fn help_screen(bin: Option<&str>, path: &[String]) -> clap::Command {
    let name = help::invoked(bin.map(std::ffi::OsStr::new));
    located(help::shaped(command(), name), bin, path)
}

/// The subcommand of `grammar` that `path` names, or the deepest part of it that names one,
/// built with the program named `bin` (`None` leaves clap's own, `swarmops`).
fn located(mut at: clap::Command, bin: Option<&str>, path: &[String]) -> clap::Command {
    if let Some(bin) = bin {
        at.set_bin_name(bin);
    }
    at.build();
    for name in path {
        match at.find_subcommand(name) {
            Some(sub) => at = sub.clone(),
            None => break,
        }
    }
    at
}

/// The grammar of [`Cli`], with a missing subcommand a usage error rather than a help screen,
/// so that it too gets an envelope.
pub(crate) fn command() -> clap::Command {
    Cli::command()
        .arg_required_else_help(false)
        .mut_subcommand("ref", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("blob", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("ws", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("git", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("op", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("remote", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("auth", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("queue", |cmd| cmd.arg_required_else_help(false))
        .mut_subcommand("check", |cmd| cmd.arg_required_else_help(false))
}

/// Of `--json` and `--human`, keeps the one given last: clap's `overrides_with` settles them
/// within one level of the line (before the subcommand, or after it), not across levels.
/// Before a `--`, each such word is the flag itself, since no option takes a value that
/// starts with `--`.
fn settle_format(global: &mut Global, args: &[OsString]) {
    if global.json && global.human {
        let mut human = false;
        for arg in args.iter().skip(1) {
            match arg.to_str() {
                Some("--") => break,
                Some("--human") => human = true,
                Some("--json") => human = false,
                _ => {}
            }
        }
        global.human = human;
        global.json = !human;
    }
}

/// The names of the subcommands `matches` holds, outermost first.
fn path(matches: &ArgMatches) -> Vec<String> {
    let mut path = Vec::new();
    let mut at = matches;
    while let Some((name, sub)) = at.subcommand() {
        path.push(name.to_owned());
        at = sub;
    }
    path
}

/// The matches of the innermost subcommand, which hold the global flags given anywhere.
fn innermost(matches: &ArgMatches) -> &ArgMatches {
    let mut at = matches;
    while let Some((_, sub)) = at.subcommand() {
        at = sub;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &[&str]) -> Vec<OsString> {
        std::iter::once("swarmops")
            .chain(line.iter().copied())
            .map(OsString::from)
            .collect()
    }

    #[test]
    fn the_grammar_is_consistent() {
        command().debug_assert();
    }

    /// Every subcommand without subcommands of its own names an operation, and no two name
    /// the same one.
    #[test]
    fn every_leaf_names_one_operation() {
        fn leaves(cmd: &clap::Command, prefix: &[String], out: &mut Vec<Vec<String>>) {
            for sub in cmd.get_subcommands().filter(|sub| sub.get_name() != "help") {
                let mut path = prefix.to_vec();
                path.push(sub.get_name().to_owned());
                // A group names no operation itself, but `sync` does and has `sync status`.
                if !sub.has_subcommands() || op_name(&path).is_some() {
                    out.push(path.clone());
                }
                if sub.has_subcommands() {
                    leaves(sub, &path, out);
                }
            }
        }
        let mut all = Vec::new();
        leaves(&command(), &[], &mut all);
        let mut ops: Vec<&str> = all
            .iter()
            .map(|path| op_name(path).unwrap_or_else(|| panic!("{path:?} names no op")))
            .collect();
        assert_eq!(ops.len(), 80);
        ops.sort_unstable();
        ops.dedup();
        assert_eq!(ops.len(), 80, "two subcommands name one op");
        assert_eq!(op_name(&["remote", "set"]), Some("remote_set"));

        // Automatic update follows every operation but these, and not `serve --prepare`,
        // which a flag names and no subcommand.
        let skipped: Vec<&str> = ops
            .iter()
            .copied()
            .filter(|op| !update_follows(op))
            .collect();
        assert_eq!(
            skipped,
            ["auth_git_credential", "mcp", "serve", "update", "ws_hook"]
        );
        assert!(!update_follows(SERVE_PREPARE));
        for op in PROTOCOL_OPS.iter().chain(&NO_UPDATE_AFTER) {
            assert!(
                ops.contains(op) || *op == SERVE_PREPARE,
                "{op} is an operation"
            );
        }
        assert!(update_follows(NO_OP), "no command line names it");
        assert_eq!(op_name(&["ref"]), None);
        assert_eq!(op_name(&["blob"]), None);
        assert_eq!(op_name(&["ws"]), None);
        assert_eq!(op_name(&["git"]), None);
        assert_eq!(op_name(&["op"]), None);
        assert_eq!(op_name(&["remote"]), None);
        assert_eq!(op_name(&["auth"]), None);
        assert_eq!(op_name(&["check"]), None);
    }

    #[test]
    fn a_command_line_parses_to_its_operation() {
        let Parsed::Run(cli, op) = parse(&args(&["ref", "set", "main", "abc", "--create"])) else {
            panic!("a valid line");
        };
        assert_eq!(op, "ref_set");
        assert!(matches!(
            cli.command,
            Command::Ref(RefCommand::Set { create: true, .. })
        ));
        // Global flags go before or after the subcommand; --pretty takes its value after `=`.
        let Parsed::Run(cli, _) = parse(&args(&["log", "--repo", "s", "--as", "a/b", "--pretty"]))
        else {
            panic!("a valid line");
        };
        assert_eq!(cli.global.repo.as_deref(), Some("s"));
        assert_eq!(cli.global.agent.as_deref(), Some("a/b"));
        assert_eq!(cli.global.pretty, Some(true));
        // Of --json and --human, the later wins, before the subcommand or after it.
        for (line, human) in [
            (&["--json", "--human", "info"][..], true),
            (&["--human", "--json", "info"], false),
            (&["--json", "--human", "info", "--json"], false),
            (&["--human", "info", "--json"], false),
            (&["--json", "info", "--human"], true),
            (&["info", "--human", "--json"], false),
        ] {
            let Parsed::Run(cli, _) = parse(&args(line)) else {
                panic!("a valid line");
            };
            assert_eq!(
                (cli.global.human, cli.global.json),
                (human, !human),
                "{line:?}"
            );
        }
    }

    /// `ref txn --move` splits at the first `=` and then the first `:`; `new` creates and
    /// `delete` deletes; any other shape is refused.
    #[test]
    fn a_txn_move_reads_name_expect_and_to() {
        let moved = super::txn_move("release/1=abc:main~1").unwrap();
        assert_eq!(moved.name, "release/1");
        assert_eq!(moved.expect.as_ref().map(Rev::as_str), Some("abc"));
        assert_eq!(moved.to.as_ref().map(Rev::as_str), Some("main~1"));
        let made = super::txn_move("tags/v1=new:delete").unwrap();
        assert_eq!((made.expect, made.to), (None, None));
        for bad in ["release/1", "release/1=abc", "=abc:def", "r=:def", "r=abc:"] {
            assert!(super::txn_move(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_usage_error_keeps_what_the_line_names() {
        let Parsed::Usage { path, global, .. } = parse(&args(&["--human", "ref", "set", "main"]))
        else {
            panic!("a usage error");
        };
        assert_eq!(path, ["ref", "set"]);
        assert!(global.human);
        let Parsed::Usage { path, .. } = parse(&args(&["frobnicate"])) else {
            panic!("a usage error");
        };
        assert_eq!(path, Vec::<String>::new());
        for line in [
            &[][..],
            &["ref"],
            &["blob"],
            &["git"],
            &["op"],
            &["auth"],
            &["check"],
        ] {
            let Parsed::Usage { error, .. } = parse(&args(line)) else {
                panic!("{line:?}: a usage error, not a help screen");
            };
            assert_eq!(error.kind(), ErrorKind::MissingSubcommand);
        }
        assert!(matches!(parse(&args(&["--version"])), Parsed::Text(_)));
        assert!(matches!(parse(&args(&["help", "log"])), Parsed::Text(_)));
        // The name the program was invoked by: the file name of the line's first word.
        for (first, name) in [
            ("swarmops", "swarmops"),
            ("so", "so"),
            ("/usr/bin/so", "so"),
        ] {
            let mut line = args(&["log", "-n", "many"]);
            line[0] = first.into();
            let Parsed::Usage { bin, .. } = parse(&line) else {
                panic!("{first}: a usage error");
            };
            assert_eq!(bin.as_deref(), Some(name), "{first}");
        }
        // A first word with no UTF-8 file name (empty, the root, or not UTF-8) leaves the program
        // `swarmops`, in the subcommands' usage lines and messages too.
        let firsts = [
            OsString::new(),
            OsString::from("/"),
            #[cfg(unix)]
            std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]),
        ];
        for first in firsts {
            for (rest, shown) in [
                (&["ref", "set"][..], "Usage: swarmops ref set"),
                (&["ref"], "'swarmops ref' requires a subcommand"),
                (&["info", "--frob"], "Usage: swarmops info"),
            ] {
                let mut line = args(rest);
                line[0] = first.clone();
                let Parsed::Usage { error, bin, .. } = parse(&line) else {
                    panic!("{first:?} {rest:?}: a usage error");
                };
                assert_eq!(bin.as_deref(), Some("swarmops"), "{first:?} {rest:?}");
                assert!(
                    error.render().to_string().contains(shown),
                    "{first:?} {rest:?}"
                );
            }
        }
    }

    /// A `git import` line: its defaults, `--lossy` repeated, a class twice, or `all`, and
    /// `--gitlinks`, which decides the gitlinks class when it is given, whatever `--lossy` says;
    /// a class that is none is a usage error of `git import`.
    #[test]
    fn a_git_import_line_names_its_classes() {
        let parsed = |line: &[&str]| {
            let Parsed::Run(cli, op) = parse(&args(line)) else {
                panic!("{line:?}: a valid line");
            };
            assert_eq!(op, "git_import", "{line:?}");
            let Command::Git(GitCommand::Import {
                path,
                git_ref,
                into,
                lossy,
                gitlinks,
            }) = cli.command
            else {
                panic!("{line:?}: git import");
            };
            (path, git_ref, into, lossy_classes(&lossy, gitlinks))
        };
        let defaults = parsed(&["git", "import", "repo"]);
        assert_eq!(
            defaults,
            ("repo".into(), "HEAD".into(), "main".into(), vec![])
        );
        let named = parsed(&[
            "git",
            "import",
            "repo",
            "--ref",
            "stable",
            "--into",
            "release/x",
            "--lossy",
            "tree_order",
            "--lossy",
            "gitlinks",
            "--lossy",
            "tree_order",
        ]);
        let classes = vec![LossyClass::Gitlinks, LossyClass::TreeOrder];
        assert_eq!(
            named,
            ("repo".into(), "stable".into(), "release/x".into(), classes)
        );
        let classes = |line: &[&str]| parsed(line).3;
        let drop = classes(&["git", "import", "r", "--gitlinks", "drop"]);
        assert_eq!(drop, [LossyClass::Gitlinks]);
        assert_eq!(
            classes(&["git", "import", "r", "--lossy", "all"]),
            LossyClass::ALL
        );
        let all_but = classes(&[
            "git",
            "import",
            "r",
            "--gitlinks",
            "refuse",
            "--lossy",
            "all",
        ]);
        let rest: Vec<LossyClass> = (LossyClass::ALL.into_iter())
            .filter(|&class| class != LossyClass::Gitlinks)
            .collect();
        assert_eq!(all_but, rest);
        let refused = classes(&[
            "git",
            "import",
            "r",
            "--lossy",
            "gitlinks",
            "--gitlinks",
            "refuse",
        ]);
        assert_eq!(refused, Vec::<LossyClass>::new());
        let Parsed::Usage { error, path, .. } =
            parse(&args(&["git", "import", "r", "--lossy", "tree-order"]))
        else {
            panic!("a usage error");
        };
        assert_eq!(error.kind(), ErrorKind::InvalidValue);
        assert_eq!(path, ["git", "import"]);
    }

    /// Every `--forge` value maps to the kind of its own name, and every kind has one value, in
    /// the order of [`ForgeKind::ALL`].
    #[test]
    fn every_forge_value_maps_to_its_kind() {
        let mut named = Vec::new();
        for &arg in ForgeArg::value_variants() {
            let value = arg.to_possible_value().expect("every value is shown");
            assert_eq!(arg.kind().as_str(), value.get_name(), "--forge");
            named.push(arg.kind());
        }
        assert_eq!(named, ForgeKind::ALL, "one value per kind, in order");
    }

    /// Every `--lossy` value but `all` maps to the class of its own name, and every class has
    /// one: a swapped arm (`paths` to modes) or a class no value names fails here.
    #[test]
    fn every_lossy_value_maps_to_its_class() {
        let mut named = Vec::new();
        for &arg in LossyArg::value_variants() {
            let value = arg.to_possible_value().expect("every value is shown");
            let name = value.get_name();

            // `all` names no class of its own.
            let Some(class) = arg.class() else {
                assert_eq!(name, "all", "only all maps to no class");
                continue;
            };
            assert_eq!(class.as_str(), name, "--lossy {name}");
            named.push(class);
        }
        assert_eq!(named, LossyClass::ALL, "one value per class, in order");
    }

    /// `cat --lines` takes two decimal line numbers, A-B: a sign, a missing number or a third
    /// is a usage error of `cat`.
    #[test]
    fn a_line_range_is_two_decimal_numbers() {
        assert_eq!(line_range("10-20"), Ok(LineRange::new(10, 20)));
        for refused in ["+5-6", "5-+6", "3", "-3", "3-", "a-b", "5-6-7", " 5-6"] {
            assert!(line_range(refused).is_err(), "{refused:?} is refused");
        }
        let line = args(&["cat", "main:a", "--lines", "+5-6"]);
        let Parsed::Usage { error, path, .. } = parse(&line) else {
            panic!("--lines +5-6: a usage error");
        };
        assert_eq!(error.kind(), ErrorKind::ValueValidation);
        assert_eq!(path, ["cat"]);
    }

    /// A `git export` line: its defaults (`main` into `main`, not forced), and `--ref`, `--branch`
    /// and `--force` given.
    #[test]
    fn a_git_export_line_takes_its_defaults() {
        let parsed = |line: &[&str]| {
            let Parsed::Run(cli, op) = parse(&args(line)) else {
                panic!("{line:?}: a valid line");
            };
            assert_eq!(op, "git_export", "{line:?}");
            let Command::Git(GitCommand::Export {
                path,
                source_ref,
                branch,
                force,
            }) = cli.command
            else {
                panic!("{line:?}: git export");
            };
            (path, source_ref, branch, force)
        };
        let defaults = parsed(&["git", "export", "repo.git"]);
        let expected = ("repo.git".into(), "main".into(), "main".into(), false);
        assert_eq!(defaults, expected);
        let line = [
            "git",
            "export",
            "repo.git",
            "--ref",
            "release/x",
            "--branch",
            "stable",
            "--force",
        ];
        let expected = ("repo.git".into(), "release/x".into(), "stable".into(), true);
        assert_eq!(parsed(&line), expected);
    }

    #[test]
    fn a_line_that_runs_mcp_is_known_as_one() {
        for line in [
            &["mcp"][..],
            &["--repo", "s", "mcp"],
            &["mcp", "--frob"],
            &["mcp", "x"],
            &["serve"],
            &["serve", "--root", "r", "--as", "person/ada"],
            &["auth", "git-credential", "get"],
            &["auth", "git-credential", "frobnicate"],
            &["auth", "git-credential"],
            &["auth", "git-credential", "get", "more"],
            &["auth", "git-credential", "--frob", "get"],
            &["--repo", "s", "auth", "git-credential", "erase"],
        ] {
            assert!(parse(&args(line)).runs_mcp(), "{line:?}");
        }
        for line in [
            &["info"][..],
            &["mcp", "--help"],
            &["frobnicate"],
            &[],
            &["serve", "--prepare"],
            &["auth"],
            &["auth", "status"],
            &["auth", "login"],
            &["auth", "frobnicate"],
            &["auth", "git-credential", "--help"],
        ] {
            assert!(!parse(&args(line)).runs_mcp(), "{line:?}");
        }
    }

    /// A line that names no command, the program alone or a family alone, with or without
    /// global flags, is refused as a missing subcommand: the one kind `help::bare` answers
    /// with a help screen. Its screen is the one `-h` prints, by the name it was invoked by.
    #[test]
    fn a_line_without_a_command_is_a_missing_subcommand() {
        for line in [
            &[][..],
            &["--repo", "s"],
            &["--human"],
            &["ws"],
            &["ref"],
            &["op"],
            &["blob"],
            &["git"],
            &["auth"],
            &["check"],
            &["--repo", "s", "ws", "--as", "agent/a"],
        ] {
            let Parsed::Usage { error, path, .. } = parse(&args(line)) else {
                panic!("{line:?}: a usage error");
            };
            assert_eq!(error.kind(), ErrorKind::MissingSubcommand, "{line:?}");
            let screen = help_screen(Some("so"), &path).render_help().to_string();
            let named: Vec<&str> = std::iter::once("so")
                .chain(path.iter().map(String::as_str))
                .collect();
            let usage = format!("\nUsage: {} [OPTIONS] <COMMAND>\n", named.join(" "));
            assert!(screen.contains(&usage), "{line:?}: {screen}");
            assert!(screen.contains("\nLearn more:\n"), "{line:?}: {screen}");
        }
        // Anything else clap refuses is another kind, and keeps its envelope everywhere.
        for line in [
            &["frobnicate"][..],
            &["ws", "frobnicate"],
            &["ws", "--frob"],
            &["log", "-n", "many"],
            &["blob", "has"],
            &["sync", "status", "--frob"],
        ] {
            let Parsed::Usage { error, .. } = parse(&args(line)) else {
                panic!("{line:?}: a usage error");
            };
            assert_ne!(error.kind(), ErrorKind::MissingSubcommand, "{line:?}");
        }
        let named = help_screen(None, &[]).render_help().to_string();
        assert!(
            named.contains("Usage: swarmops [OPTIONS] <COMMAND>"),
            "{named}"
        );
    }

    #[test]
    fn usage_lines_name_the_subcommand() {
        assert_eq!(
            usage(None, &["log".to_owned()]),
            "Usage: swarmops log [OPTIONS] [REV]"
        );
        assert!(usage(None, &[]).starts_with("Usage: swarmops [OPTIONS] <COMMAND>"));
        let set = usage(None, &["ref".to_owned(), "set".to_owned(), "x".to_owned()]);
        assert!(set.starts_with("Usage: swarmops ref set "), "{set}");
        // The program by the name the line invoked it by.
        assert_eq!(
            usage(Some("so"), &["log".to_owned()]),
            "Usage: so log [OPTIONS] [REV]"
        );
        let set = usage(Some("so"), &["ref".to_owned(), "set".to_owned()]);
        assert!(set.starts_with("Usage: so ref set "), "{set}");
    }
}
