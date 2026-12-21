//! The command line (operations spec §1): global flags, one subcommand per operation, and the
//! operation's name each subcommand stands for in the envelope.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use clap::error::ErrorKind;
use clap::{ArgGroup, ArgMatches, CommandFactory, FromArgMatches, ValueEnum};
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
a branch that takes pull requests only. It needs an identity: it moves main. sync status shows \
where main and the remote stand, offline.";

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
#[derive(Debug)]
pub struct Cli {
    pub global: Global,
    pub command: Command,
}

const _: () = {
    const LONG_ABOUT: &str = "Source control for coding-agent swarms.\n\
        \n\
        Every command but mcp, serve, derive --follow, check log --follow and auth \
        git-credential prints one JSON envelope on stdout, or at a terminal its text rendering; \
        at a terminal, the program alone or a command group alone prints its help screen instead \
        of its usage error, unless --json or SWARMOPS_FORMAT=json is given. The program's own \
        help screen is laid out by the `help` module, which shows the first line of this and \
        says the rest under its own headings.";

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let group = ::clap::ArgGroup::new("Cli").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<Global>(command, update);
        let command = <Command as ::clap::Subcommand>::augment_subcommands(command);
        let command = command
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::relaxed(command, update);
        command
            .about("Source control for coding-agent swarms")
            .long_about(LONG_ABOUT)
            .version(crate::version::version())
    }

    #[automatically_derived]
    impl ::clap::Parser for Cli {}

    #[automatically_derived]
    impl ::clap::CommandFactory for Cli {
        fn command() -> ::clap::Command {
            <Self as ::clap::Args>::augment_args(::clap::Command::new("swarmops"))
        }

        fn command_for_update() -> ::clap::Command {
            <Self as ::clap::Args>::augment_args_for_update(::clap::Command::new("swarmops"))
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for Cli {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                global: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
                command: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            ::clap::FromArgMatches::update_from_arg_matches_mut(&mut self.global, matches)?;
            ::clap::FromArgMatches::update_from_arg_matches_mut(&mut self.command, matches)?;
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for Cli {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("Cli"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// The flags every command takes, before or after its subcommand.
#[derive(Debug, Default, Clone)]
pub struct Global {
    /// The store to use (default: $SWARMOPS_REPO).
    pub repo: Option<String>,
    // Help given as `help` rather than a doc comment: rustdoc would take `<family>` for HTML.
    pub agent: Option<String>,
    /// Print the JSON envelope (default: when stdout is no terminal, or $SWARMOPS_FORMAT is json).
    pub json: bool,
    /// Print a short text instead (default: at a terminal, or $SWARMOPS_FORMAT is human).
    pub human: bool,
    /// Pretty-print the JSON, and print JSON (default: when stdout is a terminal).
    pub pretty: Option<bool>,
}

const _: () = {
    const HELP_JSON: &str = "Print the JSON envelope (default: when stdout is no terminal, or \
        $SWARMOPS_FORMAT is json)";
    const HELP_HUMAN: &str =
        "Print a short text instead (default: at a terminal, or $SWARMOPS_FORMAT is human)";

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let members = ["repo", "agent", "json", "human", "pretty"];
        let group = ::clap::ArgGroup::new("Global").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("repo")
            .value_name("REPO")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The store to use (default: $SWARMOPS_REPO)")
            .long("repo")
            .global(true)
            .value_name("STORE");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("agent")
            .value_name("AGENT")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("as")
            .global(true)
            .value_name("AGENT")
            .help("The agent to act as, <family>/<instance> (default: $SWARMOPS_AGENT)");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("json")
            .value_name("JSON")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_JSON)
            .long("json")
            .global(true)
            .overrides_with("human");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("human")
            .value_name("HUMAN")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_HUMAN)
            .long("human")
            .global(true)
            .overrides_with("json");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("pretty")
            .value_name("PRETTY")
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::Set)
            .help("Pretty-print the JSON, and print JSON (default: when stdout is a terminal)")
            .long("pretty")
            .global(true)
            .value_name("BOOL")
            .num_args(0..=1)
            .require_equals(true)
            .default_missing_value("true");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("The flags every command takes, before or after its subcommand")
            .long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for Global {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                repo: matches.remove_one("repo"),
                agent: matches.remove_one("agent"),
                json: __clap_support::required(matches, "json")?,
                human: __clap_support::required(matches, "human")?,
                pretty: matches.remove_one("pretty"),
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("repo") {
                self.repo = matches.remove_one("repo");
            }
            if matches.contains_id("agent") {
                self.agent = matches.remove_one("agent");
            }
            if matches.contains_id("json") {
                self.json = __clap_support::required(matches, "json")?;
            }
            if matches.contains_id("human") {
                self.human = __clap_support::required(matches, "human")?;
            }
            if matches.contains_id("pretty") {
                self.pretty = matches.remove_one("pretty");
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for Global {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("Global"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// One operation.
#[derive(Debug)]
pub enum Command {
    /// Create a store in DIR, and describe it.
    Init {
        /// The directory to create the store in.
        dir: String,
        /// The repository's name, at most 255 bytes (default: the directory's name).
        name: Option<String>,
        /// The store format, 1, 2 or 3 (default: this build's, 3). Formats 2 and 3 take
        /// free-form branches and tags; v0.11.x and older open no format 3 store.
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
        name: Option<String>,
    },
    /// Record a changeset from a list of changes; with --advance, also move that ref to it.
    Commit {
        /// The commit message.
        message: String,
        /// A JSON file holding an array of changes, or - for stdin: at most 64 MiB.
        changes: String,
        /// The changeset to commit on top of (default: main's head, if main exists).
        parent: Option<String>,
        /// Record the changeset even if it changes nothing.
        allow_empty: bool,
        advance: Option<String>,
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
        head: String,
        /// Where the change starts: a first-parent ancestor of HEAD, whose own changes are not
        /// landed (default: the merge base of HEAD and the ref's head, along first parents).
        base: Option<String>,
        target: String,
        /// The new changeset's message (default: HEAD's).
        message: Option<String>,
        key: Option<String>,
        /// How many times to try to publish before E_CAS_RETRY_EXHAUSTED: 1 to 32.
        max_attempts: u32,
        /// The most bytes of hunk text an E_CONFLICT report carries: from the first hunk past
        /// them it leaves the texts out (truncated), and keeps the hunks' line positions and the
        /// blob ids.
        max_conflict_bytes: u64,
        resolve: Option<String>,
        expect_target: Option<String>,
        /// A JSON file holding an array of changes to commit on HEAD first, or - for stdin: at
        /// most 64 MiB. The land commits them and lands that changeset in one transaction; needs
        /// --message, which both changesets take.
        changes: Option<String>,
        /// Write nothing: say what the land would come to, as land-check does for HEAD alone
        /// (the envelope's op is land_check).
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
        heads: Vec<String>,
        /// The ref they would land on: main or a release ref (release/NAME).
        onto: String,
        /// The most bytes of hunk text each conflicting change's report carries, as land's.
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
        heads: Vec<String>,
        /// The ref they land on: main or a release ref (release/NAME).
        onto: String,
        /// How many times to plan and publish before E_CAS_RETRY_EXHAUSTED: 1 to 32.
        max_attempts: u32,
        /// The most bytes of hunk text each conflicting change's report carries, as land's.
        max_conflict_bytes: u64,
    },
    /// Queue changes to land on a ref once a check of them passes.
    ///
    /// A queue's runner, one per ref, builds the open entries into a chain on the ref's head,
    /// checks prefixes of it with the repository's check (.swarmops/workspaces.json's
    /// check.argv) and moves the ref, in queue order, only to a checked tree. An entry whose
    /// check fails is removed, with its reason; the others land. enqueue starts the runner.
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
        head: String,
        /// Where the change starts: a first-parent ancestor of HEAD (default: the merge base of
        /// HEAD and the ref's head, along first parents).
        base: Option<String>,
        onto: String,
        /// The new changeset's message (default: HEAD's).
        message: Option<String>,
        key: Option<String>,
        /// The most bytes of hunk text an E_CONFLICT report carries, as land's.
        max_conflict_bytes: u64,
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
        changeset: String,
        /// Why, 1 to 4,096 bytes: recorded, and the default message's body.
        reason: String,
        /// Take back the range after this first-parent ancestor of REV, at most 256 changesets
        /// (default: REV alone).
        since: Option<String>,
        /// The ref to land the revert on: main or a release ref (release/NAME).
        onto: String,
        key: Option<String>,
        /// The landed changeset's message (default: "Revert", 12 hex digits of REV and its
        /// title, then the reason).
        message: Option<String>,
        expect_target: Option<String>,
    },
    /// Store content as a blob for a commit to name by its id, or ask which blobs the store
    /// holds.
    Blob(BlobCommand),
    /// Work in a directory of your own: a workspace holds a sparse copy of a changeset's tree.
    ///
    /// Edit its files with any tool, build and test there, then commit, rebase and land with one
    /// command each. A command inside a workspace finds it and its store; --ws NAME or --ws-path
    /// DIR names another.
    Ws(WsCommand),
    /// List the checks a tree names in .swarmops/checks.toml, lint them, plan which a change
    /// needs, run one stage of them, read a log.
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
        target: String,
        /// Start at byte N of the file; a truncated result's next_offset reads on from there.
        offset: u64,
        /// Print lines A to B only, numbered from 1, both included, such as 10-20.
        lines: Option<LineRange>,
        /// The most content bytes to print.
        max_bytes: u64,
    },
    /// List one directory at a revision (the root without a PATH), and with --depth the
    /// directories below it.
    Ls {
        // Split at the first ':' as `cat`'s target is (see there).
        /// The revision, and the directory's path after the first ':'.
        target: String,
        /// How many levels to list: 1 for the directory's own entries, 2 for theirs too, and so
        /// on, up to 64.
        depth: u32,
        /// The most entries to list.
        limit: usize,
        /// Resume a listing: the previous page's cursor, exactly as it was returned.
        cursor: Option<String>,
    },
    /// Show one changeset.
    Show {
        /// The changeset.
        rev: String,
        /// The most changes to list.
        max_changes: usize,
        /// Also check the changeset's signature against signing.toml, with the user's
        /// ssh-keygen or gpg, and give the result as signed.
        signed: bool,
    },
    /// List history along first parents, newest first.
    Log {
        /// Where to start (default: main).
        rev: Option<String>,
        /// The most changesets to list.
        limit: usize,
        /// Resume a log: the previous page's cursor, exactly as it was returned.
        cursor: Option<String>,
        /// Only the changesets that change PATH, or anything below it; give it again for more.
        paths: Vec<String>,
        /// Also check each changeset's signature against signing.toml, with the user's
        /// ssh-keygen or gpg, and give the result as signed.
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
        limit: usize,
        /// Resume the list: the previous page's cursor, exactly as it was returned, with the same
        /// FROM and TO.
        cursor: Option<String>,
    },
    /// List the changesets that changed a path, newest first, along first parents.
    History {
        // Split at the first ':' as `cat`'s target is (see there).
        /// The revision and the path (a file, or a directory), split at the first ':'.
        target: String,
        /// The most changesets to list.
        limit: usize,
        /// Resume a history: the previous page's cursor, exactly as it was returned.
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
        limit: usize,
        /// The most bytes of the first page's files, as JSON (the first file comes all the
        /// same, its hunks cut to fit).
        max_bytes: u64,
    },
    /// List refs, or move one by compare-and-swap.
    Ref(RefCommand),
    /// List the store's operations, or undo one.
    Op(OpCommand),
    /// Check the store's consistency.
    Verify {
        /// Re-hash every object, and check the derived values against the objects, too.
        deep: bool,
        /// List at most N problems, 1 to 1,000 (default: 1,000); found counts them all.
        max_findings: Option<u32>,
    },
    /// Remove the store's leftovers: temp files past a day, a crashed create's staging,
    /// derived values of older versions, what an upgrade left. Never an object or a changeset.
    Gc {
        /// List what it would remove, and remove nothing.
        dry_run: bool,
    },
    /// Rebuild what the journal can rebuild, quarantine damaged objects, drop damaged cache
    /// entries, then verify; the journal itself is never cut.
    Repair {
        /// List what it would do, and write nothing.
        dry_run: bool,
    },
    /// Move the store to the latest format this build writes. Irreversible: older releases do
    /// not open it afterwards.
    Upgrade,
    /// Bring history in from git, or send it back.
    Git(GitCommand),
    /// Make a store from a git remote.
    Clone {
        /// The remote's URL.
        url: String,
        /// The directory to make the store in: absent or empty.
        into: String,
        /// The repository's name (default: the URL's last path component, without .git).
        name: Option<String>,
        /// The remote branch main follows (default: the remote's default branch).
        branch: Option<String>,
        /// The name to record the remote under.
        remote: String,
        /// The environment variable that holds a token for the remote, by its name.
        token_env: Option<String>,
        /// A class of content the import may drop or normalize, as git import's.
        lossy: Vec<LossyArg>,
    },
    /// Add, change, remove or list the store's git remotes.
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
    Push {
        /// The remote, by its name.
        remote: String,
        target: Option<String>,
    },
    /// Land main's unpublished changes onto a git remote's head, and push them.
    Sync {
        /// The remote, by its name.
        remote: Option<String>,
        /// Land onto the remote's head and move main, but push nothing.
        no_push: bool,
        /// How many times to fetch and land again when the remote or main moved meanwhile:
        /// 1 to 32.
        max_attempts: u32,
        /// `sync status`.
        status: Option<SyncCommand>,
    },
    /// Serve the store's operations to an agent as an MCP server on stdin and stdout.
    ///
    /// One tool per operation (repo_info, resolve_rev, read_file, read_tree, show, log, ancestry,
    /// path_history, diff, merge_base, op_log, ref_list, ref_set, ref_delete, ref_log, ref_txn,
    /// undo, commit, land, revert, land_check, land_group, check_list, check_lint, check_plan,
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
        after: Option<u64>,
        /// Keep deriving what the journal records, until killed.
        follow: bool,
        /// With --follow: how many milliseconds to wait before looking again, once caught up.
        interval_ms: u64,
        /// With --follow: start from the journal's first frame, not its end.
        from_start: bool,
    },
    /// Keep, list or remove your logins, or hand one to git: a token per host, in one file of
    /// your own.
    Auth(AuthCommand),
    /// Replace this program, swarmops and so, with the latest release, or set automatic
    /// update. Touches no store and never runs upgrade.
    Update {
        /// Look for the latest release and say what it is: install nothing.
        check: bool,
        /// Turn this install's automatic update on or off, in its receipt. Reaches no network.
        auto: Option<AutoArg>,
        /// Say whether this install updates itself, and what decided so. Reaches no network.
        status: bool,
        /// Do what automatic update does: install the latest release only if it is marked
        /// for the installed line, and leave a note of what was done.
        background: bool,
    },
}

const _: () = {
    const HELP_INIT_FORMAT: &str = "The store format, 1, 2 or 3 (default: this build's, 3). \
        Formats 2 and 3 take free-form branches and tags; v0.11.x and older open no format 3 \
        store";
    const LONG_ABOUT_WHOAMI: &str = "Show the identity this caller's changes carry.\n\
        \n\
        An identified caller gets its agent, its run id when it has one, and auth \"trust\"; a \
        caller without an identity gets auth \"anonymous\" and no agent field at all.";
    const ABOUT_COMMIT: &str =
        "Record a changeset from a list of changes; with --advance, also move that ref to it";
    const LONG_ABOUT_LAND: &str = "Merge a change three-way onto a ref and publish it there as one \
        new changeset.\n\
        \n\
        The change is HEAD with its first-parent chain since the base, squashed: the new \
        changeset's parent is the ref's head, it holds what the chain changed merged with what \
        the ref gained since the base, and the ref moves to it in the same transaction. A ref \
        that moves meanwhile makes the land merge again onto its new head and retry, up to \
        --max-attempts times. A conflict is E_CONFLICT (exit 3), with each conflicting file in \
        details.report, and nothing is recorded; land again with --resolve to resolve it without \
        a checkout.";
    const HELP_LAND_BASE: &str = "Where the change starts: a first-parent ancestor of HEAD, whose \
        own changes are not landed (default: the merge base of HEAD and the ref's head, along \
        first parents)";
    const HELP_LAND_MAX_CONFLICT_BYTES: &str = "The most bytes of hunk text an E_CONFLICT report \
        carries: from the first hunk past them it leaves the texts out (truncated), and keeps \
        the hunks' line positions and the blob ids";
    const HELP_LAND_CHANGES: &str = "A JSON file holding an array of changes to commit on HEAD \
        first, or - for stdin: at most 64 MiB. The land commits them and lands that changeset in \
        one transaction; needs --message, which both changesets take";
    const HELP_LAND_DRY_RUN: &str = "Write nothing: say what the land would come to, as land-check \
        does for HEAD alone (the envelope's op is land_check)";
    const LONG_ABOUT_LAND_CHECK: &str = "Say what landing changes in order onto a ref would come \
        to, writing nothing.\n\
        \n\
        Each HEAD, with its first-parent chain since its merge base with the ref's head, is \
        merged onto what the clean ones before it make, as land would land them one after \
        another: clean, with the root tree its landed changeset would have and the paths it \
        changes; replayed; nothing_to_land; or conflict, with the report land gives in \
        E_CONFLICT. It takes no lock and writes nothing, and exits 0 whatever the outcomes. A \
        HEAD not found, or a merge in a chain, fails the whole check as it fails a land.";
    const HELP_LAND_CHECK_MAX_CONFLICT_BYTES: &str =
        "The most bytes of hunk text each conflicting change's report carries, as land's";
    const ABOUT_LAND_GROUP: &str =
        "Land changes in order onto a ref as one operation: one changeset each, one move";
    const LONG_ABOUT_LAND_GROUP: &str = "Land changes in order onto a ref as one operation: one \
        changeset each, one move.\n\
        \n\
        Each HEAD, with its first-parent chain since its merge base with the ref's head, is \
        merged onto what the clean ones before it make, as land-check plans them. The clean ones \
        are recorded as a chain of landed changesets, each on the one before, with one move of \
        the ref to the last: one operation in op log, all of it or none after a crash. A \
        conflicting change is reported, as land reports it, and passed over; one with nothing to \
        land lands nothing. With no clean change it is E_NOTHING_TO_LAND, each change's outcome \
        in details.items. A ref that moves after the plan makes it plan again.";
    const HELP_LAND_GROUP_MAX_CONFLICT_BYTES: &str =
        "The most bytes of hunk text each conflicting change's report carries, as land's";
    const LONG_ABOUT_QUEUE: &str = "Queue changes to land on a ref once a check of them passes.\n\
        \n\
        A queue's runner, one per ref, builds the open entries into a chain on the ref's head, \
        checks prefixes of it with the repository's check (.swarmops/workspaces.json's \
        check.argv) and moves the ref, in queue order, only to a checked tree. An entry whose \
        check fails is removed, with its reason; the others land. enqueue starts the runner.";
    const ABOUT_REBASE: &str = "Merge a change three-way onto a ref's head and record the result \
        there as one changeset, moving no ref";
    const LONG_ABOUT_REBASE: &str = "Merge a change three-way onto a ref's head and record the \
        result there as one changeset, moving no ref.\n\
        \n\
        The change is HEAD with its first-parent chain since the base, merged as land merges it; \
        the new changeset's parent is the ref's head, and the ref stays where it is. Build and \
        test that changeset, then land it with --expect-target set to the head it was rebased \
        onto: the landed tree is then the tested one. A conflict is E_CONFLICT (exit 3), as a \
        land's, and nothing is recorded.";
    const HELP_REBASE_BASE: &str = "Where the change starts: a first-parent ancestor of HEAD \
        (default: the merge base of HEAD and the ref's head, along first parents)";
    const LONG_ABOUT_REVERT: &str = "Take back a changeset, or a range of a ref's history, by \
        landing its inverse.\n\
        \n\
        The land commits, on REV, every path the range (SINCE, REV] touched set to what SINCE \
        held there, and lands that change from REV onto the ref: what the ref gained since \
        stays, and a later change to the same lines is E_CONFLICT (exit 3), naming the changeset \
        that made it, with nothing recorded. The landed changeset records the range as reverts \
        and the reason as revert_reason; show prints both. Merges in the range are taken back \
        against their first parents.";
    const HELP_REVERT_SINCE: &str = "Take back the range after this first-parent ancestor of REV, \
        at most 256 changesets (default: REV alone)";
    const HELP_REVERT_MESSAGE: &str = "The landed changeset's message (default: \"Revert\", 12 hex \
        digits of REV and its title, then the reason)";
    const ABOUT_BLOB: &str = "Store content as a blob for a commit to name by its id, or ask which \
        blobs the store holds";
    const ABOUT_WS: &str =
        "Work in a directory of your own: a workspace holds a sparse copy of a changeset's tree";
    const LONG_ABOUT_WS: &str = "Work in a directory of your own: a workspace holds a sparse copy \
        of a changeset's tree.\n\
        \n\
        Edit its files with any tool, build and test there, then commit, rebase and land with \
        one command each. A command inside a workspace finds it and its store; --ws NAME or \
        --ws-path DIR names another.";
    const ABOUT_CHECK: &str = "List the checks a tree names in .swarmops/checks.toml, lint them, \
        plan which a change needs, run one stage of them, read a log";
    const HELP_RESOLVE_REV: &str = "The revision: a ref name, a full changeset id or a unique \
        prefix of 12 or more of its hex digits, then any number of ~N suffixes";
    const HELP_CAT_OFFSET: &str =
        "Start at byte N of the file; a truncated result's next_offset reads on from there";
    const ABOUT_LS: &str = "List one directory at a revision (the root without a PATH), and with \
        --depth the directories below it";
    const HELP_LS_DEPTH: &str = "How many levels to list: 1 for the directory's own entries, 2 for \
        theirs too, and so on, up to 64";
    const HELP_SHOW_SIGNED: &str = "Also check the changeset's signature against signing.toml, \
        with the user's ssh-keygen or gpg, and give the result as signed";
    const HELP_LOG_PATHS: &str =
        "Only the changesets that change PATH, or anything below it; give it again for more";
    const HELP_LOG_SIGNED: &str = "Also check each changeset's signature against signing.toml, \
        with the user's ssh-keygen or gpg, and give the result as signed";
    const ABOUT_ANCESTRY: &str = "Compare two revisions' ancestry along every parent: whether FROM \
        is an ancestor of TO, their merge bases, and a page of the changesets TO reaches and \
        FROM does not";
    const HELP_ANCESTRY_CURSOR: &str = "Resume the list: the previous page's cursor, exactly as it \
        was returned, with the same FROM and TO";
    const ABOUT_MERGE_BASE: &str =
        "Find where REV forks from ONTO along first parents, and list what REV changed since";
    const LONG_ABOUT_MERGE_BASE: &str = "Find where REV forks from ONTO along first parents, and \
        list what REV changed since.\n\
        \n\
        Prints the merge base, both revisions as full ids, and the first page of the unified \
        diff from the base to REV, read in one snapshot. Read the next pages with diff BASE \
        REV-ID --format unified --cursor C: the ids keep them on this base when a ref moves. \
        Revisions that share no first-parent ancestor are E_INVALID_ARG.";
    const HELP_MERGE_BASE_MAX_BYTES: &str = "The most bytes of the first page's files, as JSON \
        (the first file comes all the same, its hunks cut to fit)";
    const ABOUT_GC: &str = "Remove the store's leftovers: temp files past a day, a crashed \
        create's staging, derived values of older versions, what an upgrade left. Never an \
        object or a changeset";
    const ABOUT_REPAIR: &str = "Rebuild what the journal can rebuild, quarantine damaged objects, \
        drop damaged cache entries, then verify; the journal itself is never cut";
    const ABOUT_UPGRADE: &str = "Move the store to the latest format this build writes. \
        Irreversible: older releases do not open it afterwards";
    const ABOUT_FETCH: &str =
        "Fetch a git remote into the store's mirror, and its followed branch into the store";
    const LONG_ABOUT_FETCH: &str = "Fetch a git remote into the store's mirror, and its followed \
        branch into the store.\n\
        \n\
        Git 2.39 or later fetches the remote's branches and tags into the store's mirror; the \
        followed branch's commits become changesets, with no ref moved: main never moves. Run \
        again with nothing new on the remote, it imports nothing. It needs no identity.";
    const HELP_SYNC_MAX_ATTEMPTS: &str =
        "How many times to fetch and land again when the remote or main moved meanwhile: 1 to 32";
    const LONG_ABOUT_MCP: &str = "Serve the store's operations to an agent as an MCP server on \
        stdin and stdout.\n\
        \n\
        One tool per operation (repo_info, resolve_rev, read_file, read_tree, show, log, \
        ancestry, path_history, diff, merge_base, op_log, ref_list, ref_set, ref_delete, \
        ref_log, ref_txn, undo, commit, land, revert, land_check, land_group, check_list, \
        check_lint, check_plan, rebase, blob_put, blob_has, verify, the maintenance's gc, repair \
        and upgrade, the git remotes' remote_list, fetch, push, sync and sync_status, the \
        landing queue's queue_enqueue, queue_status, queue_withdraw and queue_wait, and the \
        workspaces' ws_create, ws_status, ws_diff, ws_commit, ws_rebase, ws_resolve, ws_land, \
        ws_materialize, ws_discard, ws_snapshot, ws_list, ws_info, check_run, check_log and \
        check_runs), each taking the operation's request as its arguments and returning the \
        envelope the other commands print. The store and the identity are the server's, --repo \
        and --as or their variables, never a call's. Speaks MCP 2026-07-28, and 2025-11-25 and \
        2025-06-18 to clients that open with initialize. Prints no envelope: stdout carries the \
        protocol until stdin ends, and a command line it refuses has its envelope on stderr. The \
        derive command has no tool: it only fills ahead of time a cache that each read fills \
        itself, so it changes no result an agent reads; nor have clone and remote add|remove, so \
        that an agent cannot point the store at a URL of its choosing; nor has auth, whose login \
        file is the user's, not the store's; nor has update, which replaces the program the \
        server runs from.";
    const LONG_ABOUT_DERIVE: &str = "Derive the eager derived values of new changesets, ahead of \
        any reader.\n\
        \n\
        Once, it derives the values of the changesets the journal records in up to 1,000 frames, \
        from its first frame or after --after N, and gives the last frame it read as next: run \
        it with --after next to go on. With --follow it runs until it is killed: from the \
        journal's end (from its first frame with --from-start, or after --after N) it derives \
        the changesets as they are recorded, looking again every --interval-ms once it has \
        caught up, and prints one envelope a line for each run that derived something, and \
        nothing for a run that derived nothing, so a follower that has caught up prints nothing. \
        A run that fails ends it with that run's envelope and exit code. Commits derive nothing.";
    const HELP_DERIVE_AFTER: &str = "Go on after journal frame N, a previous run's next (default: \
        the first frame; with --follow, the journal's end). A frame past the journal's last is \
        E_INVALID_ARG";
    const HELP_DERIVE_INTERVAL_MS: &str =
        "With --follow: how many milliseconds to wait before looking again, once caught up";
    const ABOUT_AUTH: &str = "Keep, list or remove your logins, or hand one to git: a token per \
        host, in one file of your own";
    const ABOUT_UPDATE: &str = "Replace this program, swarmops and so, with the latest release, or \
        set automatic update. Touches no store and never runs upgrade";
    const HELP_UPDATE_AUTO: &str =
        "Turn this install's automatic update on or off, in its receipt. Reaches no network";
    const HELP_UPDATE_STATUS: &str =
        "Say whether this install updates itself, and what decided so. Reaches no network";
    const HELP_UPDATE_BACKGROUND: &str = "Do what automatic update does: install the latest \
        release only if it is marked for the installed line, and leave a note of what was done";

    const SUBCOMMANDS: [&str; 40] = [
        "init",
        "info",
        "whoami",
        "schema",
        "commit",
        "land",
        "land-check",
        "land-group",
        "queue",
        "rebase",
        "revert",
        "blob",
        "ws",
        "check",
        "resolve",
        "cat",
        "ls",
        "show",
        "log",
        "ancestry",
        "history",
        "diff",
        "merge-base",
        "ref",
        "op",
        "verify",
        "gc",
        "repair",
        "upgrade",
        "git",
        "clone",
        "remote",
        "fetch",
        "push",
        "sync",
        "mcp",
        "serve",
        "derive",
        "auth",
        "update",
    ];

    fn init_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Init {
            dir: __clap_support::required(matches, "dir")?,
            name: matches.remove_one("name"),
            format: matches.remove_one("format"),
        })
    }

    fn init_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Init { dir, name, format } = command else {
            return Ok(());
        };
        if matches.contains_id("dir") {
            *dir = __clap_support::required(matches, "dir")?;
        }
        if matches.contains_id("name") {
            *name = matches.remove_one("name");
        }
        if matches.contains_id("format") {
            *format = matches.remove_one("format");
        }
        Ok(())
    }

    fn init_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("init");
        let members = ["dir", "name", "format"];
        let group = ::clap::ArgGroup::new("Init").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The directory to create the store in");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The repository's name, at most 255 bytes (default: the directory's name)")
            .long("name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("format")
            .value_name("FORMAT")
            .value_parser(clap::value_parser!(u32).range(1..=3))
            .action(::clap::ArgAction::Set)
            .help(HELP_INIT_FORMAT)
            .long("format")
            .value_name("N");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Create a store in DIR, and describe it")
            .long_about(None)
    }

    fn info_command() -> ::clap::Command {
        ::clap::Command::new("info")
            .about("Describe the store")
            .long_about(None)
    }

    fn whoami_command() -> ::clap::Command {
        ::clap::Command::new("whoami")
            .about("Show the identity this caller's changes carry")
            .long_about(LONG_ABOUT_WHOAMI)
    }

    fn schema_from(matches: &mut ::clap::ArgMatches) -> Command {
        Command::Schema {
            name: matches.remove_one("name"),
        }
    }

    fn schema_update(command: &mut Command, matches: &mut ::clap::ArgMatches) {
        let Command::Schema { name } = command else {
            return;
        };
        if matches.contains_id("name") {
            *name = matches.remove_one("name");
        }
    }

    fn schema_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("schema");
        let members = ["name"];
        let group = ::clap::ArgGroup::new("Schema").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("One type's name, such as CommitReq")
            .value_name("TYPE");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Print the JSON Schema of every request and response type, or of TYPE's")
            .long_about(None)
    }

    fn commit_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Commit {
            message: __clap_support::required(matches, "message")?,
            changes: __clap_support::required(matches, "changes")?,
            parent: matches.remove_one("parent"),
            allow_empty: __clap_support::required(matches, "allow_empty")?,
            advance: matches.remove_one("advance"),
            key: matches.remove_one("key"),
        })
    }

    fn commit_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Commit {
            message,
            changes,
            parent,
            allow_empty,
            advance,
            key,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("message") {
            *message = __clap_support::required(matches, "message")?;
        }
        if matches.contains_id("changes") {
            *changes = __clap_support::required(matches, "changes")?;
        }
        if matches.contains_id("parent") {
            *parent = matches.remove_one("parent");
        }
        if matches.contains_id("allow_empty") {
            *allow_empty = __clap_support::required(matches, "allow_empty")?;
        }
        if matches.contains_id("advance") {
            *advance = matches.remove_one("advance");
        }
        if matches.contains_id("key") {
            *key = matches.remove_one("key");
        }
        Ok(())
    }

    fn commit_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("commit");
        let members = [
            "message",
            "changes",
            "parent",
            "allow_empty",
            "advance",
            "key",
        ];
        let group = ::clap::ArgGroup::new("Commit").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The commit message")
            .short('m')
            .long("message");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("changes")
            .value_name("CHANGES")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("A JSON file holding an array of changes, or - for stdin: at most 64 MiB")
            .long("changes")
            .value_name("FILE");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("parent")
            .value_name("PARENT")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset to commit on top of (default: main's head, if main exists)")
            .long("parent")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("allow_empty")
            .value_name("ALLOW_EMPTY")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Record the changeset even if it changes nothing")
            .long("allow-empty");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("advance")
            .value_name("ADVANCE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("advance")
            .value_name("REF")
            .help(ADVANCE_HELP)
            .long_help(ADVANCE_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("key")
            .value_name("UUID")
            .help(KEY_HELP)
            .long_help(KEY_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_COMMIT).long_about(None)
    }

    fn default_land_max_attempts() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&DEFAULT_MAX_ATTEMPTS))
    }

    fn default_land_max_conflict_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_MAX_CONFLICT_BYTES))
    }

    fn land_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Land {
            head: __clap_support::required(matches, "head")?,
            base: matches.remove_one("base"),
            target: __clap_support::required(matches, "target")?,
            message: matches.remove_one("message"),
            key: matches.remove_one("key"),
            max_attempts: __clap_support::required(matches, "max_attempts")?,
            max_conflict_bytes: __clap_support::required(matches, "max_conflict_bytes")?,
            resolve: matches.remove_one("resolve"),
            expect_target: matches.remove_one("expect_target"),
            changes: matches.remove_one("changes"),
            dry_run: __clap_support::required(matches, "dry_run")?,
        })
    }

    fn land_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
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
            return Ok(());
        };
        if matches.contains_id("head") {
            *head = __clap_support::required(matches, "head")?;
        }
        if matches.contains_id("base") {
            *base = matches.remove_one("base");
        }
        if matches.contains_id("target") {
            *target = __clap_support::required(matches, "target")?;
        }
        if matches.contains_id("message") {
            *message = matches.remove_one("message");
        }
        if matches.contains_id("key") {
            *key = matches.remove_one("key");
        }
        if matches.contains_id("max_attempts") {
            *max_attempts = __clap_support::required(matches, "max_attempts")?;
        }
        if matches.contains_id("max_conflict_bytes") {
            *max_conflict_bytes = __clap_support::required(matches, "max_conflict_bytes")?;
        }
        if matches.contains_id("resolve") {
            *resolve = matches.remove_one("resolve");
        }
        if matches.contains_id("expect_target") {
            *expect_target = matches.remove_one("expect_target");
        }
        if matches.contains_id("changes") {
            *changes = matches.remove_one("changes");
        }
        if matches.contains_id("dry_run") {
            *dry_run = __clap_support::required(matches, "dry_run")?;
        }
        Ok(())
    }

    fn land_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("land");
        let members = [
            "head",
            "base",
            "target",
            "message",
            "key",
            "max_attempts",
            "max_conflict_bytes",
            "resolve",
            "expect_target",
            "changes",
            "dry_run",
        ];
        let group = ::clap::ArgGroup::new("Land").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("head")
            .value_name("HEAD")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset to land: the change's head, such as the changeset a commit made")
            .value_name("HEAD");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("base")
            .value_name("BASE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_LAND_BASE)
            .long("base")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("target")
            .value_name("REF")
            .default_value("main")
            .help(TARGET_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The new changeset's message (default: HEAD's)")
            .short('m')
            .long("message")
            .value_name("MSG");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("key")
            .value_name("KEY")
            .help(LAND_KEY_HELP)
            .long_help(LAND_KEY_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_attempts")
            .value_name("MAX_ATTEMPTS")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help("How many times to try to publish before E_CAS_RETRY_EXHAUSTED: 1 to 32")
            .long("max-attempts")
            .value_name("N")
            .default_value(default_land_max_attempts());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_conflict_bytes")
            .value_name("MAX_CONFLICT_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_LAND_MAX_CONFLICT_BYTES)
            .long("max-conflict-bytes")
            .value_name("N")
            .default_value(default_land_max_conflict_bytes());
        let command = __clap_support::arg(command, arg, update);
        land_command_2(command, update)
    }

    fn land_command_2(command: ::clap::Command, update: bool) -> ::clap::Command {
        let arg = ::clap::Arg::new("resolve")
            .value_name("RESOLVE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("resolve")
            .value_name("FILE")
            .help(RESOLVE_HELP)
            .long_help(RESOLVE_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("expect_target")
            .value_name("EXPECT_TARGET")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("expect-target")
            .value_name("ID")
            .help(EXPECT_TARGET_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("changes")
            .value_name("CHANGES")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_LAND_CHANGES)
            .long("changes")
            .value_name("FILE");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("dry_run")
            .value_name("DRY_RUN")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_LAND_DRY_RUN)
            .long("dry-run")
            .conflicts_with_all(["changes", "resolve", "expect_target"]);
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Merge a change three-way onto a ref and publish it there as one new changeset")
            .long_about(LONG_ABOUT_LAND)
    }

    fn default_land_check_max_conflict_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_MAX_CONFLICT_BYTES))
    }

    fn land_check_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::LandCheck {
            heads: __clap_support::many(matches, "heads"),
            onto: __clap_support::required(matches, "onto")?,
            max_conflict_bytes: __clap_support::required(matches, "max_conflict_bytes")?,
        })
    }

    fn land_check_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::LandCheck {
            heads,
            onto,
            max_conflict_bytes,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("heads") {
            *heads = __clap_support::many(matches, "heads");
        }
        if matches.contains_id("onto") {
            *onto = __clap_support::required(matches, "onto")?;
        }
        if matches.contains_id("max_conflict_bytes") {
            *max_conflict_bytes = __clap_support::required(matches, "max_conflict_bytes")?;
        }
        Ok(())
    }

    fn land_check_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("land-check");
        let members = ["heads", "onto", "max_conflict_bytes"];
        let group = ::clap::ArgGroup::new("LandCheck")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("heads")
            .value_name("HEADS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("The changes' heads, in the order they would land: 1 to 32")
            .value_name("HEAD")
            .required(true)
            .num_args(1..);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("onto")
            .value_name("ONTO")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref they would land on: main or a release ref (release/NAME)")
            .long("onto")
            .value_name("REF")
            .default_value("main");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_conflict_bytes")
            .value_name("MAX_CONFLICT_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_LAND_CHECK_MAX_CONFLICT_BYTES)
            .long("max-conflict-bytes")
            .value_name("N")
            .default_value(default_land_check_max_conflict_bytes());
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Say what landing changes in order onto a ref would come to, writing nothing")
            .long_about(LONG_ABOUT_LAND_CHECK)
    }

    fn default_land_group_max_attempts() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&DEFAULT_MAX_ATTEMPTS))
    }

    fn default_land_group_max_conflict_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_MAX_CONFLICT_BYTES))
    }

    fn land_group_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::LandGroup {
            heads: __clap_support::many(matches, "heads"),
            onto: __clap_support::required(matches, "onto")?,
            max_attempts: __clap_support::required(matches, "max_attempts")?,
            max_conflict_bytes: __clap_support::required(matches, "max_conflict_bytes")?,
        })
    }

    fn land_group_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::LandGroup {
            heads,
            onto,
            max_attempts,
            max_conflict_bytes,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("heads") {
            *heads = __clap_support::many(matches, "heads");
        }
        if matches.contains_id("onto") {
            *onto = __clap_support::required(matches, "onto")?;
        }
        if matches.contains_id("max_attempts") {
            *max_attempts = __clap_support::required(matches, "max_attempts")?;
        }
        if matches.contains_id("max_conflict_bytes") {
            *max_conflict_bytes = __clap_support::required(matches, "max_conflict_bytes")?;
        }
        Ok(())
    }

    fn land_group_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("land-group");
        let members = ["heads", "onto", "max_attempts", "max_conflict_bytes"];
        let group = ::clap::ArgGroup::new("LandGroup")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("heads")
            .value_name("HEADS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("The changes' heads, in the order they land: 1 to 32")
            .value_name("HEAD")
            .required(true)
            .num_args(1..);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("onto")
            .value_name("ONTO")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref they land on: main or a release ref (release/NAME)")
            .long("onto")
            .value_name("REF")
            .default_value("main");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_attempts")
            .value_name("MAX_ATTEMPTS")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help("How many times to plan and publish before E_CAS_RETRY_EXHAUSTED: 1 to 32")
            .long("max-attempts")
            .value_name("N")
            .default_value(default_land_group_max_attempts());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_conflict_bytes")
            .value_name("MAX_CONFLICT_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_LAND_GROUP_MAX_CONFLICT_BYTES)
            .long("max-conflict-bytes")
            .value_name("N")
            .default_value(default_land_group_max_conflict_bytes());
        let command = __clap_support::arg(command, arg, update);
        command
            .about(ABOUT_LAND_GROUP)
            .long_about(LONG_ABOUT_LAND_GROUP)
    }

    fn queue_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("queue")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<QueueCommand>(command, update);
        let command = command
            .about("Queue changes to land on a ref once a check of them passes")
            .long_about(LONG_ABOUT_QUEUE);
        __clap_support::relaxed(command, update)
    }

    fn default_rebase_max_conflict_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_MAX_CONFLICT_BYTES))
    }

    fn rebase_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Rebase {
            head: __clap_support::required(matches, "head")?,
            base: matches.remove_one("base"),
            onto: __clap_support::required(matches, "onto")?,
            message: matches.remove_one("message"),
            key: matches.remove_one("key"),
            max_conflict_bytes: __clap_support::required(matches, "max_conflict_bytes")?,
            resolve: matches.remove_one("resolve"),
        })
    }

    fn rebase_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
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
            return Ok(());
        };
        if matches.contains_id("head") {
            *head = __clap_support::required(matches, "head")?;
        }
        if matches.contains_id("base") {
            *base = matches.remove_one("base");
        }
        if matches.contains_id("onto") {
            *onto = __clap_support::required(matches, "onto")?;
        }
        if matches.contains_id("message") {
            *message = matches.remove_one("message");
        }
        if matches.contains_id("key") {
            *key = matches.remove_one("key");
        }
        if matches.contains_id("max_conflict_bytes") {
            *max_conflict_bytes = __clap_support::required(matches, "max_conflict_bytes")?;
        }
        if matches.contains_id("resolve") {
            *resolve = matches.remove_one("resolve");
        }
        Ok(())
    }

    fn rebase_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("rebase");
        let members = [
            "head",
            "base",
            "onto",
            "message",
            "key",
            "max_conflict_bytes",
            "resolve",
        ];
        let group = ::clap::ArgGroup::new("Rebase").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("head")
            .value_name("HEAD")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset to rebase: the change's head")
            .value_name("HEAD");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("base")
            .value_name("BASE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_REBASE_BASE)
            .long("base")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("onto")
            .value_name("ONTO")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("onto")
            .value_name("REF")
            .default_value("main")
            .help(ONTO_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The new changeset's message (default: HEAD's)")
            .short('m')
            .long("message")
            .value_name("MSG");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("key")
            .value_name("UUID")
            .help(REBASE_KEY_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_conflict_bytes")
            .value_name("MAX_CONFLICT_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("The most bytes of hunk text an E_CONFLICT report carries, as land's")
            .long("max-conflict-bytes")
            .value_name("N")
            .default_value(default_rebase_max_conflict_bytes());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("resolve")
            .value_name("RESOLVE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("resolve")
            .value_name("FILE")
            .help(RESOLVE_HELP)
            .long_help(RESOLVE_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_REBASE).long_about(LONG_ABOUT_REBASE)
    }

    fn revert_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Revert {
            changeset: __clap_support::required(matches, "changeset")?,
            reason: __clap_support::required(matches, "reason")?,
            since: matches.remove_one("since"),
            onto: __clap_support::required(matches, "onto")?,
            key: matches.remove_one("key"),
            message: matches.remove_one("message"),
            expect_target: matches.remove_one("expect_target"),
        })
    }

    fn revert_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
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
            return Ok(());
        };
        if matches.contains_id("changeset") {
            *changeset = __clap_support::required(matches, "changeset")?;
        }
        if matches.contains_id("reason") {
            *reason = __clap_support::required(matches, "reason")?;
        }
        if matches.contains_id("since") {
            *since = matches.remove_one("since");
        }
        if matches.contains_id("onto") {
            *onto = __clap_support::required(matches, "onto")?;
        }
        if matches.contains_id("key") {
            *key = matches.remove_one("key");
        }
        if matches.contains_id("message") {
            *message = matches.remove_one("message");
        }
        if matches.contains_id("expect_target") {
            *expect_target = matches.remove_one("expect_target");
        }
        Ok(())
    }

    fn revert_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("revert");
        let members = [
            "changeset",
            "reason",
            "since",
            "onto",
            "key",
            "message",
            "expect_target",
        ];
        let group = ::clap::ArgGroup::new("Revert").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("changeset")
            .value_name("CHANGESET")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset to take back, the range's last: on the ref's first-parent chain")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("reason")
            .value_name("REASON")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Why, 1 to 4,096 bytes: recorded, and the default message's body")
            .long("reason")
            .value_name("TEXT");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("since")
            .value_name("SINCE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_REVERT_SINCE)
            .long("since")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("onto")
            .value_name("ONTO")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref to land the revert on: main or a release ref (release/NAME)")
            .long("onto")
            .value_name("REF")
            .default_value("main");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("key")
            .value_name("KEY")
            .help(LAND_KEY_HELP)
            .long_help(LAND_KEY_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_REVERT_MESSAGE)
            .short('m')
            .long("message")
            .value_name("MSG");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("expect_target")
            .value_name("EXPECT_TARGET")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("expect-target")
            .value_name("ID")
            .help(EXPECT_TARGET_HELP);
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Take back a changeset, or a range of a ref's history, by landing its inverse")
            .long_about(LONG_ABOUT_REVERT)
    }

    fn blob_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("blob")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<BlobCommand>(command, update);
        let command = command.about(ABOUT_BLOB).long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn ws_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("ws")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<WsCommand>(command, update);
        let command = command.about(ABOUT_WS).long_about(LONG_ABOUT_WS);
        __clap_support::relaxed(command, update)
    }

    fn check_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("check")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<CheckCommand>(command, update);
        let command = command.about(ABOUT_CHECK).long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn resolve_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Resolve {
            rev: __clap_support::required(matches, "rev")?,
        })
    }

    fn resolve_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Resolve { rev } = command else {
            return Ok(());
        };
        if matches.contains_id("rev") {
            *rev = __clap_support::required(matches, "rev")?;
        }
        Ok(())
    }

    fn resolve_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("resolve");
        let members = ["rev"];
        let group = ::clap::ArgGroup::new("Resolve")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_RESOLVE_REV);
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Name the changeset REV names, and whether REV is a ref's name")
            .long_about(None)
    }

    fn default_cat_offset() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&0))
    }

    fn default_cat_max_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_MAX_BYTES))
    }

    fn cat_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Cat {
            target: __clap_support::required(matches, "target")?,
            offset: __clap_support::required(matches, "offset")?,
            lines: matches.remove_one("lines"),
            max_bytes: __clap_support::required(matches, "max_bytes")?,
        })
    }

    fn cat_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Cat {
            target,
            offset,
            lines,
            max_bytes,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("target") {
            *target = __clap_support::required(matches, "target")?;
        }
        if matches.contains_id("offset") {
            *offset = __clap_support::required(matches, "offset")?;
        }
        if matches.contains_id("lines") {
            *lines = matches.remove_one("lines");
        }
        if matches.contains_id("max_bytes") {
            *max_bytes = __clap_support::required(matches, "max_bytes")?;
        }
        Ok(())
    }

    fn cat_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("cat");
        let members = ["target", "offset", "lines", "max_bytes"];
        let group = ::clap::ArgGroup::new("Cat").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The revision and the file's path, split at the first ':'")
            .value_name("REV:PATH");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("offset")
            .value_name("OFFSET")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_CAT_OFFSET)
            .long("offset")
            .value_name("N")
            .default_value(default_cat_offset())
            .conflicts_with("lines");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("lines")
            .value_name("LINES")
            .value_parser(line_range)
            .action(::clap::ArgAction::Set)
            .help("Print lines A to B only, numbered from 1, both included, such as 10-20")
            .long("lines")
            .value_name("A-B");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_bytes")
            .value_name("MAX_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("The most content bytes to print")
            .long("max-bytes")
            .value_name("N")
            .default_value(default_cat_max_bytes());
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Print one file at a revision, or part of it: from a byte, or a range of lines")
            .long_about(None)
    }

    fn default_ls_depth() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&1))
    }

    fn default_ls_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_READ_TREE_LIMIT))
    }

    fn ls_from(matches: &mut ::clap::ArgMatches) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Ls {
            target: __clap_support::required(matches, "target")?,
            depth: __clap_support::required(matches, "depth")?,
            limit: __clap_support::required(matches, "limit")?,
            cursor: matches.remove_one("cursor"),
        })
    }

    fn ls_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Ls {
            target,
            depth,
            limit,
            cursor,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("target") {
            *target = __clap_support::required(matches, "target")?;
        }
        if matches.contains_id("depth") {
            *depth = __clap_support::required(matches, "depth")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("cursor") {
            *cursor = matches.remove_one("cursor");
        }
        Ok(())
    }

    fn ls_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("ls");
        let members = ["target", "depth", "limit", "cursor"];
        let group = ::clap::ArgGroup::new("Ls").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The revision, and the directory's path after the first ':'")
            .value_name("REV[:PATH]");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("depth")
            .value_name("DEPTH")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help(HELP_LS_DEPTH)
            .long("depth")
            .value_name("N")
            .default_value(default_ls_depth());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most entries to list")
            .long("limit")
            .value_name("N")
            .default_value(default_ls_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Resume a listing: the previous page's cursor, exactly as it was returned")
            .long("cursor");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_LS).long_about(None)
    }

    fn default_show_max_changes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_MAX_CHANGES))
    }

    fn show_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Show {
            rev: __clap_support::required(matches, "rev")?,
            max_changes: __clap_support::required(matches, "max_changes")?,
            signed: __clap_support::required(matches, "signed")?,
        })
    }

    fn show_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Show {
            rev,
            max_changes,
            signed,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("rev") {
            *rev = __clap_support::required(matches, "rev")?;
        }
        if matches.contains_id("max_changes") {
            *max_changes = __clap_support::required(matches, "max_changes")?;
        }
        if matches.contains_id("signed") {
            *signed = __clap_support::required(matches, "signed")?;
        }
        Ok(())
    }

    fn show_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("show");
        let members = ["rev", "max_changes", "signed"];
        let group = ::clap::ArgGroup::new("Show").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_changes")
            .value_name("MAX_CHANGES")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most changes to list")
            .long("max-changes")
            .value_name("N")
            .default_value(default_show_max_changes());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("signed")
            .value_name("SIGNED")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_SHOW_SIGNED)
            .long("signed");
        let command = __clap_support::arg(command, arg, update);
        command.about("Show one changeset").long_about(None)
    }

    fn default_log_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_LOG_LIMIT))
    }

    fn log_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Log {
            rev: matches.remove_one("rev"),
            limit: __clap_support::required(matches, "limit")?,
            cursor: matches.remove_one("cursor"),
            paths: __clap_support::many(matches, "paths"),
            signed: __clap_support::required(matches, "signed")?,
        })
    }

    fn log_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Log {
            rev,
            limit,
            cursor,
            paths,
            signed,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("rev") {
            *rev = matches.remove_one("rev");
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("cursor") {
            *cursor = matches.remove_one("cursor");
        }
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        if matches.contains_id("signed") {
            *signed = __clap_support::required(matches, "signed")?;
        }
        Ok(())
    }

    fn log_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("log");
        let members = ["rev", "limit", "cursor", "paths", "signed"];
        let group = ::clap::ArgGroup::new("Log").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Where to start (default: main)");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most changesets to list")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_log_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Resume a log: the previous page's cursor, exactly as it was returned")
            .long("cursor");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help(HELP_LOG_PATHS)
            .long("path")
            .value_name("PATH");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("signed")
            .value_name("SIGNED")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_LOG_SIGNED)
            .long("signed");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("List history along first parents, newest first")
            .long_about(None)
    }

    fn default_ancestry_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_ANCESTRY_LIMIT))
    }

    fn ancestry_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Ancestry {
            from: __clap_support::required(matches, "from")?,
            to: __clap_support::required(matches, "to")?,
            limit: __clap_support::required(matches, "limit")?,
            cursor: matches.remove_one("cursor"),
        })
    }

    fn ancestry_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Ancestry {
            from,
            to,
            limit,
            cursor,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("from") {
            *from = __clap_support::required(matches, "from")?;
        }
        if matches.contains_id("to") {
            *to = __clap_support::required(matches, "to")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("cursor") {
            *cursor = matches.remove_one("cursor");
        }
        Ok(())
    }

    fn ancestry_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("ancestry");
        let members = ["from", "to", "limit", "cursor"];
        let group = ::clap::ArgGroup::new("Ancestry")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("from")
            .value_name("FROM")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The first revision: the ancestor asked about, and the side the list leaves out");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("to")
            .value_name("TO")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The second revision: the side whose changesets the list holds");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most changesets to list, 0 to 1,000: 0 lists none")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_ancestry_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_ANCESTRY_CURSOR)
            .long("cursor");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_ANCESTRY).long_about(None)
    }

    fn default_history_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_PATH_HISTORY_LIMIT))
    }

    fn history_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::History {
            target: __clap_support::required(matches, "target")?,
            limit: __clap_support::required(matches, "limit")?,
            cursor: matches.remove_one("cursor"),
        })
    }

    fn history_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::History {
            target,
            limit,
            cursor,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("target") {
            *target = __clap_support::required(matches, "target")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("cursor") {
            *cursor = matches.remove_one("cursor");
        }
        Ok(())
    }

    fn history_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("history");
        let members = ["target", "limit", "cursor"];
        let group = ::clap::ArgGroup::new("History")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The revision and the path (a file, or a directory), split at the first ':'")
            .value_name("REV:PATH");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most changesets to list")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_history_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Resume a history: the previous page's cursor, exactly as it was returned")
            .long("cursor");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("List the changesets that changed a path, newest first, along first parents")
            .long_about(None)
    }

    fn diff_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("diff");
        let command = __clap_support::args::<DiffArgs>(command, update);
        command
            .about("List the files that differ between two revisions, a page at a time")
            .long_about(None)
    }

    fn default_merge_base_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_DIFF_LIMIT))
    }

    fn default_merge_base_max_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_DIFF_MAX_BYTES))
    }

    fn merge_base_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::MergeBase {
            rev: __clap_support::required(matches, "rev")?,
            onto: __clap_support::required(matches, "onto")?,
            limit: __clap_support::required(matches, "limit")?,
            max_bytes: __clap_support::required(matches, "max_bytes")?,
        })
    }

    fn merge_base_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::MergeBase {
            rev,
            onto,
            limit,
            max_bytes,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("rev") {
            *rev = __clap_support::required(matches, "rev")?;
        }
        if matches.contains_id("onto") {
            *onto = __clap_support::required(matches, "onto")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("max_bytes") {
            *max_bytes = __clap_support::required(matches, "max_bytes")?;
        }
        Ok(())
    }

    fn merge_base_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("merge-base");
        let members = ["rev", "onto", "limit", "max_bytes"];
        let group = ::clap::ArgGroup::new("MergeBase")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The change's side: the revision whose changes the diff lists");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("onto")
            .value_name("ONTO")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The side it would land on, such as main");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most files of the first page")
            .long("limit")
            .value_name("N")
            .default_value(default_merge_base_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_bytes")
            .value_name("MAX_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_MERGE_BASE_MAX_BYTES)
            .long("max-bytes")
            .value_name("N")
            .default_value(default_merge_base_max_bytes());
        let command = __clap_support::arg(command, arg, update);
        command
            .about(ABOUT_MERGE_BASE)
            .long_about(LONG_ABOUT_MERGE_BASE)
    }

    fn ref_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("ref")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<RefCommand>(command, update);
        let command = command
            .about("List refs, or move one by compare-and-swap")
            .long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn op_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("op")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<OpCommand>(command, update);
        let command = command
            .about("List the store's operations, or undo one")
            .long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn verify_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Verify {
            deep: __clap_support::required(matches, "deep")?,
            max_findings: matches.remove_one("max_findings"),
        })
    }

    fn verify_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Verify { deep, max_findings } = command else {
            return Ok(());
        };
        if matches.contains_id("deep") {
            *deep = __clap_support::required(matches, "deep")?;
        }
        if matches.contains_id("max_findings") {
            *max_findings = matches.remove_one("max_findings");
        }
        Ok(())
    }

    fn verify_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("verify");
        let members = ["deep", "max_findings"];
        let group = ::clap::ArgGroup::new("Verify").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("deep")
            .value_name("DEEP")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Re-hash every object, and check the derived values against the objects, too")
            .long("deep");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_findings")
            .value_name("MAX_FINDINGS")
            .value_parser(clap::value_parser!(u32).range(1..=1000))
            .action(::clap::ArgAction::Set)
            .help("List at most N problems, 1 to 1,000 (default: 1,000); found counts them all")
            .long("max-findings")
            .value_name("N");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Check the store's consistency")
            .long_about(None)
    }

    fn gc_from(matches: &mut ::clap::ArgMatches) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Gc {
            dry_run: __clap_support::required(matches, "dry_run")?,
        })
    }

    fn gc_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Gc { dry_run } = command else {
            return Ok(());
        };
        if matches.contains_id("dry_run") {
            *dry_run = __clap_support::required(matches, "dry_run")?;
        }
        Ok(())
    }

    fn gc_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("gc");
        let group = ::clap::ArgGroup::new("Gc").multiple(true).args(["dry_run"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("dry_run")
            .value_name("DRY_RUN")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("List what it would remove, and remove nothing")
            .long("dry-run");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_GC).long_about(None)
    }

    fn repair_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Repair {
            dry_run: __clap_support::required(matches, "dry_run")?,
        })
    }

    fn repair_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Repair { dry_run } = command else {
            return Ok(());
        };
        if matches.contains_id("dry_run") {
            *dry_run = __clap_support::required(matches, "dry_run")?;
        }
        Ok(())
    }

    fn repair_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("repair");
        let members = ["dry_run"];
        let group = ::clap::ArgGroup::new("Repair").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("dry_run")
            .value_name("DRY_RUN")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("List what it would do, and write nothing")
            .long("dry-run");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_REPAIR).long_about(None)
    }

    fn upgrade_command() -> ::clap::Command {
        ::clap::Command::new("upgrade")
            .about(ABOUT_UPGRADE)
            .long_about(None)
    }

    fn git_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("git")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<GitCommand>(command, update);
        let command = command
            .about("Bring history in from git, or send it back")
            .long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn clone_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Clone {
            url: __clap_support::required(matches, "url")?,
            into: __clap_support::required(matches, "into")?,
            name: matches.remove_one("name"),
            branch: matches.remove_one("branch"),
            remote: __clap_support::required(matches, "remote")?,
            token_env: matches.remove_one("token_env"),
            lossy: __clap_support::many(matches, "lossy"),
        })
    }

    fn clone_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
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
            return Ok(());
        };
        if matches.contains_id("url") {
            *url = __clap_support::required(matches, "url")?;
        }
        if matches.contains_id("into") {
            *into = __clap_support::required(matches, "into")?;
        }
        if matches.contains_id("name") {
            *name = matches.remove_one("name");
        }
        if matches.contains_id("branch") {
            *branch = matches.remove_one("branch");
        }
        if matches.contains_id("remote") {
            *remote = __clap_support::required(matches, "remote")?;
        }
        if matches.contains_id("token_env") {
            *token_env = matches.remove_one("token_env");
        }
        if matches.contains_id("lossy") {
            *lossy = __clap_support::many(matches, "lossy");
        }
        Ok(())
    }

    fn clone_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("clone");
        let members = [
            "url",
            "into",
            "name",
            "branch",
            "remote",
            "token_env",
            "lossy",
        ];
        let group = ::clap::ArgGroup::new("Clone").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("url")
            .value_name("URL")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote's URL");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("into")
            .value_name("INTO")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The directory to make the store in: absent or empty")
            .long("into")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The repository's name (default: the URL's last path component, without .git)")
            .long("name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("branch")
            .value_name("BRANCH")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote branch main follows (default: the remote's default branch)")
            .long("branch");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("remote")
            .value_name("REMOTE")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The name to record the remote under")
            .long("remote")
            .value_name("NAME")
            .default_value(DEFAULT_REMOTE);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("token_env")
            .value_name("TOKEN_ENV")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The environment variable that holds a token for the remote, by its name")
            .long("token-env")
            .value_name("VAR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("lossy")
            .value_name("LOSSY")
            .value_parser(::clap::value_parser!(LossyArg))
            .action(::clap::ArgAction::Append)
            .help("A class of content the import may drop or normalize, as git import's")
            .long("lossy")
            .value_name("CLASS");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Make a store from a git remote")
            .long_about(None)
            .about(CLONE_HELP)
            .long_about(CLONE_LONG_HELP)
    }

    fn remote_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("remote")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<RemoteCommand>(command, update);
        let command = command
            .about("Add, change, remove or list the store's git remotes")
            .long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn fetch_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Fetch {
            remote: __clap_support::required(matches, "remote")?,
        })
    }

    fn fetch_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Fetch { remote } = command else {
            return Ok(());
        };
        if matches.contains_id("remote") {
            *remote = __clap_support::required(matches, "remote")?;
        }
        Ok(())
    }

    fn fetch_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("fetch");
        let members = ["remote"];
        let group = ::clap::ArgGroup::new("Fetch").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("remote")
            .value_name("REMOTE")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote, by its name");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_FETCH).long_about(LONG_ABOUT_FETCH)
    }

    fn push_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Push {
            remote: __clap_support::required(matches, "remote")?,
            target: matches.remove_one("target"),
        })
    }

    fn push_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Push { remote, target } = command else {
            return Ok(());
        };
        if matches.contains_id("remote") {
            *remote = __clap_support::required(matches, "remote")?;
        }
        if matches.contains_id("target") {
            *target = matches.remove_one("target");
        }
        Ok(())
    }

    fn push_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("push");
        let members = ["remote", "target"];
        let group = ::clap::ArgGroup::new("Push").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("remote")
            .value_name("REMOTE")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote, by its name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .value_name("REF[:BRANCH]")
            .help(PUSH_TARGET_HELP);
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Send a store ref to a git remote's branch by compare-and-swap, never by force")
            .long_about(None)
            .long_about(PUSH_LONG_HELP)
    }

    fn default_sync_max_attempts() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&DEFAULT_MAX_ATTEMPTS))
    }

    fn sync_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Sync {
            remote: matches.remove_one("remote"),
            no_push: __clap_support::required(matches, "no_push")?,
            max_attempts: __clap_support::required(matches, "max_attempts")?,
            status: __clap_support::optional(matches)?,
        })
    }

    fn sync_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Sync {
            remote,
            no_push,
            max_attempts,
            status,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("remote") {
            *remote = matches.remove_one("remote");
        }
        if matches.contains_id("no_push") {
            *no_push = __clap_support::required(matches, "no_push")?;
        }
        if matches.contains_id("max_attempts") {
            *max_attempts = __clap_support::required(matches, "max_attempts")?;
        }
        __clap_support::refresh(status, matches)?;
        Ok(())
    }

    fn sync_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("sync");
        let members = ["remote", "no_push", "max_attempts"];
        let group = ::clap::ArgGroup::new("Sync").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("remote")
            .value_name("REMOTE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote, by its name")
            .required(true);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("no_push")
            .value_name("NO_PUSH")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Land onto the remote's head and move main, but push nothing")
            .long("no-push");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_attempts")
            .value_name("MAX_ATTEMPTS")
            .required(false)
            .value_parser(clap::value_parser!(u32).range(1..=32))
            .action(::clap::ArgAction::Set)
            .help(HELP_SYNC_MAX_ATTEMPTS)
            .long("max-attempts")
            .value_name("N")
            .default_value(default_sync_max_attempts());
        let command = __clap_support::arg(command, arg, update);
        let command = <SyncCommand as ::clap::Subcommand>::augment_subcommands(command);
        let command = __clap_support::relaxed(command, update);
        command
            .about("Land main's unpublished changes onto a git remote's head, and push them")
            .long_about(None)
            .long_about(SYNC_LONG_HELP)
            .args_conflicts_with_subcommands(true)
            .subcommand_negates_reqs(true)
    }

    fn mcp_command() -> ::clap::Command {
        ::clap::Command::new("mcp")
            .about("Serve the store's operations to an agent as an MCP server on stdin and stdout")
            .long_about(LONG_ABOUT_MCP)
    }

    fn serve_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("serve");
        let command = __clap_support::args::<ServeArgs>(command, update);
        command.about(SERVE_HELP).long_about(SERVE_LONG_HELP)
    }

    fn default_derive_interval_ms() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&500))
    }

    fn derive_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Derive {
            after: matches.remove_one("after"),
            follow: __clap_support::required(matches, "follow")?,
            interval_ms: __clap_support::required(matches, "interval_ms")?,
            from_start: __clap_support::required(matches, "from_start")?,
        })
    }

    fn derive_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Derive {
            after,
            follow,
            interval_ms,
            from_start,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("after") {
            *after = matches.remove_one("after");
        }
        if matches.contains_id("follow") {
            *follow = __clap_support::required(matches, "follow")?;
        }
        if matches.contains_id("interval_ms") {
            *interval_ms = __clap_support::required(matches, "interval_ms")?;
        }
        if matches.contains_id("from_start") {
            *from_start = __clap_support::required(matches, "from_start")?;
        }
        Ok(())
    }

    fn derive_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("derive");
        let members = ["after", "follow", "interval_ms", "from_start"];
        let group = ::clap::ArgGroup::new("Derive").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("after")
            .value_name("AFTER")
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_DERIVE_AFTER)
            .long("after")
            .value_name("N")
            .conflicts_with("from_start");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("follow")
            .value_name("FOLLOW")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Keep deriving what the journal records, until killed")
            .long("follow");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("interval_ms")
            .value_name("INTERVAL_MS")
            .required(false)
            .value_parser(clap::value_parser!(u64).range(1..))
            .action(::clap::ArgAction::Set)
            .help(HELP_DERIVE_INTERVAL_MS)
            .long("interval-ms")
            .value_name("N")
            .default_value(default_derive_interval_ms())
            .requires("follow");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("from_start")
            .value_name("FROM_START")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("With --follow: start from the journal's first frame, not its end")
            .long("from-start")
            .requires("follow");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Derive the eager derived values of new changesets, ahead of any reader")
            .long_about(LONG_ABOUT_DERIVE)
    }

    fn auth_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("auth")
            .subcommand_required(true)
            .arg_required_else_help(true);
        let command = __clap_support::subcommands::<AuthCommand>(command, update);
        let command = command.about(ABOUT_AUTH).long_about(None);
        __clap_support::relaxed(command, update)
    }

    fn update_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<Command, ::clap::Error> {
        Ok(Command::Update {
            check: __clap_support::required(matches, "check")?,
            auto: matches.remove_one("auto"),
            status: __clap_support::required(matches, "status")?,
            background: __clap_support::required(matches, "background")?,
        })
    }

    fn update_update(
        command: &mut Command,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let Command::Update {
            check,
            auto,
            status,
            background,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("check") {
            *check = __clap_support::required(matches, "check")?;
        }
        if matches.contains_id("auto") {
            *auto = matches.remove_one("auto");
        }
        if matches.contains_id("status") {
            *status = __clap_support::required(matches, "status")?;
        }
        if matches.contains_id("background") {
            *background = __clap_support::required(matches, "background")?;
        }
        Ok(())
    }

    fn update_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("update");
        let members = ["check", "auto", "status", "background"];
        let group = ::clap::ArgGroup::new("Update").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("check")
            .value_name("CHECK")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Look for the latest release and say what it is: install nothing")
            .long("check")
            .group("form");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("auto")
            .value_name("AUTO")
            .value_parser(::clap::value_parser!(AutoArg))
            .action(::clap::ArgAction::Set)
            .help(HELP_UPDATE_AUTO)
            .long("auto")
            .value_name("SWITCH")
            .group("form");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("status")
            .value_name("STATUS")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_UPDATE_STATUS)
            .long("status")
            .group("form");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("background")
            .value_name("BACKGROUND")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_UPDATE_BACKGROUND)
            .long("background")
            .group("form");
        let command = __clap_support::arg(command, arg, update);
        command
            .about(ABOUT_UPDATE)
            .long_about(None)
            .long_about(UPDATE_LONG_HELP)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(init_command(update))
            .subcommand(info_command())
            .subcommand(whoami_command())
            .subcommand(schema_command(update))
            .subcommand(commit_command(update))
            .subcommand(land_command(update))
            .subcommand(land_check_command(update))
            .subcommand(land_group_command(update))
            .subcommand(queue_command(update))
            .subcommand(rebase_command(update))
            .subcommand(revert_command(update))
            .subcommand(blob_command(update))
            .subcommand(ws_command(update))
            .subcommand(check_command(update))
            .subcommand(resolve_command(update))
            .subcommand(cat_command(update))
            .subcommand(ls_command(update))
            .subcommand(show_command(update))
            .subcommand(log_command(update))
            .subcommand(ancestry_command(update))
            .subcommand(history_command(update))
            .subcommand(diff_command(update))
            .subcommand(merge_base_command(update))
            .subcommand(ref_command(update))
            .subcommand(op_command(update))
            .subcommand(verify_command(update))
            .subcommand(gc_command(update))
            .subcommand(repair_command(update))
            .subcommand(upgrade_command())
            .subcommand(git_command(update))
            .subcommand(clone_command(update))
            .subcommand(remote_command(update))
            .subcommand(fetch_command(update))
            .subcommand(push_command(update))
            .subcommand(sync_command(update))
            .subcommand(mcp_command())
            .subcommand(serve_command(update))
            .subcommand(derive_command(update))
            .subcommand(auth_command(update))
            .subcommand(update_command(update))
            .about("One operation")
            .long_about(None)
    }

    fn own_name(command: &Command) -> &'static str {
        match command {
            Command::Init { .. } => "init",
            Command::Info => "info",
            Command::Whoami => "whoami",
            Command::Schema { .. } => "schema",
            Command::Commit { .. } => "commit",
            Command::Land { .. } => "land",
            Command::LandCheck { .. } => "land-check",
            Command::LandGroup { .. } => "land-group",
            Command::Queue(_) => "queue",
            Command::Rebase { .. } => "rebase",
            Command::Revert { .. } => "revert",
            Command::Blob(_) => "blob",
            Command::Ws(_) => "ws",
            Command::Check(_) => "check",
            Command::Resolve { .. } => "resolve",
            Command::Cat { .. } => "cat",
            Command::Ls { .. } => "ls",
            Command::Show { .. } => "show",
            Command::Log { .. } => "log",
            Command::Ancestry { .. } => "ancestry",
            Command::History { .. } => "history",
            Command::Diff(_) => "diff",
            Command::MergeBase { .. } => "merge-base",
            Command::Ref(_) => "ref",
            Command::Op(_) => "op",
            Command::Verify { .. } => "verify",
            Command::Gc { .. } => "gc",
            Command::Repair { .. } => "repair",
            Command::Upgrade => "upgrade",
            Command::Git(_) => "git",
            Command::Clone { .. } => "clone",
            Command::Remote(_) => "remote",
            Command::Fetch { .. } => "fetch",
            Command::Push { .. } => "push",
            Command::Sync { .. } => "sync",
            Command::Mcp => "mcp",
            Command::Serve(_) => "serve",
            Command::Derive { .. } => "derive",
            Command::Auth(_) => "auth",
            Command::Update { .. } => "update",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for Command {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "init" => init_from(matches),
                "info" => Ok(Self::Info),
                "whoami" => Ok(Self::Whoami),
                "schema" => Ok(schema_from(matches)),
                "commit" => commit_from(matches),
                "land" => land_from(matches),
                "land-check" => land_check_from(matches),
                "land-group" => land_group_from(matches),
                "queue" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Queue),
                "rebase" => rebase_from(matches),
                "revert" => revert_from(matches),
                "blob" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Blob),
                "ws" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Ws),
                "check" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Check),
                "resolve" => resolve_from(matches),
                "cat" => cat_from(matches),
                "ls" => ls_from(matches),
                "show" => show_from(matches),
                "log" => log_from(matches),
                "ancestry" => ancestry_from(matches),
                "history" => history_from(matches),
                "diff" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Diff),
                "merge-base" => merge_base_from(matches),
                "ref" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Ref),
                "op" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Op),
                "verify" => verify_from(matches),
                "gc" => gc_from(matches),
                "repair" => repair_from(matches),
                "upgrade" => Ok(Self::Upgrade),
                "git" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Git),
                "clone" => clone_from(matches),
                "remote" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Remote),
                "fetch" => fetch_from(matches),
                "push" => push_from(matches),
                "sync" => sync_from(matches),
                "mcp" => Ok(Self::Mcp),
                "serve" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Serve),
                "derive" => derive_from(matches),
                "auth" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Auth),
                "update" => update_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Init { .. } => init_update(self, matches)?,
                Self::Schema { .. } => schema_update(self, matches),
                Self::Commit { .. } => commit_update(self, matches)?,
                Self::Land { .. } => land_update(self, matches)?,
                Self::LandCheck { .. } => land_check_update(self, matches)?,
                Self::LandGroup { .. } => land_group_update(self, matches)?,
                Self::Queue(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Rebase { .. } => rebase_update(self, matches)?,
                Self::Revert { .. } => revert_update(self, matches)?,
                Self::Blob(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Ws(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Check(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Resolve { .. } => resolve_update(self, matches)?,
                Self::Cat { .. } => cat_update(self, matches)?,
                Self::Ls { .. } => ls_update(self, matches)?,
                Self::Show { .. } => show_update(self, matches)?,
                Self::Log { .. } => log_update(self, matches)?,
                Self::Ancestry { .. } => ancestry_update(self, matches)?,
                Self::History { .. } => history_update(self, matches)?,
                Self::Diff(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::MergeBase { .. } => merge_base_update(self, matches)?,
                Self::Ref(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Op(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Verify { .. } => verify_update(self, matches)?,
                Self::Gc { .. } => gc_update(self, matches)?,
                Self::Repair { .. } => repair_update(self, matches)?,
                Self::Git(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Clone { .. } => clone_update(self, matches)?,
                Self::Remote(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Fetch { .. } => fetch_update(self, matches)?,
                Self::Push { .. } => push_update(self, matches)?,
                Self::Sync { .. } => sync_update(self, matches)?,
                Self::Serve(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Derive { .. } => derive_update(self, matches)?,
                Self::Auth(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Update { .. } => update_update(self, matches)?,
                _ => {}
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for Command {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// `update --auto`'s value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoArg {
    /// Automatic update on.
    On,
    /// Automatic update off.
    Off,
}

const _: () = {
    #[automatically_derived]
    impl ::clap::ValueEnum for AutoArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::On, Self::Off]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::On => ("on", "Automatic update on"),
                Self::Off => ("off", "Automatic update off"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// `serve`'s arguments.
#[derive(Debug)]
pub struct ServeArgs {
    /// The directory whose subdirectories are the stores served, each by its name.
    pub root: Option<PathBuf>,
    /// Serve one CGI request: smart HTTP behind a web server.
    pub cgi: bool,
    pub user_family: Option<String>,
    /// Run as a hook git runs inside a push (pre-receive, proc-receive: from the hook files
    /// serve writes) or a fetch (pack-objects: from the setting serve gives git).
    pub hook: Option<HookKind>,
    /// With --hook pack-objects: the pack-objects line git appends.
    pub hook_args: Vec<OsString>,
    /// What a so:// client asks a key line's serve for; refused on serve's own command line.
    pub stdio: bool,
    /// Make serve.git of the store --repo names ready before a client connects, then exit.
    pub prepare: bool,
    /// With --prepare: the git repository an import read, to take the history's objects from.
    pub seed_from: Option<PathBuf>,
    /// With --prepare: how long to wait for serve.git's lock.
    pub prepare_wait: PrepareWait,
}

const _: () = {
    const HELP_HOOK: &str = "Run as a hook git runs inside a push (pre-receive, proc-receive: from \
        the hook files serve writes) or a fetch (pack-objects: from the setting serve gives git)";
    const HELP_STDIO: &str =
        "What a so:// client asks a key line's serve for; refused on serve's own command line";
    const HELP_PREPARE: &str =
        "Make serve.git of the store --repo names ready before a client connects, then exit";
    const HELP_SEED_FROM: &str =
        "With --prepare: the git repository an import read, to take the history's objects from";

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let members = [
            "root",
            "cgi",
            "user_family",
            "hook",
            "hook_args",
            "stdio",
            "prepare",
            "seed_from",
            "prepare_wait",
        ];
        let group = ::clap::ArgGroup::new("ServeArgs")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("root")
            .value_name("ROOT")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("The directory whose subdirectories are the stores served, each by its name")
            .long("root")
            .value_name("DIR")
            .required_unless_present_any(["hook", "prepare"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cgi")
            .value_name("CGI")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Serve one CGI request: smart HTTP behind a web server")
            .long("cgi")
            .conflicts_with_all(["hook", "stdio"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("user_family")
            .value_name("USER_FAMILY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("user-family")
            .value_name("FAMILY")
            .requires("cgi")
            .conflicts_with("agent")
            .help(SERVE_USER_FAMILY_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("hook")
            .value_name("HOOK")
            .value_parser(::clap::value_parser!(HookKind))
            .action(::clap::ArgAction::Set)
            .help(HELP_HOOK)
            .long("hook")
            .value_name("HOOK")
            .conflicts_with("stdio");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("hook_args")
            .value_name("HOOK_ARGS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(OsString))
            .action(::clap::ArgAction::Append)
            .help("With --hook pack-objects: the pack-objects line git appends")
            .value_name("GIT_ARGS")
            .requires("hook")
            .trailing_var_arg(true)
            .allow_hyphen_values(true);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("stdio")
            .value_name("STDIO")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_STDIO)
            .long("stdio");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("prepare")
            .value_name("PREPARE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_PREPARE)
            .long("prepare")
            .conflicts_with_all(["cgi", "hook", "stdio", "agent", "user_family"]);
        let command = __clap_support::arg(command, arg, update);
        augment_2(command, update)
    }

    fn augment_2(command: ::clap::Command, update: bool) -> ::clap::Command {
        let arg = ::clap::Arg::new("seed_from")
            .value_name("SEED_FROM")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help(HELP_SEED_FROM)
            .long("seed-from")
            .value_name("GIT_DIR")
            .requires("prepare");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("prepare_wait")
            .value_name("PREPARE_WAIT")
            .required(false)
            .value_parser(::clap::value_parser!(PrepareWait))
            .action(::clap::ArgAction::Set)
            .help("With --prepare: how long to wait for serve.git's lock")
            .long("prepare-wait")
            .value_name("WAIT")
            .default_value("bounded")
            .requires("prepare");
        let command = __clap_support::arg(command, arg, update);
        command.about("`serve`'s arguments").long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for ServeArgs {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                root: matches.remove_one("root"),
                cgi: __clap_support::required(matches, "cgi")?,
                user_family: matches.remove_one("user_family"),
                hook: matches.remove_one("hook"),
                hook_args: __clap_support::many(matches, "hook_args"),
                stdio: __clap_support::required(matches, "stdio")?,
                prepare: __clap_support::required(matches, "prepare")?,
                seed_from: matches.remove_one("seed_from"),
                prepare_wait: __clap_support::required(matches, "prepare_wait")?,
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("root") {
                self.root = matches.remove_one("root");
            }
            if matches.contains_id("cgi") {
                self.cgi = __clap_support::required(matches, "cgi")?;
            }
            if matches.contains_id("user_family") {
                self.user_family = matches.remove_one("user_family");
            }
            if matches.contains_id("hook") {
                self.hook = matches.remove_one("hook");
            }
            if matches.contains_id("hook_args") {
                self.hook_args = __clap_support::many(matches, "hook_args");
            }
            if matches.contains_id("stdio") {
                self.stdio = __clap_support::required(matches, "stdio")?;
            }
            if matches.contains_id("prepare") {
                self.prepare = __clap_support::required(matches, "prepare")?;
            }
            if matches.contains_id("seed_from") {
                self.seed_from = matches.remove_one("seed_from");
            }
            if matches.contains_id("prepare_wait") {
                self.prepare_wait = __clap_support::required(matches, "prepare_wait")?;
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for ServeArgs {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("ServeArgs"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// How long `serve --prepare` waits for `serve.git`'s lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrepareWait {
    /// Not at all: a held lock is marked for its holder to run again.
    Zero,
    /// As long as a refresh waits, then E_BUSY.
    Bounded,
}

const _: () = {
    const HELP_ZERO: &str = "Not at all: a held lock is marked for its holder to run again";

    #[automatically_derived]
    impl ::clap::ValueEnum for PrepareWait {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Zero, Self::Bounded]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Zero => ("zero", HELP_ZERO),
                Self::Bounded => ("bounded", "As long as a refresh waits, then E_BUSY"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// The hooks `serve --hook` runs as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookKind {
    /// git's `pre-receive`: it refuses the whole push while its objects are quarantined.
    PreReceive,
    /// git's `proc-receive`: it decides each command of a push.
    ProcReceive,
    /// git's pack-objects hook: it answers a fetch's pack from the pack cache.
    PackObjects,
}

const _: () = {
    const HELP_PRE_RECEIVE: &str =
        "git's `pre-receive`: it refuses the whole push while its objects are quarantined";
    const HELP_PROC_RECEIVE: &str = "git's `proc-receive`: it decides each command of a push";
    const HELP_PACK_OBJECTS: &str =
        "git's pack-objects hook: it answers a fetch's pack from the pack cache";

    #[automatically_derived]
    impl ::clap::ValueEnum for HookKind {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::PreReceive, Self::ProcReceive, Self::PackObjects]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::PreReceive => ("pre-receive", HELP_PRE_RECEIVE),
                Self::ProcReceive => ("proc-receive", HELP_PROC_RECEIVE),
                Self::PackObjects => ("pack-objects", HELP_PACK_OBJECTS),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// `blob`'s operations.
#[derive(Debug)]
pub enum BlobCommand {
    /// Store FILE's content as a blob, outside any commit, and print its id, which a change
    /// names it by: {"blob": ID}. A change list holds at most 64 MiB and a commit's contents
    /// 1 GiB together; a blob named by id counts toward neither.
    Put {
        /// The file whose content to store, or - for stdin.
        file: String,
    },
    /// Of the IDs given, list those the store holds blobs under.
    Has {
        /// Blob ids, 64 hex digits each.
        ids: Vec<String>,
    },
    /// Print the blobs the IDs name, each with its size and content as cat gives a file's.
    Get {
        /// Blob ids, 64 hex digits each.
        ids: Vec<String>,
        /// The most content bytes to print; the blobs past it are left out (truncated).
        max_bytes: u64,
    },
}

const _: () = {
    const ABOUT_PUT: &str = "Store FILE's content as a blob, outside any commit, and print its id, \
        which a change names it by: {\"blob\": ID}. A change list holds at most 64 MiB and a \
        commit's contents 1 GiB together; a blob named by id counts toward neither";
    const ABOUT_GET: &str =
        "Print the blobs the IDs name, each with its size and content as cat gives a file's";

    const SUBCOMMANDS: [&str; 3] = ["put", "has", "get"];

    fn put_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<BlobCommand, ::clap::Error> {
        Ok(BlobCommand::Put {
            file: __clap_support::required(matches, "file")?,
        })
    }

    fn put_update(
        command: &mut BlobCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let BlobCommand::Put { file } = command else {
            return Ok(());
        };
        if matches.contains_id("file") {
            *file = __clap_support::required(matches, "file")?;
        }
        Ok(())
    }

    fn put_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("put");
        let group = ::clap::ArgGroup::new("Put").multiple(true).args(["file"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("file")
            .value_name("FILE")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The file whose content to store, or - for stdin")
            .value_name("FILE");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_PUT).long_about(None)
    }

    fn has_from(matches: &mut ::clap::ArgMatches) -> BlobCommand {
        BlobCommand::Has {
            ids: __clap_support::many(matches, "ids"),
        }
    }

    fn has_update(command: &mut BlobCommand, matches: &mut ::clap::ArgMatches) {
        let BlobCommand::Has { ids } = command else {
            return;
        };
        if matches.contains_id("ids") {
            *ids = __clap_support::many(matches, "ids");
        }
    }

    fn has_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("has");
        let group = ::clap::ArgGroup::new("Has").multiple(true).args(["ids"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("ids")
            .value_name("IDS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Blob ids, 64 hex digits each")
            .value_name("ID")
            .required(true);
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Of the IDs given, list those the store holds blobs under")
            .long_about(None)
    }

    fn default_get_max_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_BLOB_GET_MAX_BYTES))
    }

    fn get_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<BlobCommand, ::clap::Error> {
        Ok(BlobCommand::Get {
            ids: __clap_support::many(matches, "ids"),
            max_bytes: __clap_support::required(matches, "max_bytes")?,
        })
    }

    fn get_update(
        command: &mut BlobCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let BlobCommand::Get { ids, max_bytes } = command else {
            return Ok(());
        };
        if matches.contains_id("ids") {
            *ids = __clap_support::many(matches, "ids");
        }
        if matches.contains_id("max_bytes") {
            *max_bytes = __clap_support::required(matches, "max_bytes")?;
        }
        Ok(())
    }

    fn get_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("get");
        let members = ["ids", "max_bytes"];
        let group = ::clap::ArgGroup::new("Get").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("ids")
            .value_name("IDS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Blob ids, 64 hex digits each")
            .value_name("ID")
            .required(true);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_bytes")
            .value_name("MAX_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("The most content bytes to print; the blobs past it are left out (truncated)")
            .long("max-bytes")
            .value_name("N")
            .default_value(default_get_max_bytes());
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_GET).long_about(None)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(put_command(update))
            .subcommand(has_command(update))
            .subcommand(get_command(update))
            .about("`blob`'s operations")
            .long_about(None)
    }

    fn own_name(command: &BlobCommand) -> &'static str {
        match command {
            BlobCommand::Put { .. } => "put",
            BlobCommand::Has { .. } => "has",
            BlobCommand::Get { .. } => "get",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for BlobCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "put" => put_from(matches),
                "has" => Ok(has_from(matches)),
                "get" => get_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Put { .. } => put_update(self, matches)?,
                Self::Has { .. } => has_update(self, matches),
                Self::Get { .. } => get_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for BlobCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// `ws`'s operations (M5).
#[derive(Debug)]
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
        path: Option<String>,
        /// The changeset or ref whose tree it holds.
        base: String,
        /// A repository path whose subtree to write out, with the .gitignore and .swarmignore
        /// files of the directories above it; give it again for more.
        prefixes: Vec<String>,
        /// Write out the whole tree.
        all: bool,
        /// A directory whose .worktreeinclude names files to copy in (default: none).
        from: Option<String>,
        after: WsAfter,
    },
    /// What changed in a workspace against its head, and how far its target has moved.
    Status {
        at: WsAt,
        /// Only these repository paths, and what is below them.
        paths: Vec<String>,
        /// Hash every file instead of trusting unchanged stats.
        full: bool,
        /// The most changes to print.
        limit: usize,
        /// Where the previous page stopped.
        cursor: Option<String>,
    },
    /// A workspace's edits against its head, as diff gives a diff.
    Diff {
        at: WsAt,
        /// Only these repository paths, and what is below them.
        paths: Vec<String>,
        /// What to say of each file.
        format: DiffFormatArg,
        /// The unchanged lines around each change in a unified hunk.
        context: u32,
        /// The most files to print.
        limit: usize,
        /// Where the previous page stopped.
        cursor: Option<String>,
        /// The most bytes of unified text.
        max_bytes: u64,
    },
    /// Record a workspace's edits as one changeset on its head.
    Commit {
        at: WsAt,
        /// The changeset's message.
        message: String,
        /// Only these repository paths (default: every change).
        paths: Vec<String>,
        /// The kind to record for a path, where the volume cannot hold the executable bit:
        /// PATH=file, PATH=exec or PATH=symlink; repeatable.
        modes: Vec<(String, ModeArg)>,
        after: WsAfter,
    },
    /// Move a workspace's chain onto its target's head, and its files with it.
    ///
    /// Edits on disk are snapshotted first and carried onto the new head; those that do not
    /// apply take the new head's files and stay in the snapshot, named as kept. On a conflict
    /// the workspace holds markers: edit them, ws resolve, then ws rebase --continue. --abort
    /// leaves the rebase and restores the conflicting paths.
    Rebase {
        at: WsAt,
        onto: String,
        /// Commit the workspace's edits first, with this message (default: a snapshot of them).
        message: Option<String>,
        /// Rebase again once the conflicts are resolved.
        resume: bool,
        /// Leave the rebase.
        abort: bool,
        after: WsAfter,
    },
    /// Mark conflicting paths of a rebase resolved.
    Resolve {
        at: WsAt,
        /// The paths resolved.
        paths: Vec<String>,
        /// Every conflicting path.
        all: bool,
        /// Take one side's content instead of the file's.
        take: Option<SideArg>,
        /// Resolve a file that still holds a conflict marker line.
        force: bool,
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
        at: WsAt,
        /// The landed changeset's message, and the message to commit edits with first.
        message: Option<String>,
        key: Option<String>,
        /// The ref to land on (default: the workspace's target).
        target: Option<String>,
        /// Run a check on the rebased tree before it lands.
        check: bool,
        /// The most seconds the check runs before it is killed.
        check_timeout: u64,
        /// merge or exact (default: exact with --check, else merge).
        mode: Option<LandModeArg>,
        /// How many times to rebase, check and land before E_CAS_RETRY_EXHAUSTED: 1 to 32.
        max_attempts: u32,
        /// The check's command and arguments, after --.
        argv: Vec<String>,
        after: WsAfter,
    },
    /// Write out more of a workspace's tree: the paths join its prefixes.
    ///
    /// The .gitignore and .swarmignore files of the directories above each path join too. A path
    /// the tree lacks joins as it is, nothing written, when it is on disk and its parent is the
    /// root, a directory of the tree or one above a prefix: a new file the hint of
    /// E_WS_OUTSIDE_PREFIXES names. Else it is E_PATH_NOT_FOUND.
    Materialize {
        at: WsAt,
        /// The repository paths to write out.
        paths: Vec<String>,
        after: WsAfter,
    },
    /// Restore paths of a workspace from its head, every changed one without a PATH: the
    /// edits are lost.
    Discard {
        at: WsAt,
        /// The repository paths to restore.
        paths: Vec<String>,
        after: WsAfter,
    },
    /// Record a workspace's edits as a changeset on its head, which moves no ref.
    ///
    /// The workspace keeps its head, its files and its edits. The same edits on the same head
    /// again write nothing and answer the same id; ws info names the latest.
    Snapshot { at: WsAt, after: WsAfter },
    /// List the store's workspaces.
    List {
        /// Also open each, and report one whose directory is gone as an orphan.
        check: bool,
    },
    /// Describe one workspace: its directory, base, head and prefixes.
    Info { at: WsAt },
    /// Remove a workspace's directory, then its entry.
    ///
    /// Edits or commits not landed are E_WS_DIRTY without --force (delete anyway) or --rescue
    /// (commit the edits as a rescue changeset first).
    Delete {
        /// The workspace, by name.
        name: String,
        /// Delete it even with edits or unlanded commits.
        force: bool,
        /// Commit its edits as a rescue changeset first.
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
        verb: HookVerb,
    },
}

const _: () = {
    const LONG_ABOUT_CREATE: &str = "Make a workspace NAME in a directory of its own, and \
        bootstrap it.\n\
        \n\
        The directory holds the tree of --base under the --prefix paths, with the .gitignore and \
        .swarmignore files of the directories above them (--all, or neither: the whole tree), \
        and .swarmws/, its private state. The same command again is the same workspace (created: \
        false). A new workspace gets the files .worktreeinclude lists from --from, and runs the \
        repository's bootstrap command (.swarmops/workspaces.json) unless \
        SWARMOPS_WS_BOOTSTRAP=skip. It needs an identity.";
    const HELP_CREATE_NAME: &str =
        "The workspace's name: 1 to 64 of a-z, 0-9, `.`, `_` and `-`, not starting with `.`";
    const HELP_CREATE_PREFIXES: &str = "A repository path whose subtree to write out, with the \
        .gitignore and .swarmignore files of the directories above it; give it again for more";
    const ABOUT_STATUS: &str =
        "What changed in a workspace against its head, and how far its target has moved";
    const HELP_COMMIT_MODES: &str = "The kind to record for a path, where the volume cannot hold \
        the executable bit: PATH=file, PATH=exec or PATH=symlink; repeatable";
    const LONG_ABOUT_REBASE: &str = "Move a workspace's chain onto its target's head, and its \
        files with it.\n\
        \n\
        Edits on disk are snapshotted first and carried onto the new head; those that do not \
        apply take the new head's files and stay in the snapshot, named as kept. On a conflict \
        the workspace holds markers: edit them, ws resolve, then ws rebase --continue. --abort \
        leaves the rebase and restores the conflicting paths.";
    const HELP_REBASE_MESSAGE: &str =
        "Commit the workspace's edits first, with this message (default: a snapshot of them)";
    const ABOUT_LAND: &str = "Land a workspace's chain on its target; with --check, rebase, check \
        and land the checked tree";
    const LONG_ABOUT_LAND: &str = "Land a workspace's chain on its target; with --check, rebase, \
        check and land the checked tree.\n\
        \n\
        Without --check the chain lands as it is (--mode merge). With it the workspace is \
        rebased onto the target, the command runs in the workspace (the ARGV after --, else the \
        repository's check in .swarmops/workspaces.json), and only the tree it ran on is \
        published (--mode exact); a target that moved means rebase and check again, up to \
        --max-attempts. --mode exact without --check publishes the tree of the last ws rebase.";
    const LONG_ABOUT_MATERIALIZE: &str = "Write out more of a workspace's tree: the paths join its \
        prefixes.\n\
        \n\
        The .gitignore and .swarmignore files of the directories above each path join too. A \
        path the tree lacks joins as it is, nothing written, when it is on disk and its parent \
        is the root, a directory of the tree or one above a prefix: a new file the hint of \
        E_WS_OUTSIDE_PREFIXES names. Else it is E_PATH_NOT_FOUND.";
    const ABOUT_DISCARD: &str = "Restore paths of a workspace from its head, every changed one \
        without a PATH: the edits are lost";
    const LONG_ABOUT_SNAPSHOT: &str = "Record a workspace's edits as a changeset on its head, \
        which moves no ref.\n\
        \n\
        The workspace keeps its head, its files and its edits. The same edits on the same head \
        again write nothing and answer the same id; ws info names the latest.";
    const LONG_ABOUT_DELETE: &str = "Remove a workspace's directory, then its entry.\n\
        \n\
        Edits or commits not landed are E_WS_DIRTY without --force (delete anyway) or --rescue \
        (commit the edits as a rescue changeset first).";
    const ABOUT_HOOK: &str =
        "The agent hosts' hooks: read the hook's JSON on stdin, print what the hook expects";
    const LONG_ABOUT_HOOK: &str = "The agent hosts' hooks: read the hook's JSON on stdin, print \
        what the hook expects.\n\
        \n\
        worktree-create makes the session's workspace and prints its path on stdout; \
        worktree-remove keeps uncommitted edits as a rescue changeset and deletes the workspace; \
        config prints the settings entries that register both. Errors go to stderr as an \
        envelope, with its exit code. The opencode-* verbs serve OpenCode: each prints one JSON \
        object on stdout, its answer or the error's envelope with its exit code.";

    const SUBCOMMANDS: [&str; 14] = [
        "create",
        "status",
        "diff",
        "commit",
        "rebase",
        "resolve",
        "land",
        "materialize",
        "discard",
        "snapshot",
        "list",
        "info",
        "delete",
        "hook",
    ];

    fn create_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Create {
            name: __clap_support::required(matches, "name")?,
            path: matches.remove_one("path"),
            base: __clap_support::required(matches, "base")?,
            prefixes: __clap_support::many(matches, "prefixes"),
            all: __clap_support::required(matches, "all")?,
            from: matches.remove_one("from"),
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn create_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Create {
            name,
            path,
            base,
            prefixes,
            all,
            from,
            after,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("path") {
            *path = matches.remove_one("path");
        }
        if matches.contains_id("base") {
            *base = __clap_support::required(matches, "base")?;
        }
        if matches.contains_id("prefixes") {
            *prefixes = __clap_support::many(matches, "prefixes");
        }
        if matches.contains_id("all") {
            *all = __clap_support::required(matches, "all")?;
        }
        if matches.contains_id("from") {
            *from = matches.remove_one("from");
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn create_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("create");
        let group = ::clap::ArgGroup::new("Create").multiple(true);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_CREATE_NAME);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("path")
            .value_name("PATH")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The directory to make it in (default: NAME in the working directory)")
            .long("path")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("base")
            .value_name("BASE")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset or ref whose tree it holds")
            .long("base")
            .value_name("REV")
            .default_value("main");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("prefixes")
            .value_name("PREFIXES")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help(HELP_CREATE_PREFIXES)
            .long("prefix")
            .value_name("P")
            .conflicts_with("all");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("all")
            .value_name("ALL")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Write out the whole tree")
            .long("all");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("from")
            .value_name("FROM")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("A directory whose .worktreeinclude names files to copy in (default: none)")
            .long("from")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command
            .about("Make a workspace NAME in a directory of its own, and bootstrap it")
            .long_about(LONG_ABOUT_CREATE)
    }

    fn default_status_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_WS_STATUS_LIMIT))
    }

    fn status_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Status {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            paths: __clap_support::many(matches, "paths"),
            full: __clap_support::required(matches, "full")?,
            limit: __clap_support::required(matches, "limit")?,
            cursor: matches.remove_one("cursor"),
        })
    }

    fn status_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Status {
            at,
            paths,
            full,
            limit,
            cursor,
        } = command
        else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        if matches.contains_id("full") {
            *full = __clap_support::required(matches, "full")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("cursor") {
            *cursor = matches.remove_one("cursor");
        }
        Ok(())
    }

    fn status_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("status");
        let group = ::clap::ArgGroup::new("Status").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only these repository paths, and what is below them")
            .value_name("PATH");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("full")
            .value_name("FULL")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Hash every file instead of trusting unchanged stats")
            .long("full");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most changes to print")
            .long("limit")
            .value_name("N")
            .default_value(default_status_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Where the previous page stopped")
            .long("cursor")
            .value_name("C");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_STATUS).long_about(None)
    }

    fn default_diff_format() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| __clap_support::name_of::<DiffFormatArg>(&DiffFormatArg::Names))
    }

    fn default_diff_context() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&DEFAULT_DIFF_CONTEXT))
    }

    fn default_diff_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_DIFF_LIMIT))
    }

    fn default_diff_max_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_DIFF_MAX_BYTES))
    }

    fn diff_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Diff {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            paths: __clap_support::many(matches, "paths"),
            format: __clap_support::required(matches, "format")?,
            context: __clap_support::required(matches, "context")?,
            limit: __clap_support::required(matches, "limit")?,
            cursor: matches.remove_one("cursor"),
            max_bytes: __clap_support::required(matches, "max_bytes")?,
        })
    }

    fn diff_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Diff {
            at,
            paths,
            format,
            context,
            limit,
            cursor,
            max_bytes,
        } = command
        else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        if matches.contains_id("format") {
            *format = __clap_support::required(matches, "format")?;
        }
        if matches.contains_id("context") {
            *context = __clap_support::required(matches, "context")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("cursor") {
            *cursor = matches.remove_one("cursor");
        }
        if matches.contains_id("max_bytes") {
            *max_bytes = __clap_support::required(matches, "max_bytes")?;
        }
        Ok(())
    }

    fn diff_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("diff");
        let group = ::clap::ArgGroup::new("Diff").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only these repository paths, and what is below them")
            .value_name("PATH");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("format")
            .value_name("FORMAT")
            .required(false)
            .value_parser(::clap::value_parser!(DiffFormatArg))
            .action(::clap::ArgAction::Set)
            .help("What to say of each file")
            .long("format")
            .default_value(default_diff_format());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("context")
            .value_name("CONTEXT")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help("The unchanged lines around each change in a unified hunk")
            .long("context")
            .value_name("N")
            .default_value(default_diff_context());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most files to print")
            .long("limit")
            .value_name("N")
            .default_value(default_diff_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Where the previous page stopped")
            .long("cursor")
            .value_name("C");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_bytes")
            .value_name("MAX_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("The most bytes of unified text")
            .long("max-bytes")
            .value_name("N")
            .default_value(default_diff_max_bytes());
        let command = __clap_support::arg(command, arg, update);
        command
            .about("A workspace's edits against its head, as diff gives a diff")
            .long_about(None)
    }

    fn commit_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Commit {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            message: __clap_support::required(matches, "message")?,
            paths: __clap_support::many(matches, "paths"),
            modes: __clap_support::many(matches, "modes"),
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn commit_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Commit {
            at,
            message,
            paths,
            modes,
            after,
        } = command
        else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("message") {
            *message = __clap_support::required(matches, "message")?;
        }
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        if matches.contains_id("modes") {
            *modes = __clap_support::many(matches, "modes");
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn commit_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("commit");
        let group = ::clap::ArgGroup::new("Commit").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset's message")
            .short('m')
            .long("message");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only these repository paths (default: every change)")
            .value_name("PATH");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("modes")
            .value_name("MODES")
            .value_parser(path_mode)
            .action(::clap::ArgAction::Append)
            .help(HELP_COMMIT_MODES)
            .long("mode")
            .value_name("PATH=KIND");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command
            .about("Record a workspace's edits as one changeset on its head")
            .long_about(None)
    }

    fn rebase_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Rebase {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            onto: __clap_support::required(matches, "onto")?,
            message: matches.remove_one("message"),
            resume: __clap_support::required(matches, "resume")?,
            abort: __clap_support::required(matches, "abort")?,
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn rebase_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Rebase {
            at,
            onto,
            message,
            resume,
            abort,
            after,
        } = command
        else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("onto") {
            *onto = __clap_support::required(matches, "onto")?;
        }
        if matches.contains_id("message") {
            *message = matches.remove_one("message");
        }
        if matches.contains_id("resume") {
            *resume = __clap_support::required(matches, "resume")?;
        }
        if matches.contains_id("abort") {
            *abort = __clap_support::required(matches, "abort")?;
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn rebase_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("rebase");
        let group = ::clap::ArgGroup::new("Rebase").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("onto")
            .value_name("ONTO")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("onto")
            .value_name("REF")
            .default_value("main")
            .help(ONTO_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_REBASE_MESSAGE)
            .short('m')
            .long("message")
            .value_name("MSG");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("resume")
            .value_name("RESUME")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Rebase again once the conflicts are resolved")
            .long("continue")
            .conflicts_with("abort");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("abort")
            .value_name("ABORT")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Leave the rebase")
            .long("abort");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command
            .about("Move a workspace's chain onto its target's head, and its files with it")
            .long_about(LONG_ABOUT_REBASE)
    }

    fn resolve_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Resolve {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            paths: __clap_support::many(matches, "paths"),
            all: __clap_support::required(matches, "all")?,
            take: matches.remove_one("take"),
            force: __clap_support::required(matches, "force")?,
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn resolve_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Resolve {
            at,
            paths,
            all,
            take,
            force,
            after,
        } = command
        else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        if matches.contains_id("all") {
            *all = __clap_support::required(matches, "all")?;
        }
        if matches.contains_id("take") {
            *take = matches.remove_one("take");
        }
        if matches.contains_id("force") {
            *force = __clap_support::required(matches, "force")?;
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn resolve_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("resolve");
        let group = ::clap::ArgGroup::new("Resolve").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("The paths resolved")
            .value_name("PATH")
            .required_unless_present("all");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("all")
            .value_name("ALL")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Every conflicting path")
            .long("all")
            .conflicts_with("paths");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("take")
            .value_name("TAKE")
            .value_parser(::clap::value_parser!(SideArg))
            .action(::clap::ArgAction::Set)
            .help("Take one side's content instead of the file's")
            .long("take");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("force")
            .value_name("FORCE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Resolve a file that still holds a conflict marker line")
            .long("force");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command
            .about("Mark conflicting paths of a rebase resolved")
            .long_about(None)
    }

    fn default_land_check_timeout() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_CHECK_TIMEOUT_S))
    }

    fn default_land_max_attempts() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&DEFAULT_MAX_ATTEMPTS))
    }

    fn land_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Land {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            message: matches.remove_one("message"),
            key: matches.remove_one("key"),
            target: matches.remove_one("target"),
            check: __clap_support::required(matches, "check")?,
            check_timeout: __clap_support::required(matches, "check_timeout")?,
            mode: matches.remove_one("mode"),
            max_attempts: __clap_support::required(matches, "max_attempts")?,
            argv: __clap_support::many(matches, "argv"),
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn land_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Land {
            at,
            message,
            key,
            target,
            check,
            check_timeout,
            mode,
            max_attempts,
            argv,
            after,
        } = command
        else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("message") {
            *message = matches.remove_one("message");
        }
        if matches.contains_id("key") {
            *key = matches.remove_one("key");
        }
        if matches.contains_id("target") {
            *target = matches.remove_one("target");
        }
        if matches.contains_id("check") {
            *check = __clap_support::required(matches, "check")?;
        }
        if matches.contains_id("check_timeout") {
            *check_timeout = __clap_support::required(matches, "check_timeout")?;
        }
        if matches.contains_id("mode") {
            *mode = matches.remove_one("mode");
        }
        if matches.contains_id("max_attempts") {
            *max_attempts = __clap_support::required(matches, "max_attempts")?;
        }
        if matches.contains_id("argv") {
            *argv = __clap_support::many(matches, "argv");
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn land_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("land");
        let group = ::clap::ArgGroup::new("Land").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("message")
            .value_name("MESSAGE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The landed changeset's message, and the message to commit edits with first")
            .short('m')
            .long("message")
            .value_name("MSG");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("key")
            .value_name("KEY")
            .help(LAND_KEY_HELP)
            .long_help(LAND_KEY_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref to land on (default: the workspace's target)")
            .long("target")
            .value_name("REF");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("check")
            .value_name("CHECK")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Run a check on the rebased tree before it lands")
            .long("check");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("check_timeout")
            .value_name("CHECK_TIMEOUT")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("The most seconds the check runs before it is killed")
            .long("check-timeout")
            .value_name("S")
            .requires("check")
            .default_value(default_land_check_timeout());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("mode")
            .value_name("MODE")
            .value_parser(::clap::value_parser!(LandModeArg))
            .action(::clap::ArgAction::Set)
            .help("merge or exact (default: exact with --check, else merge)")
            .long("mode");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_attempts")
            .value_name("MAX_ATTEMPTS")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help("How many times to rebase, check and land before E_CAS_RETRY_EXHAUSTED: 1 to 32")
            .long("max-attempts")
            .value_name("N")
            .default_value(default_land_max_attempts());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("argv")
            .value_name("ARGV")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("The check's command and arguments, after --")
            .last(true)
            .value_name("ARGV")
            .requires("check");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command.about(ABOUT_LAND).long_about(LONG_ABOUT_LAND)
    }

    fn materialize_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Materialize {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            paths: __clap_support::many(matches, "paths"),
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn materialize_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Materialize { at, paths, after } = command else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn materialize_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("materialize");
        let group = ::clap::ArgGroup::new("Materialize").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("The repository paths to write out")
            .value_name("PATH")
            .required(true);
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command
            .about("Write out more of a workspace's tree: the paths join its prefixes")
            .long_about(LONG_ABOUT_MATERIALIZE)
    }

    fn discard_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Discard {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            paths: __clap_support::many(matches, "paths"),
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn discard_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Discard { at, paths, after } = command else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("paths") {
            *paths = __clap_support::many(matches, "paths");
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn discard_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("discard");
        let group = ::clap::ArgGroup::new("Discard").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("The repository paths to restore")
            .value_name("PATH");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command.about(ABOUT_DISCARD).long_about(None)
    }

    fn snapshot_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Snapshot {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            after: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn snapshot_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Snapshot { at, after } = command else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        ::clap::FromArgMatches::update_from_arg_matches_mut(after, matches)?;
        Ok(())
    }

    fn snapshot_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("snapshot");
        let group = ::clap::ArgGroup::new("Snapshot").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let command = __clap_support::args::<WsAfter>(command, update);
        command
            .about("Record a workspace's edits as a changeset on its head, which moves no ref")
            .long_about(LONG_ABOUT_SNAPSHOT)
    }

    fn list_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::List {
            check: __clap_support::required(matches, "check")?,
        })
    }

    fn list_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::List { check } = command else {
            return Ok(());
        };
        if matches.contains_id("check") {
            *check = __clap_support::required(matches, "check")?;
        }
        Ok(())
    }

    fn list_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("list");
        let group = ::clap::ArgGroup::new("List").multiple(true).args(["check"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("check")
            .value_name("CHECK")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Also open each, and report one whose directory is gone as an orphan")
            .long("check");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("List the store's workspaces")
            .long_about(None)
    }

    fn info_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Info {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
        })
    }

    fn info_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Info { at } = command else {
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        Ok(())
    }

    fn info_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("info");
        let group = ::clap::ArgGroup::new("Info").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        command
            .about("Describe one workspace: its directory, base, head and prefixes")
            .long_about(None)
    }

    fn delete_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Delete {
            name: __clap_support::required(matches, "name")?,
            force: __clap_support::required(matches, "force")?,
            rescue: __clap_support::required(matches, "rescue")?,
        })
    }

    fn delete_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Delete {
            name,
            force,
            rescue,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("force") {
            *force = __clap_support::required(matches, "force")?;
        }
        if matches.contains_id("rescue") {
            *rescue = __clap_support::required(matches, "rescue")?;
        }
        Ok(())
    }

    fn delete_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("delete");
        let members = ["name", "force", "rescue"];
        let group = ::clap::ArgGroup::new("Delete").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The workspace, by name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("force")
            .value_name("FORCE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Delete it even with edits or unlanded commits")
            .long("force");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("rescue")
            .value_name("RESCUE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Commit its edits as a rescue changeset first")
            .long("rescue");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Remove a workspace's directory, then its entry")
            .long_about(LONG_ABOUT_DELETE)
    }

    fn hook_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<WsCommand, ::clap::Error> {
        Ok(WsCommand::Hook {
            verb: __clap_support::required(matches, "verb")?,
        })
    }

    fn hook_update(
        command: &mut WsCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let WsCommand::Hook { verb } = command else {
            return Ok(());
        };
        if matches.contains_id("verb") {
            *verb = __clap_support::required(matches, "verb")?;
        }
        Ok(())
    }

    fn hook_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("hook");
        let group = ::clap::ArgGroup::new("Hook").multiple(true).args(["verb"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("verb")
            .value_name("VERB")
            .required(true)
            .value_parser(::clap::value_parser!(HookVerb))
            .action(::clap::ArgAction::Set)
            .help("Which hook");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_HOOK).long_about(LONG_ABOUT_HOOK)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(create_command(update))
            .subcommand(status_command(update))
            .subcommand(diff_command(update))
            .subcommand(commit_command(update))
            .subcommand(rebase_command(update))
            .subcommand(resolve_command(update))
            .subcommand(land_command(update))
            .subcommand(materialize_command(update))
            .subcommand(discard_command(update))
            .subcommand(snapshot_command(update))
            .subcommand(list_command(update))
            .subcommand(info_command(update))
            .subcommand(delete_command(update))
            .subcommand(hook_command(update))
            .about("`ws`'s operations (M5)")
            .long_about(None)
    }

    fn own_name(command: &WsCommand) -> &'static str {
        match command {
            WsCommand::Create { .. } => "create",
            WsCommand::Status { .. } => "status",
            WsCommand::Diff { .. } => "diff",
            WsCommand::Commit { .. } => "commit",
            WsCommand::Rebase { .. } => "rebase",
            WsCommand::Resolve { .. } => "resolve",
            WsCommand::Land { .. } => "land",
            WsCommand::Materialize { .. } => "materialize",
            WsCommand::Discard { .. } => "discard",
            WsCommand::Snapshot { .. } => "snapshot",
            WsCommand::List { .. } => "list",
            WsCommand::Info { .. } => "info",
            WsCommand::Delete { .. } => "delete",
            WsCommand::Hook { .. } => "hook",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for WsCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "create" => create_from(matches),
                "status" => status_from(matches),
                "diff" => diff_from(matches),
                "commit" => commit_from(matches),
                "rebase" => rebase_from(matches),
                "resolve" => resolve_from(matches),
                "land" => land_from(matches),
                "materialize" => materialize_from(matches),
                "discard" => discard_from(matches),
                "snapshot" => snapshot_from(matches),
                "list" => list_from(matches),
                "info" => info_from(matches),
                "delete" => delete_from(matches),
                "hook" => hook_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Create { .. } => create_update(self, matches)?,
                Self::Status { .. } => status_update(self, matches)?,
                Self::Diff { .. } => diff_update(self, matches)?,
                Self::Commit { .. } => commit_update(self, matches)?,
                Self::Rebase { .. } => rebase_update(self, matches)?,
                Self::Resolve { .. } => resolve_update(self, matches)?,
                Self::Land { .. } => land_update(self, matches)?,
                Self::Materialize { .. } => materialize_update(self, matches)?,
                Self::Discard { .. } => discard_update(self, matches)?,
                Self::Snapshot { .. } => snapshot_update(self, matches)?,
                Self::List { .. } => list_update(self, matches)?,
                Self::Info { .. } => info_update(self, matches)?,
                Self::Delete { .. } => delete_update(self, matches)?,
                Self::Hook { .. } => hook_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for WsCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// The workspace a `ws` command works on.
#[derive(Debug, Default, Clone)]
pub struct WsAt {
    /// The workspace, by its name in the store's registry (default: the one around the working
    /// directory).
    pub name: Option<String>,
    /// The workspace's directory.
    pub ws_path: Option<String>,
}

const _: () = {
    const HELP_NAME: &str = "The workspace, by its name in the store's registry (default: the one \
        around the working directory)";

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let members = ["name", "ws_path"];
        let group = ::clap::ArgGroup::new("WsAt").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_NAME)
            .long("ws")
            .value_name("NAME")
            .conflicts_with("ws_path");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("ws_path")
            .value_name("WS_PATH")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The workspace's directory")
            .long("ws-path")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("The workspace a `ws` command works on")
            .long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for WsAt {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                name: matches.remove_one("name"),
                ws_path: matches.remove_one("ws_path"),
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("name") {
                self.name = matches.remove_one("name");
            }
            if matches.contains_id("ws_path") {
                self.ws_path = matches.remove_one("ws_path");
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for WsAt {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("WsAt"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// Whether a workspace mutation's result carries the status after it.
#[derive(Debug, Default, Clone, Copy)]
pub struct WsAfter {
    /// page: the first page of the status follows the result; none: it is left out.
    pub status_after: StatusAfterArg,
}

const _: () = {
    fn default_status_after() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| __clap_support::name_of::<StatusAfterArg>(&StatusAfterArg::Page))
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let members = ["status_after"];
        let group = ::clap::ArgGroup::new("WsAfter")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("status_after")
            .value_name("STATUS_AFTER")
            .required(false)
            .value_parser(::clap::value_parser!(StatusAfterArg))
            .action(::clap::ArgAction::Set)
            .help("page: the first page of the status follows the result; none: it is left out")
            .long("status-after")
            .default_value(default_status_after());
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Whether a workspace mutation's result carries the status after it")
            .long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for WsAfter {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                status_after: __clap_support::required(matches, "status_after")?,
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("status_after") {
                self.status_after = __clap_support::required(matches, "status_after")?;
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for WsAfter {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("WsAfter"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// `--status-after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusAfterArg {
    /// The first page of the status.
    #[default]
    Page,
    /// No status.
    None,
}

const _: () = {
    #[automatically_derived]
    impl ::clap::ValueEnum for StatusAfterArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Page, Self::None]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Page => ("page", "The first page of the status"),
                Self::None => ("none", "No status"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// `ws resolve --take`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideArg {
    /// The workspace's own content.
    Ours,
    /// The target's content.
    Theirs,
}

const _: () = {
    #[automatically_derived]
    impl ::clap::ValueEnum for SideArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Ours, Self::Theirs]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Ours => ("ours", "The workspace's own content"),
                Self::Theirs => ("theirs", "The target's content"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// `ws land --mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandModeArg {
    /// Merge onto the target's head, wherever it has moved.
    Merge,
    /// Publish only the tree the workspace was rebased to.
    Exact,
}

const _: () = {
    const HELP_MERGE: &str = "Merge onto the target's head, wherever it has moved";
    const HELP_EXACT: &str = "Publish only the tree the workspace was rebased to";

    #[automatically_derived]
    impl ::clap::ValueEnum for LandModeArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Merge, Self::Exact]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Merge => ("merge", HELP_MERGE),
                Self::Exact => ("exact", HELP_EXACT),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// A check's stage, as `check list --stage` and `check run --stage` name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

const _: () = {
    #[automatically_derived]
    impl ::clap::ValueEnum for StageArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[
                Self::BeforeLand,
                Self::AfterLand,
                Self::Scheduled,
                Self::Release,
                Self::Manual,
                Self::Deploy,
            ]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::BeforeLand => ("before-land", "Before a change lands: the gate"),
                Self::AfterLand => ("after-land", "After a change has landed"),
                Self::Scheduled => ("scheduled", "On a schedule"),
                Self::Release => ("release", "Before a release is cut"),
                Self::Manual => ("manual", "Only when someone asks for it"),
                Self::Deploy => ("deploy", "Before a deployment"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeArg {
    /// It exited 0.
    Passed,
    /// It exited with another code, or a signal ended it.
    Failed,
    /// It ran past its timeout.
    TimedOut,
    /// A signal stopped the run while it ran.
    Cancelled,
    /// Its directory is missing, or its program did not start.
    NotStarted,
}

const _: () = {
    const HELP_FAILED: &str = "It exited with another code, or a signal ended it";
    const HELP_NOT_STARTED: &str = "Its directory is missing, or its program did not start";

    #[automatically_derived]
    impl ::clap::ValueEnum for OutcomeArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[
                Self::Passed,
                Self::Failed,
                Self::TimedOut,
                Self::Cancelled,
                Self::NotStarted,
            ]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Passed => ("passed", "It exited 0"),
                Self::Failed => ("failed", HELP_FAILED),
                Self::TimedOut => ("timed_out", "It ran past its timeout"),
                Self::Cancelled => ("cancelled", "A signal stopped the run while it ran"),
                Self::NotStarted => ("not_started", HELP_NOT_STARTED),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionArg {
    /// Every line of a shadow run.
    All,
    /// The lines whose plan would have skipped the check.
    WouldSkip,
    /// The lines that showed the plan wrong.
    Misses,
}

const _: () = {
    const HELP_WOULD_SKIP: &str = "The lines whose plan would have skipped the check";

    #[automatically_derived]
    impl ::clap::ValueEnum for SelectionArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::All, Self::WouldSkip, Self::Misses]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::All => ("all", "Every line of a shadow run"),
                Self::WouldSkip => ("would_skip", HELP_WOULD_SKIP),
                Self::Misses => ("misses", "The lines that showed the plan wrong"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeArg {
    /// A regular file.
    File,
    /// An executable file.
    Exec,
    /// A symlink.
    Symlink,
}

const _: () = {
    #[automatically_derived]
    impl ::clap::ValueEnum for ModeArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::File, Self::Exec, Self::Symlink]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::File => ("file", "A regular file"),
                Self::Exec => ("exec", "An executable file"),
                Self::Symlink => ("symlink", "A symlink"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// Which hook `ws hook` serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

const _: () = {
    const HELP_OPENCODE_CREATE: &str =
        "OpenCode's create: {source, destination, ref?, name?} to {path, name, head}";
    const HELP_OPENCODE_REMOVE: &str =
        "OpenCode's remove: {directory, force?} to {removed, name, head, rescued}";
    const HELP_OPENCODE_LIST: &str = "OpenCode's list: {source} to {entries: [{path, kind}]}";

    #[automatically_derived]
    impl ::clap::ValueEnum for HookVerb {
        fn value_variants<'a>() -> &'a [Self] {
            &[
                Self::WorktreeCreate,
                Self::WorktreeRemove,
                Self::Config,
                Self::OpencodeCreate,
                Self::OpencodeRemove,
                Self::OpencodeList,
            ]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::WorktreeCreate => ("worktree-create", "The `WorktreeCreate` hook"),
                Self::WorktreeRemove => ("worktree-remove", "The `WorktreeRemove` hook"),
                Self::Config => ("config", "The settings entries that register both"),
                Self::OpencodeCreate => ("opencode-create", HELP_OPENCODE_CREATE),
                Self::OpencodeRemove => ("opencode-remove", HELP_OPENCODE_REMOVE),
                Self::OpencodeList => ("opencode-list", HELP_OPENCODE_LIST),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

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
#[derive(Debug)]
pub struct DiffArgs {
    /// The revision to diff from.
    pub from: String,
    /// The revision to diff to.
    pub to: String,
    /// Only the files at or below this path; give it again for more.
    pub paths: Vec<String>,
    /// What to say of each file.
    pub format: DiffFormatArg,
    /// The unchanged lines around each change in a unified hunk.
    pub context: u32,
    /// The most files to list.
    pub limit: usize,
    /// Resume a diff: the previous page's cursor, exactly as it was returned.
    pub cursor: Option<String>,
    /// The most bytes of a unified page's files, as JSON (the first file comes all the same,
    /// its hunks cut to fit).
    pub max_bytes: u64,
}

const _: () = {
    const HELP_MAX_BYTES: &str = "The most bytes of a unified page's files, as JSON (the first \
        file comes all the same, its hunks cut to fit)";

    fn default_format() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| __clap_support::name_of::<DiffFormatArg>(&DiffFormatArg::Names))
    }

    fn default_context() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&DEFAULT_DIFF_CONTEXT))
    }

    fn default_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_DIFF_LIMIT))
    }

    fn default_max_bytes() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_DIFF_MAX_BYTES))
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let members = [
            "from",
            "to",
            "paths",
            "format",
            "context",
            "limit",
            "cursor",
            "max_bytes",
        ];
        let group = ::clap::ArgGroup::new("DiffArgs")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("from")
            .value_name("FROM")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The revision to diff from");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("to")
            .value_name("TO")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The revision to diff to");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("paths")
            .value_name("PATHS")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only the files at or below this path; give it again for more")
            .long("path")
            .value_name("P");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("format")
            .value_name("FORMAT")
            .required(false)
            .value_parser(::clap::value_parser!(DiffFormatArg))
            .action(::clap::ArgAction::Set)
            .help("What to say of each file")
            .long("format")
            .default_value(default_format());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("context")
            .value_name("CONTEXT")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help("The unchanged lines around each change in a unified hunk")
            .long("context")
            .value_name("N")
            .default_value(default_context());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most files to list")
            .long("limit")
            .value_name("N")
            .default_value(default_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Resume a diff: the previous page's cursor, exactly as it was returned")
            .long("cursor");
        let command = __clap_support::arg(command, arg, update);
        augment_2(command, update)
    }

    fn augment_2(command: ::clap::Command, update: bool) -> ::clap::Command {
        let arg = ::clap::Arg::new("max_bytes")
            .value_name("MAX_BYTES")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_MAX_BYTES)
            .long("max-bytes")
            .value_name("N")
            .default_value(default_max_bytes());
        let command = __clap_support::arg(command, arg, update);
        command.about("`diff`'s arguments").long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for DiffArgs {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                from: __clap_support::required(matches, "from")?,
                to: __clap_support::required(matches, "to")?,
                paths: __clap_support::many(matches, "paths"),
                format: __clap_support::required(matches, "format")?,
                context: __clap_support::required(matches, "context")?,
                limit: __clap_support::required(matches, "limit")?,
                cursor: matches.remove_one("cursor"),
                max_bytes: __clap_support::required(matches, "max_bytes")?,
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("from") {
                self.from = __clap_support::required(matches, "from")?;
            }
            if matches.contains_id("to") {
                self.to = __clap_support::required(matches, "to")?;
            }
            if matches.contains_id("paths") {
                self.paths = __clap_support::many(matches, "paths");
            }
            if matches.contains_id("format") {
                self.format = __clap_support::required(matches, "format")?;
            }
            if matches.contains_id("context") {
                self.context = __clap_support::required(matches, "context")?;
            }
            if matches.contains_id("limit") {
                self.limit = __clap_support::required(matches, "limit")?;
            }
            if matches.contains_id("cursor") {
                self.cursor = matches.remove_one("cursor");
            }
            if matches.contains_id("max_bytes") {
                self.max_bytes = __clap_support::required(matches, "max_bytes")?;
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for DiffArgs {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("DiffArgs"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// What `diff` says of each file (`--format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffFormatArg {
    /// Its path and status.
    Names,
    /// Also whether it is binary and, for text, the lines it inserts and deletes.
    Stat,
    /// Also its kinds, its blobs and, for text, its hunks.
    Unified,
}

const _: () = {
    const HELP_STAT: &str =
        "Also whether it is binary and, for text, the lines it inserts and deletes";
    const HELP_UNIFIED: &str = "Also its kinds, its blobs and, for text, its hunks";

    #[automatically_derived]
    impl ::clap::ValueEnum for DiffFormatArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Names, Self::Stat, Self::Unified]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Names => ("names", "Its path and status"),
                Self::Stat => ("stat", HELP_STAT),
                Self::Unified => ("unified", HELP_UNIFIED),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// `ref`'s operations.
#[derive(Debug)]
pub enum RefCommand {
    /// List every ref, or those whose names start with --prefix, each with its kind.
    List {
        /// Only the refs whose names start with this, such as release/ or tags/.
        prefix: Option<String>,
    },
    /// Point ref NAME at REV: move it from --expect, or --create it.
    ///
    /// main moves only forward: unless its head is a first-parent ancestor of REV, the move is
    /// E_REF_PROTECTED, and nothing is written; land a change that reverts it instead.
    Set {
        name: String,
        /// The revision to point it at.
        rev: String,
        expect: Option<String>,
        /// Create the ref; if it holds REV already that is a replay (already_applied), at
        /// another target E_CAS_MISMATCH.
        create: bool,
    },
    /// Delete ref NAME.
    Delete {
        /// The ref.
        name: String,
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
        before: Option<u64>,
        /// The most moves to list.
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
        moves: Vec<RefTxnMoveIn>,
    },
}

const _: () = {
    const LONG_ABOUT_SET: &str = "Point ref NAME at REV: move it from --expect, or --create it.\n\
        \n\
        main moves only forward: unless its head is a first-parent ancestor of REV, the move is \
        E_REF_PROTECTED, and nothing is written; land a change that reverts it instead.";
    const HELP_SET_CREATE: &str = "Create the ref; if it holds REV already that is a replay \
        (already_applied), at another target E_CAS_MISMATCH";
    const LONG_ABOUT_LOG: &str = "List ref NAME's moves, newest first: the op log filtered to the \
        ref.\n\
        \n\
        A deleted ref lists its moves, the newest with no new value. A name the journal records \
        no move of is E_REF_NOT_FOUND; finding that reads the whole journal.";
    const HELP_LOG_BEFORE: &str =
        "List the moves of operations numbered below OP: the last op of a page reads on from there";
    const ABOUT_TXN: &str =
        "Move several refs as one operation, each by compare-and-swap: all of them or none";
    const LONG_ABOUT_TXN: &str = "Move several refs as one operation, each by compare-and-swap: \
        all of them or none.\n\
        \n\
        Each --move is NAME=EXPECT:TO: EXPECT the full id NAME names now, or new to create it; \
        TO the revision to point it at, or delete. Every expectation is checked under the \
        store's lock before any ref moves: one or more stale ones are E_CAS_MISMATCH, each \
        listed in details.mismatches, and nothing is written. Each move follows ref set's and \
        ref delete's rules. op undo of the operation restores every ref at once.";

    const SUBCOMMANDS: [&str; 5] = ["list", "set", "delete", "log", "txn"];

    fn list_from(matches: &mut ::clap::ArgMatches) -> RefCommand {
        RefCommand::List {
            prefix: matches.remove_one("prefix"),
        }
    }

    fn list_update(command: &mut RefCommand, matches: &mut ::clap::ArgMatches) {
        let RefCommand::List { prefix } = command else {
            return;
        };
        if matches.contains_id("prefix") {
            *prefix = matches.remove_one("prefix");
        }
    }

    fn list_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("list");
        let members = ["prefix"];
        let group = ::clap::ArgGroup::new("List").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("prefix")
            .value_name("PREFIX")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Only the refs whose names start with this, such as release/ or tags/")
            .long("prefix")
            .value_name("TEXT");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("List every ref, or those whose names start with --prefix, each with its kind")
            .long_about(None)
    }

    fn set_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<RefCommand, ::clap::Error> {
        Ok(RefCommand::Set {
            name: __clap_support::required(matches, "name")?,
            rev: __clap_support::required(matches, "rev")?,
            expect: matches.remove_one("expect"),
            create: __clap_support::required(matches, "create")?,
        })
    }

    fn set_update(
        command: &mut RefCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let RefCommand::Set {
            name,
            rev,
            expect,
            create,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("rev") {
            *rev = __clap_support::required(matches, "rev")?;
        }
        if matches.contains_id("expect") {
            *expect = matches.remove_one("expect");
        }
        if matches.contains_id("create") {
            *create = __clap_support::required(matches, "create")?;
        }
        Ok(())
    }

    fn set_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("set");
        let members = ["name", "rev", "expect", "create"];
        let group = ::clap::ArgGroup::new("Set").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(REF_SET_NAME_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The revision to point it at");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("expect")
            .value_name("EXPECT")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("expect")
            .value_name("REV")
            .help(EXPECT_HELP)
            .long_help(SET_EXPECT_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("create")
            .value_name("CREATE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help(HELP_SET_CREATE)
            .long("create");
        let command = __clap_support::arg(command, arg, update);
        let group = ArgGroup::new("from")
            .required(true)
            .args(["expect", "create"]);
        command
            .about("Point ref NAME at REV: move it from --expect, or --create it")
            .long_about(LONG_ABOUT_SET)
            .group(group)
    }

    fn delete_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<RefCommand, ::clap::Error> {
        Ok(RefCommand::Delete {
            name: __clap_support::required(matches, "name")?,
            expect: __clap_support::required(matches, "expect")?,
        })
    }

    fn delete_update(
        command: &mut RefCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let RefCommand::Delete { name, expect } = command else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("expect") {
            *expect = __clap_support::required(matches, "expect")?;
        }
        Ok(())
    }

    fn delete_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("delete");
        let members = ["name", "expect"];
        let group = ::clap::ArgGroup::new("Delete").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("expect")
            .value_name("EXPECT")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("expect")
            .value_name("REV")
            .help(EXPECT_HELP)
            .long_help(DELETE_EXPECT_LONG_HELP);
        let command = __clap_support::arg(command, arg, update);
        command.about("Delete ref NAME").long_about(None)
    }

    fn default_log_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_OP_LOG_LIMIT))
    }

    fn log_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<RefCommand, ::clap::Error> {
        Ok(RefCommand::Log {
            name: __clap_support::required(matches, "name")?,
            before: matches.remove_one("before"),
            limit: __clap_support::required(matches, "limit")?,
        })
    }

    fn log_update(
        command: &mut RefCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let RefCommand::Log {
            name,
            before,
            limit,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("before") {
            *before = matches.remove_one("before");
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        Ok(())
    }

    fn log_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("log");
        let members = ["name", "before", "limit"];
        let group = ::clap::ArgGroup::new("Log").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("before")
            .value_name("BEFORE")
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_LOG_BEFORE)
            .long("before")
            .value_name("OP");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most moves to list")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_log_limit());
        let command = __clap_support::arg(command, arg, update);
        command
            .about("List ref NAME's moves, newest first: the op log filtered to the ref")
            .long_about(LONG_ABOUT_LOG)
    }

    fn txn_from(matches: &mut ::clap::ArgMatches) -> RefCommand {
        RefCommand::Txn {
            moves: __clap_support::many(matches, "moves"),
        }
    }

    fn txn_update(command: &mut RefCommand, matches: &mut ::clap::ArgMatches) {
        let RefCommand::Txn { moves } = command else {
            return;
        };
        if matches.contains_id("moves") {
            *moves = __clap_support::many(matches, "moves");
        }
    }

    fn txn_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("txn");
        let group = ::clap::ArgGroup::new("Txn").multiple(true).args(["moves"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("moves")
            .value_name("MOVES")
            .value_parser(txn_move)
            .action(::clap::ArgAction::Append)
            .help("One move, NAME=EXPECT:TO, such as release/1=new:main; 1 to 64, each ref once")
            .long("move")
            .value_name("NAME=EXPECT:TO")
            .required(true);
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_TXN).long_about(LONG_ABOUT_TXN)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(list_command(update))
            .subcommand(set_command(update))
            .subcommand(delete_command(update))
            .subcommand(log_command(update))
            .subcommand(txn_command(update))
            .about("`ref`'s operations")
            .long_about(None)
    }

    fn own_name(command: &RefCommand) -> &'static str {
        match command {
            RefCommand::List { .. } => "list",
            RefCommand::Set { .. } => "set",
            RefCommand::Delete { .. } => "delete",
            RefCommand::Log { .. } => "log",
            RefCommand::Txn { .. } => "txn",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for RefCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "list" => Ok(list_from(matches)),
                "set" => set_from(matches),
                "delete" => delete_from(matches),
                "log" => log_from(matches),
                "txn" => Ok(txn_from(matches)),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::List { .. } => list_update(self, matches),
                Self::Set { .. } => set_update(self, matches)?,
                Self::Delete { .. } => delete_update(self, matches)?,
                Self::Log { .. } => log_update(self, matches)?,
                Self::Txn { .. } => txn_update(self, matches),
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for RefCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// `queue`'s operations (the M22 core design §6).
#[derive(Debug)]
pub enum QueueCommand {
    /// Put a change in REF's landing queue, and start its runner.
    ///
    /// The change is HEAD with its first-parent chain since --base. The entry is durable when
    /// this answers; a runner then checks and lands it, with no other command. A store before
    /// format 3 is E_FORMAT_REQUIRED, a change REF holds already E_NOTHING_TO_LAND, and a REF
    /// whose head names no check E_INVALID_ARG (details.missing: check).
    Enqueue {
        /// The ref to land on, which must exist.
        target: String,
        /// The change's head.
        head: String,
        /// Where the change starts: a first-parent ancestor of --head (default: the merge base
        /// of --head and REF's head).
        base: Option<String>,
        /// Make a retry safe, at most 128 bytes: the same key with the same change answers the
        /// entry it made (replayed); with another change, E_INVALID_ARG (key_reused).
        key: Option<String>,
    },
    /// List the queue's entries: REF's, or every ref's, open ones in queue order first.
    Status {
        /// Only this ref's queue.
        target: Option<String>,
        /// Only this entry, by its id.
        entry: Option<String>,
    },
    /// Take entry ID out of its queue (reason withdrawn). One that landed is E_INVALID_ARG
    /// (already_landed), and nothing is written.
    Withdraw {
        /// The entry's id.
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
        entry: String,
        /// The most seconds to wait (default: until it lands or is removed).
        timeout: Option<u64>,
    },
    /// Run REF's queue until it holds no open entry; exit 0 at once when another runner does.
    ///
    /// enqueue, wait and the other queue commands start this when a queue has work and no
    /// runner: it needs no other driver. It answers the queue as it left it.
    Run {
        /// The ref whose queue it runs.
        target: String,
        /// How many candidates it checks at once: 1 to 32.
        inflight: u32,
        /// How long one check may run, in seconds.
        check_timeout: u64,
    },
}

const _: () = {
    const LONG_ABOUT_ENQUEUE: &str = "Put a change in REF's landing queue, and start its runner.\n\
        \n\
        The change is HEAD with its first-parent chain since --base. The entry is durable when \
        this answers; a runner then checks and lands it, with no other command. A store before \
        format 3 is E_FORMAT_REQUIRED, a change REF holds already E_NOTHING_TO_LAND, and a REF \
        whose head names no check E_INVALID_ARG (details.missing: check).";
    const HELP_ENQUEUE_BASE: &str = "Where the change starts: a first-parent ancestor of --head \
        (default: the merge base of --head and REF's head)";
    const HELP_ENQUEUE_KEY: &str = "Make a retry safe, at most 128 bytes: the same key with the \
        same change answers the entry it made (replayed); with another change, E_INVALID_ARG \
        (key_reused)";
    const ABOUT_STATUS: &str =
        "List the queue's entries: REF's, or every ref's, open ones in queue order first";
    const ABOUT_WITHDRAW: &str = "Take entry ID out of its queue (reason withdrawn). One that \
        landed is E_INVALID_ARG (already_landed), and nothing is written";
    const LONG_ABOUT_WAIT: &str = "Wait for entry ID to land, starting its runner when none runs.\n\
        \n\
        A landed entry answers; a removed one is its removal's error (details.reason): a failed \
        or timed-out check is E_CHECK_FAILED, a conflict E_CONFLICT, a deleted ref \
        E_REF_NOT_FOUND, a withdrawal E_NOTHING_TO_LAND. An entry still open at --timeout is \
        E_QUEUE_WAIT_TIMEOUT (exit 4): it stays queued.";
    const ABOUT_RUN: &str =
        "Run REF's queue until it holds no open entry; exit 0 at once when another runner does";
    const LONG_ABOUT_RUN: &str = "Run REF's queue until it holds no open entry; exit 0 at once \
        when another runner does.\n\
        \n\
        enqueue, wait and the other queue commands start this when a queue has work and no \
        runner: it needs no other driver. It answers the queue as it left it.";

    const SUBCOMMANDS: [&str; 5] = ["enqueue", "status", "withdraw", "wait", "run"];

    fn enqueue_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<QueueCommand, ::clap::Error> {
        Ok(QueueCommand::Enqueue {
            target: __clap_support::required(matches, "target")?,
            head: __clap_support::required(matches, "head")?,
            base: matches.remove_one("base"),
            key: matches.remove_one("key"),
        })
    }

    fn enqueue_update(
        command: &mut QueueCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let QueueCommand::Enqueue {
            target,
            head,
            base,
            key,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("target") {
            *target = __clap_support::required(matches, "target")?;
        }
        if matches.contains_id("head") {
            *head = __clap_support::required(matches, "head")?;
        }
        if matches.contains_id("base") {
            *base = matches.remove_one("base");
        }
        if matches.contains_id("key") {
            *key = matches.remove_one("key");
        }
        Ok(())
    }

    fn enqueue_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("enqueue");
        let members = ["target", "head", "base", "key"];
        let group = ::clap::ArgGroup::new("Enqueue")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref to land on, which must exist")
            .value_name("REF");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("head")
            .value_name("HEAD")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The change's head")
            .long("head")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("base")
            .value_name("BASE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_ENQUEUE_BASE)
            .long("base")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_ENQUEUE_KEY)
            .long("key")
            .value_name("KEY");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Put a change in REF's landing queue, and start its runner")
            .long_about(LONG_ABOUT_ENQUEUE)
    }

    fn status_from(matches: &mut ::clap::ArgMatches) -> QueueCommand {
        QueueCommand::Status {
            target: matches.remove_one("target"),
            entry: matches.remove_one("entry"),
        }
    }

    fn status_update(command: &mut QueueCommand, matches: &mut ::clap::ArgMatches) {
        let QueueCommand::Status { target, entry } = command else {
            return;
        };
        if matches.contains_id("target") {
            *target = matches.remove_one("target");
        }
        if matches.contains_id("entry") {
            *entry = matches.remove_one("entry");
        }
    }

    fn status_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("status");
        let members = ["target", "entry"];
        let group = ::clap::ArgGroup::new("Status").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Only this ref's queue")
            .value_name("REF");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("entry")
            .value_name("ENTRY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Only this entry, by its id")
            .long("entry")
            .value_name("ID");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_STATUS).long_about(None)
    }

    fn withdraw_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<QueueCommand, ::clap::Error> {
        Ok(QueueCommand::Withdraw {
            entry: __clap_support::required(matches, "entry")?,
        })
    }

    fn withdraw_update(
        command: &mut QueueCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let QueueCommand::Withdraw { entry } = command else {
            return Ok(());
        };
        if matches.contains_id("entry") {
            *entry = __clap_support::required(matches, "entry")?;
        }
        Ok(())
    }

    fn withdraw_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("withdraw");
        let members = ["entry"];
        let group = ::clap::ArgGroup::new("Withdraw")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("entry")
            .value_name("ENTRY")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The entry's id")
            .value_name("ID");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_WITHDRAW).long_about(None)
    }

    fn wait_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<QueueCommand, ::clap::Error> {
        Ok(QueueCommand::Wait {
            entry: __clap_support::required(matches, "entry")?,
            timeout: matches.remove_one("timeout"),
        })
    }

    fn wait_update(
        command: &mut QueueCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let QueueCommand::Wait { entry, timeout } = command else {
            return Ok(());
        };
        if matches.contains_id("entry") {
            *entry = __clap_support::required(matches, "entry")?;
        }
        if matches.contains_id("timeout") {
            *timeout = matches.remove_one("timeout");
        }
        Ok(())
    }

    fn wait_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("wait");
        let members = ["entry", "timeout"];
        let group = ::clap::ArgGroup::new("Wait").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("entry")
            .value_name("ENTRY")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The entry's id")
            .value_name("ID");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("timeout")
            .value_name("TIMEOUT")
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("The most seconds to wait (default: until it lands or is removed)")
            .long("timeout")
            .value_name("S");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Wait for entry ID to land, starting its runner when none runs")
            .long_about(LONG_ABOUT_WAIT)
    }

    fn default_run_inflight() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u32::to_string(&QUEUE_INFLIGHT_DEFAULT))
    }

    fn default_run_check_timeout() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&DEFAULT_CHECK_TIMEOUT_S))
    }

    fn run_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<QueueCommand, ::clap::Error> {
        Ok(QueueCommand::Run {
            target: __clap_support::required(matches, "target")?,
            inflight: __clap_support::required(matches, "inflight")?,
            check_timeout: __clap_support::required(matches, "check_timeout")?,
        })
    }

    fn run_update(
        command: &mut QueueCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let QueueCommand::Run {
            target,
            inflight,
            check_timeout,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("target") {
            *target = __clap_support::required(matches, "target")?;
        }
        if matches.contains_id("inflight") {
            *inflight = __clap_support::required(matches, "inflight")?;
        }
        if matches.contains_id("check_timeout") {
            *check_timeout = __clap_support::required(matches, "check_timeout")?;
        }
        Ok(())
    }

    fn run_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("run");
        let members = ["target", "inflight", "check_timeout"];
        let group = ::clap::ArgGroup::new("Run").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The ref whose queue it runs")
            .value_name("REF");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("inflight")
            .value_name("INFLIGHT")
            .required(false)
            .value_parser(::clap::value_parser!(u32))
            .action(::clap::ArgAction::Set)
            .help("How many candidates it checks at once: 1 to 32")
            .long("inflight")
            .value_name("N")
            .default_value(default_run_inflight());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("check_timeout")
            .value_name("CHECK_TIMEOUT")
            .required(false)
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("How long one check may run, in seconds")
            .long("check-timeout")
            .value_name("S")
            .default_value(default_run_check_timeout());
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_RUN).long_about(LONG_ABOUT_RUN)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(enqueue_command(update))
            .subcommand(status_command(update))
            .subcommand(withdraw_command(update))
            .subcommand(wait_command(update))
            .subcommand(run_command(update))
            .about("`queue`'s operations (the M22 core design §6)")
            .long_about(None)
    }

    fn own_name(command: &QueueCommand) -> &'static str {
        match command {
            QueueCommand::Enqueue { .. } => "enqueue",
            QueueCommand::Status { .. } => "status",
            QueueCommand::Withdraw { .. } => "withdraw",
            QueueCommand::Wait { .. } => "wait",
            QueueCommand::Run { .. } => "run",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for QueueCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "enqueue" => enqueue_from(matches),
                "status" => Ok(status_from(matches)),
                "withdraw" => withdraw_from(matches),
                "wait" => wait_from(matches),
                "run" => run_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Enqueue { .. } => enqueue_update(self, matches)?,
                Self::Status { .. } => status_update(self, matches),
                Self::Withdraw { .. } => withdraw_update(self, matches)?,
                Self::Wait { .. } => wait_update(self, matches)?,
                Self::Run { .. } => run_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for QueueCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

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
#[derive(Debug)]
pub enum GitCommand {
    // Help given as `about` and the args' `help` rather than doc comments: rustdoc would take
    // `<name>` for HTML.
    Import {
        /// The git repository's directory.
        path: String,
        git_ref: String,
        into: String,
        lossy: Vec<LossyArg>,
        gitlinks: Option<Gitlinks>,
    },
    Export {
        /// The git repository's directory.
        path: String,
        source_ref: String,
        branch: String,
        force: bool,
    },
}

const _: () = {
    const SUBCOMMANDS: [&str; 2] = ["import", "export"];

    fn import_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<GitCommand, ::clap::Error> {
        Ok(GitCommand::Import {
            path: __clap_support::required(matches, "path")?,
            git_ref: __clap_support::required(matches, "git_ref")?,
            into: __clap_support::required(matches, "into")?,
            lossy: __clap_support::many(matches, "lossy"),
            gitlinks: matches.remove_one("gitlinks"),
        })
    }

    fn import_update(
        command: &mut GitCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let GitCommand::Import {
            path,
            git_ref,
            into,
            lossy,
            gitlinks,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("path") {
            *path = __clap_support::required(matches, "path")?;
        }
        if matches.contains_id("git_ref") {
            *git_ref = __clap_support::required(matches, "git_ref")?;
        }
        if matches.contains_id("into") {
            *into = __clap_support::required(matches, "into")?;
        }
        if matches.contains_id("lossy") {
            *lossy = __clap_support::many(matches, "lossy");
        }
        if matches.contains_id("gitlinks") {
            *gitlinks = matches.remove_one("gitlinks");
        }
        Ok(())
    }

    fn import_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("import");
        let members = ["path", "git_ref", "into", "lossy", "gitlinks"];
        let group = ::clap::ArgGroup::new("Import").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("path")
            .value_name("PATH")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The git repository's directory");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("git_ref")
            .value_name("GIT_REF")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("ref")
            .value_name("GIT_REF")
            .default_value("HEAD")
            .help(GIT_REF_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("into")
            .value_name("INTO")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("into")
            .value_name("REF")
            .default_value("main")
            .help(GIT_INTO_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("lossy")
            .value_name("LOSSY")
            .value_parser(::clap::value_parser!(LossyArg))
            .action(::clap::ArgAction::Append)
            .long("lossy")
            .value_name("CLASS")
            .help(GIT_LOSSY_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("gitlinks")
            .value_name("GITLINKS")
            .value_parser(::clap::value_parser!(Gitlinks))
            .action(::clap::ArgAction::Set)
            .long("gitlinks")
            .value_name("WHAT")
            .help(GIT_GITLINKS_HELP);
        let command = __clap_support::arg(command, arg, update);
        command
            .about(GIT_IMPORT_HELP)
            .long_about(GIT_IMPORT_LONG_HELP)
    }

    fn export_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<GitCommand, ::clap::Error> {
        Ok(GitCommand::Export {
            path: __clap_support::required(matches, "path")?,
            source_ref: __clap_support::required(matches, "source_ref")?,
            branch: __clap_support::required(matches, "branch")?,
            force: __clap_support::required(matches, "force")?,
        })
    }

    fn export_update(
        command: &mut GitCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let GitCommand::Export {
            path,
            source_ref,
            branch,
            force,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("path") {
            *path = __clap_support::required(matches, "path")?;
        }
        if matches.contains_id("source_ref") {
            *source_ref = __clap_support::required(matches, "source_ref")?;
        }
        if matches.contains_id("branch") {
            *branch = __clap_support::required(matches, "branch")?;
        }
        if matches.contains_id("force") {
            *force = __clap_support::required(matches, "force")?;
        }
        Ok(())
    }

    fn export_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("export");
        let members = ["path", "source_ref", "branch", "force"];
        let group = ::clap::ArgGroup::new("Export").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("path")
            .value_name("PATH")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The git repository's directory");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("source_ref")
            .value_name("SOURCE_REF")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("ref")
            .value_name("REF")
            .default_value("main")
            .help(GIT_EXPORT_REF_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("branch")
            .value_name("BRANCH")
            .required(false)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .long("branch")
            .value_name("BRANCH")
            .default_value("main")
            .help(GIT_EXPORT_BRANCH_HELP);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("force")
            .value_name("FORCE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .long("force")
            .help(GIT_EXPORT_FORCE_HELP);
        let command = __clap_support::arg(command, arg, update);
        command
            .about(GIT_EXPORT_HELP)
            .long_about(GIT_EXPORT_LONG_HELP)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(import_command(update))
            .subcommand(export_command(update))
            .about("`git`'s operations")
            .long_about(None)
    }

    fn own_name(command: &GitCommand) -> &'static str {
        match command {
            GitCommand::Import { .. } => "import",
            GitCommand::Export { .. } => "export",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for GitCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "import" => import_from(matches),
                "export" => export_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Import { .. } => import_update(self, matches)?,
                Self::Export { .. } => export_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for GitCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// `check`'s operations (M30).
#[derive(Debug)]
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
        rev: Option<String>,
        /// Read the check file below DIR on this host, not from the store.
        dir: Option<PathBuf>,
        /// List only the checks of this stage.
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
        rev: Option<String>,
        /// Read the check file and the tree below DIR on this host, not from the store.
        dir: Option<PathBuf>,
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
        at: WsAt,
        /// Run the checks of the files below DIR on this host, as they are.
        dir: Option<PathBuf>,
        /// The stage whose checks to run.
        stage: StageArg,
        /// A variable of your environment the checks also get; repeatable.
        pass: Vec<String>,
        /// Append the run lines to run-lines.jsonl in DIR, not beside the runs.
        run_lines: Option<PathBuf>,
        /// Take the locks of the checks' groups in DIR, which the host's operator makes.
        group_locks: Option<PathBuf>,
        /// Run every check as usual and record beside each what a plan of the change says.
        shadow: bool,
        changed: ChangedArgs,
        /// Only these checks, each of the stage.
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
        at: WsAt,
        /// Read a run of the checks of DIR on this host, as check run --dir kept it.
        dir: Option<PathBuf>,
        /// The check whose log to read.
        check: Option<String>,
        /// Read the logs of the checks of the run that did not pass, in place of CHECK's.
        failed: bool,
        /// Find the run through the run lines in DIR, which name where it was kept.
        run_lines: Option<PathBuf>,
        /// The run, by its id (default: the newest that ran CHECK, or with --failed the newest).
        run: Option<String>,
        /// The most lines to give first, the last ones; with --failed, of each log.
        tail: usize,
        /// Then print the lines the check writes as it writes them, until its log ends.
        follow: bool,
        /// With --follow: how many milliseconds to wait before looking again.
        interval_ms: u64,
    },
}

const _: () = {
    const LONG_ABOUT_LIST: &str = "List the checks REV's tree describes, or those of a directory \
        with --dir.\n\
        \n\
        A tree names its checks in .swarmops/checks.toml (version 1): one [check.NAME] table a \
        check, each one command (argv) run with no shell, with a directory (dir), a timeout \
        (timeout_s), the stages its answer is wanted at (stages, default before-land) and the \
        paths it reads (inputs, default the whole tree: path patterns in which * is one whole \
        segment and a last ** every depth below), the checks that run before it (needs, names of \
        checks of the file; a check whose need did not pass is skipped), whether it runs even \
        then (always, default false) and the group it belongs to (group, a table of name, scope \
        host and wait_s: only one check of a group runs on a host at a time); any other key is \
        refused at its line, and checks that need one another in a circle are refused. This \
        reads .swarmops/checks.toml at REV (default main), resolved once; a tree without it \
        lists check.argv of .swarmops/workspaces.json as the one check default, and a tree with \
        neither lists no check. Each check comes with its argv, its directory, its timeout, the \
        digest of its definition, its stages, the inputs, the needs and the group it declares, \
        sorted by name; --stage lists only the checks of one stage. --dir DIR reads the files \
        below DIR on this host instead, and opens no store: the answer says vouched, since only \
        the caller stands behind them. A file that does not read is E_CHECK_FILE, naming its \
        line and key. Reads only: no identity, no lock.";
    const ABOUT_LINT: &str =
        "Report what a tree's check file names that cannot work, without running anything";
    const LONG_ABOUT_LINT: &str = "Report what a tree's check file names that cannot work, without \
        running anything.\n\
        \n\
        Reads .swarmops/checks.toml at REV (default main) as check list reads it, or the files \
        below DIR with --dir, and looks at what each check names: a need that is no check of the \
        file, or is not of every stage the check is of (check run would refuse it); an input \
        pattern that matches no path of the tree (a pattern that names a directory matches \
        nothing); a dir that is no directory of the tree. No fault is exit 0. A fault is \
        E_CHECK_FILE with details.reason lint, the first fault's line and key, and every fault, \
        ordered by check, kind and value, in details.lint (at most 1,000, the rest counted); the \
        message counts them and names the first three. A file that does not read, or whose \
        checks need one another in a circle, is refused as check list refuses it. --dir reads \
        the host's files, follows no link and says vouched. Reads only: no identity, no lock, \
        nothing is run.";
    const ABOUT_PLAN: &str = "Say which checks a change needs, and why: a change in the store, a \
        workspace or a directory";
    const LONG_ABOUT_PLAN: &str = "Say which checks a change needs, and why: a change in the \
        store, a workspace or a directory.\n\
        \n\
        Each check of the tree the change lands comes with one state, run or not_applicable, and \
        the one reason, the first rule that holds: its definition or its stages are not those of \
        the check of the same name in the target's file (definition_changed), the plan could not \
        tell (widened; so is a need that is no check of the file or of the stage asked), it \
        declares no inputs and a path changed (whole_tree), a changed path is one of its inputs \
        (input_changed), or none is (no_input_changed); a check that none of these runs, and \
        that a check that runs needs, runs too (needed, with needed_by). Nothing is run. HEAD \
        plans landing the changeset HEAD onto --target (default main) as land --dry-run plans \
        it, with --base and --key as land takes them: the tree it lands, the paths it changes, \
        and the checks of that tree's .swarmops/checks.toml, read as check list reads them; a \
        change that is already on the target, or whose --key landed, has no changed path. \
        Without HEAD, the workspace (--ws, --ws-path, else the one around the working directory) \
        plans its chain onto its target and adds the edits in its files, read as ws status reads \
        them: nothing is written and no store lock is taken, and an answer with edits says \
        vouched, since no changeset holds them. --dir DIR plans the files below DIR on this host \
        and opens no store: give the changed paths with --changed PATH, repeatable, and \
        --changed-from FILE (- is stdin), one path a line, or with --nul separated by NUL as git \
        diff --name-only -z writes them; both together are one list, and the answer says vouched.\
        \n\
        \n\
        A plan fails closed: what it cannot read or tell makes the checks run, never skip. With \
        no list of changed paths, an entry that is no repository path, a list cut at 16 MiB or \
        past 100,000 paths, more than 1,000 changed paths in a land check, a change that \
        conflicts, a check file that both the change and the target changed, or a sparse \
        workspace's edits off its prefixes, every check runs (widened) and widened_by says why. \
        A check whose definition is not the target's runs whatever its inputs say, so a change \
        that narrows its own inputs cannot skip itself; a target whose file does not read, and a \
        directory with a changed check file, change every definition. removed names the checks \
        the target's file defines that the tree planned for does not: a deleted check, a renamed \
        check's old name, a check moved out of the stage. A file that does not read is \
        E_CHECK_FILE, never an empty plan. --stage keeps the checks of one stage, --check only \
        the named ones, each of the stage, and the checks they need. It exits 0 whatever the \
        plan says. Reads only: no identity, no store lock.";
    const ABOUT_RUN: &str =
        "Run the checks of one stage of a clean workspace, or of a directory with --dir";
    const LONG_ABOUT_RUN: &str = "Run the checks of one stage of a clean workspace, or of a \
        directory with --dir.\n\
        \n\
        Runs the checks of STAGE (default before-land) that .swarmops/checks.toml names, or the \
        one check default of .swarmops/workspaces.json's check.argv, or only the NAMEs given \
        (each of the stage), one at a time, each after the checks it needs (needs) and otherwise \
        in name order: each with no shell and no stdin, in its own process group, under its \
        timeout_s, in its dir. A named check brings the checks it needs, and a need that is no \
        check of the stage refuses the run (E_CHECK_FILE). Every selected check runs, whatever \
        an earlier one did, except a check whose need did not pass: it is skipped (and says \
        which need), unless it says always. One envelope names each outcome: passed, failed, \
        timed_out, not_started, cancelled, not_run or skipped. A run where any check did not \
        pass is E_CHECK_FAILED, its details.run the whole result. A check gets the \
        SWARMOPS_CHECK_* variables, HOME, LANG, LC_ALL, LC_CTYPE, LOGNAME, PATH, TMPDIR, TZ and \
        USER of your environment, and the variables --pass names; nothing else (the check \
        default keeps your whole environment). Its output goes to a log with a time on every \
        line, which check log reads. Once it has ended, the findings it wrote as JSON lines to \
        SWARMOPS_CHECK_REPORT, and those of the JUnit and SARIF reports its definition declares \
        that this run wrote, come with its outcome, at most 10,000 a run, the rest counted; they \
        change no outcome.\n\
        \n\
        The workspace form (--ws, --ws-path, else the workspace around the working directory) \
        needs a clean workspace: no edits, not rebasing, not stale. It reads the check file from \
        the store at the changeset the files stand for, holds the workspace's lock while the \
        checks run, and never writes the store; its runs are kept in .swarmws/check-runs/. --dir \
        DIR runs the checks of the files below DIR as they are, opens no store, and says \
        vouched: its runs are kept below SWARMOPS_CHECK_RUNS_DIR, else the state directory's \
        swarmops/check-runs; the newest 20 of each are kept. SIGINT, SIGTERM and SIGHUP kill the \
        running check's process group and end the run. No identity.\n\
        \n\
        A check that names a group (group in its table: name, scope host, wait_s) takes the \
        group's lock on this host before it starts, waits for another run's hold on it up to \
        wait_s seconds (default 900, at most 86,400; 0 tries once), and holds it until the check \
        has ended and its process group is gone: the check's processes hold it too, so a runner \
        that is killed leaves the group held while the check lives. The lock is the file \
        NAME.lock in DIR, DIR being --group-locks, else SWARMOPS_CHECK_GROUP_LOCKS_DIR \
        (absolute; a directory the host's operator makes, never a default, so that accounts \
        share one); a run with a check that names a group and no such directory is E_INVALID_ARG \
        (group_locks_dir) before anything starts. A check whose wait ran out is not_started with \
        the reason group: no process and no log, and the run goes on with the next check. A \
        check whose dir is missing waits for nothing. In a workspace the wait is inside the \
        workspace's lock, which a signal ends.\n\
        \n\
        --shadow runs every check as it would be run and makes a plan of the change first, as \
        check plan does, so that misses can be counted before a plan is ever honoured: nothing \
        is skipped because of it, and no outcome and no exit status changes. Each check's result \
        and run line say what the plan said of it (plan, plan_reason), the answer's would_skip \
        names the checks the plan would have skipped in run order and misses those of them that \
        failed, timed out, or could not start for their program or their directory; a held \
        group, a full disk, a stop and a failed need are no misses. A workspace plans the change \
        its chain makes and its edits; --dir DIR takes the changed paths from --changed PATH and \
        --changed-from FILE (- is stdin; --nul for NUL-separated entries), which need --shadow, \
        and with none given the plan is widened and every check is run. A plan that cannot be \
        made, or a file of paths that cannot be read, stops no check: it is in the answer's \
        plan_error and on stderr, and every check is run (plan_reason widened). A plan that \
        knows the changed paths writes them, sorted, to the file changed in the run's directory, \
        and each check's SWARMOPS_CHECK_CHANGED names it; otherwise the variable is empty and a \
        check takes the whole tree as changed.\n\
        \n\
        Each check the run reaches appends one run line, a JSON object of diagnostics (its name, \
        run, stage, tree, wait, duration, outcome and, on Linux, sampled peak memory), to \
        run-lines.jsonl in the directory --run-lines names, else SWARMOPS_CHECK_RUN_LINES_DIR, \
        else beside the runs kept; nothing decides from it, and a line that cannot be written is \
        a warning on stderr.";
    const LONG_ABOUT_RUNS: &str = "List the run lines of a workspace's or a directory's checks, \
        newest first.\n\
        \n\
        Each check a run of check run reaches leaves one run line on the host that ran it: its \
        name, run, stage and tree, how long it waited and ran, how it ended and, on Linux, its \
        sampled peak memory. This reads the lines of the workspace (--ws, --ws-path, else the \
        one around the working directory) from its .swarmws/check-runs/, or those beside the \
        runs of the directory --dir names, or the lines in the directory --run-lines names, else \
        SWARMOPS_CHECK_RUN_LINES_DIR, whatever wrote them there. It gives those that match every \
        filter given (--check and --outcome may be given several times), newest first by the \
        time each check started, at most --limit of them, with a cursor when more match: pass it \
        back as --cursor, with the same filters, for the page after. A line that does not read \
        is passed over and counted in skipped. The lines are diagnostics, appended unsynced: \
        nothing decides from them. Reads only: no identity, no lock, nothing written, no store \
        operation.\n\
        \n\
        --selection[=WHICH] keeps the lines of shadow runs (check run --shadow) and counts them: \
        WHICH is all (the default), would_skip (those the plan would have skipped) or misses \
        (those of them that failed, timed out, or could not start for their program or \
        directory). The answer's selection holds the counts of every shadow line the other \
        filters take, whatever WHICH, the cursor and the limit are, in total and for each check \
        (the 1,000 smallest names, the rest counted in checks_omitted): lines read, not distinct \
        keys.";
    const ABOUT_LOG: &str =
        "Read a check's log of a run, or with --failed the logs of its checks that did not pass";
    const LONG_ABOUT_LOG: &str = "Read a check's log of a run, or with --failed the logs of its \
        checks that did not pass.\n\
        \n\
        The run is --run RUN, else the newest run that ran CHECK (with --follow, the newest \
        still running first), of the workspace (--ws, --ws-path, else the one around the working \
        directory) or of the directory --dir names, on this host. Gives the log's last --tail \
        lines, each with its number, its time since the check's start, its stream (out, err, run \
        for the runner's own lines, or other) and its text, and whether the log ended and how: \
        end, with the check's outcome, or runner_gone. With --follow it then prints one envelope \
        a line for each batch of lines the check writes, looking again every --interval-ms, and \
        ends with the envelope that holds the log's end, exit 0; --human prints the lines as the \
        log holds them. Reads only: no identity, nothing written, no store operation.\n\
        \n\
        --failed, in place of CHECK, reads the log of every check that did not pass in the run \
        --run names, else in the newest run: the first one's log is the answer, as check log \
        gives it for that check, failed names all of them in run order, and more holds the logs \
        of the others, each its last --tail lines; at most 20 logs and 100,000 lines, the rest \
        counted in logs_omitted. A run with one failed check answers that log alone. A run where \
        none failed is E_INVALID_ARG. --human prints the logs one after another, a line ==> NAME \
        <== before each when there are several. --run-lines DIR, with --run, finds the run \
        through the run lines in DIR instead of a workspace or --dir: its line names where the \
        run was kept.";
    const HELP_LOG_RUN: &str =
        "The run, by its id (default: the newest that ran CHECK, or with --failed the newest)";

    const SUBCOMMANDS: [&str; 6] = ["list", "lint", "plan", "run", "runs", "log"];

    fn list_from(matches: &mut ::clap::ArgMatches) -> CheckCommand {
        CheckCommand::List {
            rev: matches.remove_one("rev"),
            dir: matches.remove_one("dir"),
            stage: matches.remove_one("stage"),
        }
    }

    fn list_update(command: &mut CheckCommand, matches: &mut ::clap::ArgMatches) {
        let CheckCommand::List { rev, dir, stage } = command else {
            return;
        };
        if matches.contains_id("rev") {
            *rev = matches.remove_one("rev");
        }
        if matches.contains_id("dir") {
            *dir = matches.remove_one("dir");
        }
        if matches.contains_id("stage") {
            *stage = matches.remove_one("stage");
        }
    }

    fn list_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("list");
        let members = ["rev", "dir", "stage"];
        let group = ::clap::ArgGroup::new("List").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset whose tree's checks to list")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Read the check file below DIR on this host, not from the store")
            .long("dir")
            .value_name("DIR")
            .conflicts_with("rev");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("stage")
            .value_name("STAGE")
            .value_parser(::clap::value_parser!(StageArg))
            .action(::clap::ArgAction::Set)
            .help("List only the checks of this stage")
            .long("stage")
            .value_name("STAGE");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("List the checks REV's tree describes, or those of a directory with --dir")
            .long_about(LONG_ABOUT_LIST)
    }

    fn lint_from(matches: &mut ::clap::ArgMatches) -> CheckCommand {
        CheckCommand::Lint {
            rev: matches.remove_one("rev"),
            dir: matches.remove_one("dir"),
        }
    }

    fn lint_update(command: &mut CheckCommand, matches: &mut ::clap::ArgMatches) {
        let CheckCommand::Lint { rev, dir } = command else {
            return;
        };
        if matches.contains_id("rev") {
            *rev = matches.remove_one("rev");
        }
        if matches.contains_id("dir") {
            *dir = matches.remove_one("dir");
        }
    }

    fn lint_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("lint");
        let members = ["rev", "dir"];
        let group = ::clap::ArgGroup::new("Lint").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("rev")
            .value_name("REV")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The changeset whose tree's checks to lint")
            .value_name("REV");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Read the check file and the tree below DIR on this host, not from the store")
            .long("dir")
            .value_name("DIR")
            .conflicts_with("rev");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_LINT).long_about(LONG_ABOUT_LINT)
    }

    fn plan_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("plan");
        let command = __clap_support::args::<Box<PlanArgs>>(command, update);
        command.about(ABOUT_PLAN).long_about(LONG_ABOUT_PLAN)
    }

    fn default_run_stage() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| __clap_support::name_of::<StageArg>(&StageArg::BeforeLand))
    }

    fn run_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<CheckCommand, ::clap::Error> {
        Ok(CheckCommand::Run {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            dir: matches.remove_one("dir"),
            stage: __clap_support::required(matches, "stage")?,
            pass: __clap_support::many(matches, "pass"),
            run_lines: matches.remove_one("run_lines"),
            group_locks: matches.remove_one("group_locks"),
            shadow: __clap_support::required(matches, "shadow")?,
            changed: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            names: __clap_support::many(matches, "names"),
        })
    }

    fn run_update(
        command: &mut CheckCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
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
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("dir") {
            *dir = matches.remove_one("dir");
        }
        if matches.contains_id("stage") {
            *stage = __clap_support::required(matches, "stage")?;
        }
        if matches.contains_id("pass") {
            *pass = __clap_support::many(matches, "pass");
        }
        if matches.contains_id("run_lines") {
            *run_lines = matches.remove_one("run_lines");
        }
        if matches.contains_id("group_locks") {
            *group_locks = matches.remove_one("group_locks");
        }
        if matches.contains_id("shadow") {
            *shadow = __clap_support::required(matches, "shadow")?;
        }
        ::clap::FromArgMatches::update_from_arg_matches_mut(changed, matches)?;
        if matches.contains_id("names") {
            *names = __clap_support::many(matches, "names");
        }
        Ok(())
    }

    fn run_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("run");
        let group = ::clap::ArgGroup::new("Run").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Run the checks of the files below DIR on this host, as they are")
            .long("dir")
            .value_name("DIR")
            .conflicts_with_all(["name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("stage")
            .value_name("STAGE")
            .required(false)
            .value_parser(::clap::value_parser!(StageArg))
            .action(::clap::ArgAction::Set)
            .help("The stage whose checks to run")
            .long("stage")
            .value_name("STAGE")
            .default_value(default_run_stage());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("pass")
            .value_name("PASS")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("A variable of your environment the checks also get; repeatable")
            .long("pass")
            .value_name("NAME");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("run_lines")
            .value_name("RUN_LINES")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Append the run lines to run-lines.jsonl in DIR, not beside the runs")
            .long("run-lines")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("group_locks")
            .value_name("GROUP_LOCKS")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Take the locks of the checks' groups in DIR, which the host's operator makes")
            .long("group-locks")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("shadow")
            .value_name("SHADOW")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Run every check as usual and record beside each what a plan of the change says")
            .long("shadow");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<ChangedArgs>(command, update);
        let arg = ::clap::Arg::new("names")
            .value_name("NAMES")
            .num_args(1..)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only these checks, each of the stage")
            .value_name("NAME");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_RUN).long_about(LONG_ABOUT_RUN)
    }

    fn runs_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("runs");
        let command = __clap_support::args::<Box<RunsArgs>>(command, update);
        command
            .about("List the run lines of a workspace's or a directory's checks, newest first")
            .long_about(LONG_ABOUT_RUNS)
    }

    fn default_log_tail() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_CHECK_LOG_TAIL))
    }

    fn default_log_interval_ms() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| u64::to_string(&200))
    }

    fn log_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<CheckCommand, ::clap::Error> {
        Ok(CheckCommand::Log {
            at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
            dir: matches.remove_one("dir"),
            check: matches.remove_one("check"),
            failed: __clap_support::required(matches, "failed")?,
            run_lines: matches.remove_one("run_lines"),
            run: matches.remove_one("run"),
            tail: __clap_support::required(matches, "tail")?,
            follow: __clap_support::required(matches, "follow")?,
            interval_ms: __clap_support::required(matches, "interval_ms")?,
        })
    }

    fn log_update(
        command: &mut CheckCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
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
            return Ok(());
        };
        ::clap::FromArgMatches::update_from_arg_matches_mut(at, matches)?;
        if matches.contains_id("dir") {
            *dir = matches.remove_one("dir");
        }
        if matches.contains_id("check") {
            *check = matches.remove_one("check");
        }
        if matches.contains_id("failed") {
            *failed = __clap_support::required(matches, "failed")?;
        }
        if matches.contains_id("run_lines") {
            *run_lines = matches.remove_one("run_lines");
        }
        if matches.contains_id("run") {
            *run = matches.remove_one("run");
        }
        if matches.contains_id("tail") {
            *tail = __clap_support::required(matches, "tail")?;
        }
        if matches.contains_id("follow") {
            *follow = __clap_support::required(matches, "follow")?;
        }
        if matches.contains_id("interval_ms") {
            *interval_ms = __clap_support::required(matches, "interval_ms")?;
        }
        Ok(())
    }

    fn log_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("log");
        let group = ::clap::ArgGroup::new("Log").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Read a run of the checks of DIR on this host, as check run --dir kept it")
            .long("dir")
            .value_name("DIR")
            .conflicts_with_all(["name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("check")
            .value_name("CHECK")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The check whose log to read")
            .value_name("CHECK")
            .required_unless_present("failed")
            .conflicts_with("failed");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("failed")
            .value_name("FAILED")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Read the logs of the checks of the run that did not pass, in place of CHECK's")
            .long("failed")
            .conflicts_with("follow");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("run_lines")
            .value_name("RUN_LINES")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Find the run through the run lines in DIR, which name where it was kept")
            .long("run-lines")
            .value_name("DIR")
            .requires("run")
            .conflicts_with_all(["name", "ws_path", "dir"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("run")
            .value_name("RUN")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_LOG_RUN)
            .long("run")
            .value_name("RUN");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("tail")
            .value_name("TAIL")
            .required(false)
            .value_parser(clap::builder::RangedU64ValueParser::<usize>::new().range(1..=100_000))
            .action(::clap::ArgAction::Set)
            .help("The most lines to give first, the last ones; with --failed, of each log")
            .long("tail")
            .value_name("N")
            .default_value(default_log_tail());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("follow")
            .value_name("FOLLOW")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Then print the lines the check writes as it writes them, until its log ends")
            .long("follow");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("interval_ms")
            .value_name("INTERVAL_MS")
            .required(false)
            .value_parser(clap::value_parser!(u64).range(1..))
            .action(::clap::ArgAction::Set)
            .help("With --follow: how many milliseconds to wait before looking again")
            .long("interval-ms")
            .value_name("N")
            .default_value(default_log_interval_ms())
            .requires("follow");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_LOG).long_about(LONG_ABOUT_LOG)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(list_command(update))
            .subcommand(lint_command(update))
            .subcommand(plan_command(update))
            .subcommand(run_command(update))
            .subcommand(runs_command(update))
            .subcommand(log_command(update))
            .about("`check`'s operations (M30)")
            .long_about(None)
    }

    fn own_name(command: &CheckCommand) -> &'static str {
        match command {
            CheckCommand::List { .. } => "list",
            CheckCommand::Lint { .. } => "lint",
            CheckCommand::Plan(_) => "plan",
            CheckCommand::Run { .. } => "run",
            CheckCommand::Runs(_) => "runs",
            CheckCommand::Log { .. } => "log",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for CheckCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "list" => Ok(list_from(matches)),
                "lint" => Ok(lint_from(matches)),
                "plan" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Plan),
                "run" => run_from(matches),
                "runs" => ::clap::FromArgMatches::from_arg_matches_mut(matches).map(Self::Runs),
                "log" => log_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::List { .. } => list_update(self, matches),
                Self::Lint { .. } => lint_update(self, matches),
                Self::Plan(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Run { .. } => run_update(self, matches)?,
                Self::Runs(inner) => {
                    ::clap::FromArgMatches::update_from_arg_matches_mut(inner, matches)?
                }
                Self::Log { .. } => log_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for CheckCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// What `check runs` takes: where the lines are, the filters, and the page. Boxed in its
/// command, so that the commands stay of one size.
#[derive(Debug)]
pub struct RunsArgs {
    pub at: WsAt,
    /// Read the lines beside the runs of the checks of DIR on this host.
    pub dir: Option<PathBuf>,
    /// Read the lines in DIR, whatever run wrote them there.
    pub run_lines: Option<PathBuf>,
    /// Only the lines of this check; repeatable.
    pub checks: Vec<String>,
    /// Only the lines of the tree whose id starts with these 12 to 64 hex digits.
    pub tree: Option<String>,
    /// Only the lines that ended this way; repeatable.
    pub outcomes: Vec<OutcomeArg>,
    /// Only the lines of this run, by its id.
    pub run: Option<String>,
    /// Only the checks that started at or after this time, in Unix milliseconds.
    pub since: Option<u64>,
    /// Only the checks that started before this time, in Unix milliseconds.
    pub until: Option<u64>,
    /// List the lines of shadow runs only and count them: all (the default), would_skip, misses.
    pub selection: Option<SelectionArg>,
    /// The most lines to list, 1 to 1,000.
    pub limit: usize,
    /// Resume a list: the previous page's cursor, exactly as it was returned.
    pub cursor: Option<String>,
}

const _: () = {
    const ABOUT: &str = "What `check runs` takes: where the lines are, the filters, and the page. \
        Boxed in its command, so that the commands stay of one size";
    const HELP_SELECTION: &str =
        "List the lines of shadow runs only and count them: all (the default), would_skip, misses";

    fn default_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_CHECK_RUNS_LIMIT))
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let group = ::clap::ArgGroup::new("RunsArgs").multiple(true);
        let command = command.group(group);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Read the lines beside the runs of the checks of DIR on this host")
            .long("dir")
            .value_name("DIR")
            .conflicts_with_all(["name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("run_lines")
            .value_name("RUN_LINES")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Read the lines in DIR, whatever run wrote them there")
            .long("run-lines")
            .value_name("DIR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("checks")
            .value_name("CHECKS")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only the lines of this check; repeatable")
            .long("check")
            .value_name("NAME");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("tree")
            .value_name("TREE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Only the lines of the tree whose id starts with these 12 to 64 hex digits")
            .long("tree")
            .value_name("TREE");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("outcomes")
            .value_name("OUTCOMES")
            .value_parser(::clap::value_parser!(OutcomeArg))
            .action(::clap::ArgAction::Append)
            .help("Only the lines that ended this way; repeatable")
            .long("outcome")
            .value_name("OUTCOME");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("run")
            .value_name("RUN")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Only the lines of this run, by its id")
            .long("run")
            .value_name("RUN");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("since")
            .value_name("SINCE")
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("Only the checks that started at or after this time, in Unix milliseconds")
            .long("since")
            .value_name("MS");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("until")
            .value_name("UNTIL")
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help("Only the checks that started before this time, in Unix milliseconds")
            .long("until")
            .value_name("MS");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("selection")
            .value_name("SELECTION")
            .value_parser(::clap::value_parser!(SelectionArg))
            .action(::clap::ArgAction::Set)
            .help(HELP_SELECTION)
            .long("selection")
            .value_name("WHICH")
            .num_args(0..=1)
            .default_missing_value("all");
        let command = __clap_support::arg(command, arg, update);
        augment_2(command, update)
    }

    fn augment_2(command: ::clap::Command, update: bool) -> ::clap::Command {
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most lines to list, 1 to 1,000")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("cursor")
            .value_name("CURSOR")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("Resume a list: the previous page's cursor, exactly as it was returned")
            .long("cursor");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT).long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for RunsArgs {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
                dir: matches.remove_one("dir"),
                run_lines: matches.remove_one("run_lines"),
                checks: __clap_support::many(matches, "checks"),
                tree: matches.remove_one("tree"),
                outcomes: __clap_support::many(matches, "outcomes"),
                run: matches.remove_one("run"),
                since: matches.remove_one("since"),
                until: matches.remove_one("until"),
                selection: matches.remove_one("selection"),
                limit: __clap_support::required(matches, "limit")?,
                cursor: matches.remove_one("cursor"),
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            ::clap::FromArgMatches::update_from_arg_matches_mut(&mut self.at, matches)?;
            if matches.contains_id("dir") {
                self.dir = matches.remove_one("dir");
            }
            if matches.contains_id("run_lines") {
                self.run_lines = matches.remove_one("run_lines");
            }
            if matches.contains_id("checks") {
                self.checks = __clap_support::many(matches, "checks");
            }
            if matches.contains_id("tree") {
                self.tree = matches.remove_one("tree");
            }
            if matches.contains_id("outcomes") {
                self.outcomes = __clap_support::many(matches, "outcomes");
            }
            if matches.contains_id("run") {
                self.run = matches.remove_one("run");
            }
            if matches.contains_id("since") {
                self.since = matches.remove_one("since");
            }
            if matches.contains_id("until") {
                self.until = matches.remove_one("until");
            }
            if matches.contains_id("selection") {
                self.selection = matches.remove_one("selection");
            }
            if matches.contains_id("limit") {
                self.limit = __clap_support::required(matches, "limit")?;
            }
            if matches.contains_id("cursor") {
                self.cursor = matches.remove_one("cursor");
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for RunsArgs {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("RunsArgs"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// What `check plan` takes: the change, where it is, and the checks asked for. Boxed in its
/// command, so that the commands stay of one size.
#[derive(Debug)]
pub struct PlanArgs {
    /// The changeset to plan landing: the change's head. Without it, the workspace or --dir.
    pub head: Option<String>,
    pub at: WsAt,
    /// Plan the files below DIR on this host, with the changed paths you give.
    pub dir: Option<PathBuf>,
    /// Where the change starts: a first-parent ancestor of HEAD (default: the merge base of HEAD
    /// and the target's head, along first parents).
    pub base: Option<String>,
    /// The ref the change would land on: main (the default), a release ref such as release/1.0,
    /// and in a FORMAT 2 store a branch (feature/x).
    pub target: Option<String>,
    /// The change's land key, as land --key: a change the target holds a land of with it is
    /// replayed, and needs no check.
    pub key: Option<String>,
    /// Only the checks of this stage.
    pub stage: Option<StageArg>,
    /// Only this check, which must be of the stage; repeatable.
    pub checks: Vec<String>,
    pub changed: ChangedArgs,
    /// Force all selected checks to run, regardless of change detection.
    pub force_all: bool,
}

const _: () = {
    const ABOUT: &str = "What `check plan` takes: the change, where it is, and the checks asked \
        for. Boxed in its command, so that the commands stay of one size";
    const HELP_HEAD: &str =
        "The changeset to plan landing: the change's head. Without it, the workspace or --dir";
    const HELP_BASE: &str = "Where the change starts: a first-parent ancestor of HEAD (default: \
        the merge base of HEAD and the target's head, along first parents)";
    const HELP_TARGET: &str = "The ref the change would land on: main (the default), a release ref \
        such as release/1.0, and in a FORMAT 2 store a branch (feature/x)";
    const HELP_KEY: &str = "The change's land key, as land --key: a change the target holds a land \
        of with it is replayed, and needs no check";

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let group = ::clap::ArgGroup::new("PlanArgs").multiple(true);
        let command = command.group(group);
        let arg = ::clap::Arg::new("head")
            .value_name("HEAD")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_HEAD)
            .value_name("HEAD")
            .conflicts_with_all(["dir", "name", "ws_path", "changed", "changed_from"]);
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<WsAt>(command, update);
        let arg = ::clap::Arg::new("dir")
            .value_name("DIR")
            .value_parser(utf8_path_arg())
            .action(::clap::ArgAction::Set)
            .help("Plan the files below DIR on this host, with the changed paths you give")
            .long("dir")
            .value_name("DIR")
            .conflicts_with_all(["head", "name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("base")
            .value_name("BASE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_BASE)
            .long("base")
            .value_name("REV")
            .requires("head")
            .conflicts_with_all(["dir", "name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("target")
            .value_name("TARGET")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_TARGET)
            .long("target")
            .value_name("REF")
            .requires("head")
            .conflicts_with_all(["dir", "name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("key")
            .value_name("KEY")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_KEY)
            .long("key")
            .value_name("KEY")
            .requires("head")
            .conflicts_with_all(["dir", "name", "ws_path"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("stage")
            .value_name("STAGE")
            .value_parser(::clap::value_parser!(StageArg))
            .action(::clap::ArgAction::Set)
            .help("Only the checks of this stage")
            .long("stage")
            .value_name("STAGE");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("checks")
            .value_name("CHECKS")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("Only this check, which must be of the stage; repeatable")
            .long("check")
            .value_name("NAME");
        let command = __clap_support::arg(command, arg, update);
        let command = __clap_support::args::<ChangedArgs>(command, update);
        let arg = ::clap::Arg::new("force_all")
            .value_name("FORCE_ALL")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Force all selected checks to run, regardless of change detection")
            .long("force-all");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT).long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for PlanArgs {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                head: matches.remove_one("head"),
                at: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
                dir: matches.remove_one("dir"),
                base: matches.remove_one("base"),
                target: matches.remove_one("target"),
                key: matches.remove_one("key"),
                stage: matches.remove_one("stage"),
                checks: __clap_support::many(matches, "checks"),
                changed: ::clap::FromArgMatches::from_arg_matches_mut(matches)?,
                force_all: __clap_support::required(matches, "force_all")?,
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("head") {
                self.head = matches.remove_one("head");
            }
            ::clap::FromArgMatches::update_from_arg_matches_mut(&mut self.at, matches)?;
            if matches.contains_id("dir") {
                self.dir = matches.remove_one("dir");
            }
            if matches.contains_id("base") {
                self.base = matches.remove_one("base");
            }
            if matches.contains_id("target") {
                self.target = matches.remove_one("target");
            }
            if matches.contains_id("key") {
                self.key = matches.remove_one("key");
            }
            if matches.contains_id("stage") {
                self.stage = matches.remove_one("stage");
            }
            if matches.contains_id("checks") {
                self.checks = __clap_support::many(matches, "checks");
            }
            ::clap::FromArgMatches::update_from_arg_matches_mut(&mut self.changed, matches)?;
            if matches.contains_id("force_all") {
                self.force_all = __clap_support::required(matches, "force_all")?;
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for PlanArgs {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("PlanArgs"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

/// The changed paths of a directory, as `check plan --dir` and `check run --dir --shadow` take
/// them: given one by one and read from a file of lines or of NUL-separated entries.
#[derive(Debug, Clone, Default)]
pub struct ChangedArgs {
    /// A changed path; repeatable. With --dir. List both the old and the new name of a renamed
    /// path (git diff --name-only --no-renames does): a check that reads the old name would
    /// otherwise be not applicable.
    pub changed: Vec<String>,
    /// A file of changed paths, one a line; - is stdin. With --dir.
    pub changed_from: Option<String>,
    /// The entries of --changed-from are separated by NUL, not by a newline.
    pub nul: bool,
}

const _: () = {
    const ABOUT: &str = "The changed paths of a directory, as `check plan --dir` and `check run \
        --dir --shadow` take them: given one by one and read from a file of lines or of \
        NUL-separated entries";
    const HELP_CHANGED: &str = "A changed path; repeatable. With --dir. List both the old and the \
        new name of a renamed path (git diff --name-only --no-renames does): a check that reads \
        the old name would otherwise be not applicable";

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        let members = ["changed", "changed_from", "nul"];
        let group = ::clap::ArgGroup::new("ChangedArgs")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("changed")
            .value_name("CHANGED")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help(HELP_CHANGED)
            .long("changed")
            .value_name("PATH")
            .requires("dir");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("changed_from")
            .value_name("CHANGED_FROM")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("A file of changed paths, one a line; - is stdin. With --dir")
            .long("changed-from")
            .value_name("FILE")
            .requires("dir");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("nul")
            .value_name("NUL")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("The entries of --changed-from are separated by NUL, not by a newline")
            .long("nul")
            .requires("changed_from");
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT).long_about(None)
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for ChangedArgs {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Ok(Self {
                changed: __clap_support::many(matches, "changed"),
                changed_from: matches.remove_one("changed_from"),
                nul: __clap_support::required(matches, "nul")?,
            })
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            if matches.contains_id("changed") {
                self.changed = __clap_support::many(matches, "changed");
            }
            if matches.contains_id("changed_from") {
                self.changed_from = matches.remove_one("changed_from");
            }
            if matches.contains_id("nul") {
                self.nul = __clap_support::required(matches, "nul")?;
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Args for ChangedArgs {
        fn group_id() -> Option<::clap::Id> {
            Some(::clap::Id::from("ChangedArgs"))
        }

        fn augment_args(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_args_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }
    }
};

impl ChangedArgs {
    /// Whether any of the three was given.
    pub fn given(&self) -> bool {
        !self.changed.is_empty() || self.changed_from.is_some() || self.nul
    }
}

/// `remote`'s operations.
#[derive(Debug)]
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
        branch: Option<String>,
        /// The forge the remote lives on: github, forgejo or gitea. Comes with --api.
        forge: Option<ForgeArg>,
        /// The base address of the forge's API: https, or http to a loopback address, with no
        /// user part, query or fragment. Comes with --forge.
        api: Option<String>,
        /// The environment variable that holds a token for the remote, by its name.
        token_env: Option<String>,
        /// The file that holds the token of the forge's API, by an absolute path. Needs --forge.
        token_file: Option<String>,
        /// A class of content the import of the remote's commits may drop or normalize.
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
        forge: Option<ForgeArg>,
        /// The base address of the forge's API: https, or http to a loopback address, with no
        /// user part, query or fragment. Comes with --forge.
        api: Option<String>,
        /// Forget the remote's forge and API address.
        no_forge: bool,
        /// The environment variable that holds the remote's token, by its name.
        token_env: Option<String>,
        /// The file that holds the token of the forge's API, by an absolute path.
        token_file: Option<String>,
        /// Forget the remote's token variable or token file.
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

const _: () = {
    const LONG_ABOUT_ADD: &str = "Record a git remote in the store.\n\
        \n\
        The name is 1 to 63 lowercase letters, digits, dots, underscores and dashes, starting \
        with a letter or a digit, not ending in a dot, and not status. Without --branch the \
        remote is asked for its default branch (a network call); an empty remote gives main, \
        with a warning. The store holds no credential: --token-env records a variable's name, \
        and an https remote without one goes with the login kept for its host, if any (auth \
        login). A URL holding a password is refused, and so is an http or https URL with a user \
        part, whatever the user is: a token there cannot be told from a name. An ssh URL keeps \
        its user. --forge (github, forgejo or gitea) and --api, which come together, record the \
        forge the remote lives on and the base address of its API: nothing is derived from the \
        URL, and no request is made. A remote that names none is a plain git remote. \
        --token-file names the file that holds the token of the forge's API, by an absolute \
        path; it needs --forge, is not opened here, and no git transfer reads it. A --token-env \
        variable serves both git and the forge's API. It needs no identity.";
    const HELP_ADD_API: &str = "The base address of the forge's API: https, or http to a loopback \
        address, with no user part, query or fragment. Comes with --forge";
    const HELP_ADD_TOKEN_FILE: &str =
        "The file that holds the token of the forge's API, by an absolute path. Needs --forge";
    const LONG_ABOUT_SET: &str = "Name, change or clear the forge a remote lives on, and its \
        token's source.\n\
        \n\
        --forge (github, forgejo or gitea) and --api, which come together, record the forge and \
        the base address of its API: https, or http to a loopback address, with no user part, \
        query or fragment, and at most 255 bytes. --no-forge forgets both, and the remote is a \
        plain git remote again. --token-env names the variable that holds the remote's token, or \
        --token-file the file, by an absolute path, in place of the source the remote names; \
        --no-token forgets it. A token file serves the forge's API alone, so it needs a forge; \
        the file is not opened here. Nothing else of the remote changes: its URL and its branch \
        are changed by remote remove and remote add, which also drop the mirror's refs of it. A \
        so:// remote takes no forge. No request is made. It needs no identity.";
    const HELP_SET_API: &str = "The base address of the forge's API: https, or http to a loopback \
        address, with no user part, query or fragment. Comes with --forge";

    const SUBCOMMANDS: [&str; 4] = ["add", "set", "remove", "list"];

    fn add_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<RemoteCommand, ::clap::Error> {
        Ok(RemoteCommand::Add {
            name: __clap_support::required(matches, "name")?,
            url: __clap_support::required(matches, "url")?,
            branch: matches.remove_one("branch"),
            forge: matches.remove_one("forge"),
            api: matches.remove_one("api"),
            token_env: matches.remove_one("token_env"),
            token_file: matches.remove_one("token_file"),
            lossy: __clap_support::many(matches, "lossy"),
        })
    }

    fn add_update(
        command: &mut RemoteCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let RemoteCommand::Add {
            name,
            url,
            branch,
            forge,
            api,
            token_env,
            token_file,
            lossy,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("url") {
            *url = __clap_support::required(matches, "url")?;
        }
        if matches.contains_id("branch") {
            *branch = matches.remove_one("branch");
        }
        if matches.contains_id("forge") {
            *forge = matches.remove_one("forge");
        }
        if matches.contains_id("api") {
            *api = matches.remove_one("api");
        }
        if matches.contains_id("token_env") {
            *token_env = matches.remove_one("token_env");
        }
        if matches.contains_id("token_file") {
            *token_file = matches.remove_one("token_file");
        }
        if matches.contains_id("lossy") {
            *lossy = __clap_support::many(matches, "lossy");
        }
        Ok(())
    }

    fn add_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("add");
        let members = [
            "name",
            "url",
            "branch",
            "forge",
            "api",
            "token_env",
            "token_file",
            "lossy",
        ];
        let group = ::clap::ArgGroup::new("Add").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote's name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("url")
            .value_name("URL")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote's URL: an https or ssh URL, or the scp form user@host:path");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("branch")
            .value_name("BRANCH")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote branch main follows (default: the remote's default branch)")
            .long("branch");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("forge")
            .value_name("FORGE")
            .value_parser(::clap::value_parser!(ForgeArg))
            .action(::clap::ArgAction::Set)
            .help("The forge the remote lives on: github, forgejo or gitea. Comes with --api")
            .long("forge")
            .value_name("KIND")
            .requires("api");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("api")
            .value_name("API")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_ADD_API)
            .long("api")
            .value_name("ADDRESS")
            .requires("forge");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("token_env")
            .value_name("TOKEN_ENV")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The environment variable that holds a token for the remote, by its name")
            .long("token-env")
            .value_name("VAR");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("token_file")
            .value_name("TOKEN_FILE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_ADD_TOKEN_FILE)
            .long("token-file")
            .value_name("PATH")
            .requires("forge")
            .conflicts_with("token_env");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("lossy")
            .value_name("LOSSY")
            .value_parser(::clap::value_parser!(LossyArg))
            .action(::clap::ArgAction::Append)
            .help("A class of content the import of the remote's commits may drop or normalize")
            .long("lossy")
            .value_name("CLASS");
        let command = __clap_support::arg(command, arg, update);
        add_command_2(command)
    }

    fn add_command_2(command: ::clap::Command) -> ::clap::Command {
        command
            .about("Record a git remote in the store")
            .long_about(LONG_ABOUT_ADD)
    }

    fn set_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<RemoteCommand, ::clap::Error> {
        Ok(RemoteCommand::Set {
            name: __clap_support::required(matches, "name")?,
            forge: matches.remove_one("forge"),
            api: matches.remove_one("api"),
            no_forge: __clap_support::required(matches, "no_forge")?,
            token_env: matches.remove_one("token_env"),
            token_file: matches.remove_one("token_file"),
            no_token: __clap_support::required(matches, "no_token")?,
        })
    }

    fn set_update(
        command: &mut RemoteCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let RemoteCommand::Set {
            name,
            forge,
            api,
            no_forge,
            token_env,
            token_file,
            no_token,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        if matches.contains_id("forge") {
            *forge = matches.remove_one("forge");
        }
        if matches.contains_id("api") {
            *api = matches.remove_one("api");
        }
        if matches.contains_id("no_forge") {
            *no_forge = __clap_support::required(matches, "no_forge")?;
        }
        if matches.contains_id("token_env") {
            *token_env = matches.remove_one("token_env");
        }
        if matches.contains_id("token_file") {
            *token_file = matches.remove_one("token_file");
        }
        if matches.contains_id("no_token") {
            *no_token = __clap_support::required(matches, "no_token")?;
        }
        Ok(())
    }

    fn set_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("set");
        let members = [
            "name",
            "forge",
            "api",
            "no_forge",
            "token_env",
            "token_file",
            "no_token",
        ];
        let group = ::clap::ArgGroup::new("Set").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote's name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("forge")
            .value_name("FORGE")
            .value_parser(::clap::value_parser!(ForgeArg))
            .action(::clap::ArgAction::Set)
            .help("The forge the remote lives on: github, forgejo or gitea. Comes with --api")
            .long("forge")
            .value_name("KIND")
            .requires("api")
            .conflicts_with("no_forge");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("api")
            .value_name("API")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help(HELP_SET_API)
            .long("api")
            .value_name("ADDRESS")
            .requires("forge")
            .conflicts_with("no_forge");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("no_forge")
            .value_name("NO_FORGE")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Forget the remote's forge and API address")
            .long("no-forge");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("token_env")
            .value_name("TOKEN_ENV")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The environment variable that holds the remote's token, by its name")
            .long("token-env")
            .value_name("VAR")
            .conflicts_with_all(["token_file", "no_token"]);
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("token_file")
            .value_name("TOKEN_FILE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The file that holds the token of the forge's API, by an absolute path")
            .long("token-file")
            .value_name("PATH")
            .conflicts_with("no_token");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("no_token")
            .value_name("NO_TOKEN")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Forget the remote's token variable or token file")
            .long("no-token");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Name, change or clear the forge a remote lives on, and its token's source")
            .long_about(LONG_ABOUT_SET)
    }

    fn remove_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<RemoteCommand, ::clap::Error> {
        Ok(RemoteCommand::Remove {
            name: __clap_support::required(matches, "name")?,
        })
    }

    fn remove_update(
        command: &mut RemoteCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let RemoteCommand::Remove { name } = command else {
            return Ok(());
        };
        if matches.contains_id("name") {
            *name = __clap_support::required(matches, "name")?;
        }
        Ok(())
    }

    fn remove_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("remove");
        let members = ["name"];
        let group = ::clap::ArgGroup::new("Remove").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("name")
            .value_name("NAME")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote's name");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Forget a git remote, and the mirror's refs of it; no changeset is removed")
            .long_about(None)
    }

    fn list_command() -> ::clap::Command {
        ::clap::Command::new("list")
            .about("List the store's git remotes")
            .long_about(None)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(add_command(update))
            .subcommand(set_command(update))
            .subcommand(remove_command(update))
            .subcommand(list_command())
            .about("`remote`'s operations")
            .long_about(None)
    }

    fn own_name(command: &RemoteCommand) -> &'static str {
        match command {
            RemoteCommand::Add { .. } => "add",
            RemoteCommand::Set { .. } => "set",
            RemoteCommand::Remove { .. } => "remove",
            RemoteCommand::List => "list",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for RemoteCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "add" => add_from(matches),
                "set" => set_from(matches),
                "remove" => remove_from(matches),
                "list" => Ok(Self::List),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Add { .. } => add_update(self, matches)?,
                Self::Set { .. } => set_update(self, matches)?,
                Self::Remove { .. } => remove_update(self, matches)?,
                Self::List => {}
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for RemoteCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// `auth`'s operations.
#[derive(Debug)]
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
    Login {
        /// Log in to GitHub (github.com).
        gh: bool,
        /// Read the token from stdin, and ask the provider for none.
        with_token: bool,
        /// A scope to ask the provider for (repeatable); repo when none is named.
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
    Logout {
        /// Log out of GitHub (github.com).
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
        operation: String,
    },
}

const _: () = {
    const LONG_ABOUT_LOGIN: &str = "Log in to a provider, and keep its token in your login file.\n\
        \n\
        --gh is GitHub, at github.com. Without --with-token it runs GitHub's device flow: it \
        prints a code and the page to enter it on (two lines on stderr), waits until you have \
        approved the code there, and keeps the token GitHub grants, with the scopes it names. \
        --scope names a scope to ask for and repeats; none asks for repo, which does not cover a \
        push that changes a workflow file (add --scope repo --scope workflow). The requests are \
        made by your curl (SWARMOPS_CURL by an absolute path, else the first on PATH), to \
        github.com alone, in the name of the OAuth app whose client ID SWARMOPS_GH_CLIENT_ID \
        holds: this build has none of its own, and without the variable the login is \
        E_INVALID_ARG (details.reason client_id_unset). E_AUTH when GitHub refuses \
        (details.reason access_denied, expired_token, device_flow_disabled, bad_client_id, \
        expiring_token for a token that comes with a refresh token, unexpected_answer), and \
        E_REMOTE_UNREACHABLE (details.phase login) when it does not answer; nothing is kept then.\
        \n\
        \n\
        --with-token reads the token from stdin instead, and reaches no network: at most 1024 \
        visible ASCII characters, the white space around them dropped. No flag takes the token \
        itself, which a process list would show. The token is not checked with the provider.\n\
        \n\
        The login file is the one SWARMOPS_AUTH_FILE names by an absolute path, else \
        swarmops/auth.toml in your state directory ($XDG_STATE_HOME or ~/.local/state; on macOS \
        ~/Library/Application Support). It is made with mode 0600, in a directory made with mode \
        0700, and holds the token in plain text. A login for a host replaces the one the file \
        held for it (replaced). The result names the file and never holds the token. It uses no \
        store and needs no identity.\n\
        \n\
        clone, fetch, push, sync and remote add send the token to an https remote at that host \
        (or an http one, at a loopback address) which names no --token-env; a remote that names \
        a variable goes with the variable alone.";
    const LONG_ABOUT_STATUS: &str = "List the logins your login file holds, without their tokens.\n\
        \n\
        It reads the login file alone, and reaches no network: no token is checked with its \
        provider. No file is no logins. A login of a provider this build does not know is listed \
        too. A file that is a symbolic link, that its group or others can read or write, or that \
        is not a login file of this version is E_INVALID_ARG, with the file in details.auth_file.";
    const LONG_ABOUT_LOGOUT: &str = "Remove a provider's login from your login file.\n\
        \n\
        The token is forgotten here and not revoked at the provider: revoke it there if it may \
        have leaked. Removing a login the file does not hold succeeds (removed is false).";
    const LONG_ABOUT_GIT_CREDENTIAL: &str = "Answer git's credential-helper protocol from your \
        login file.\n\
        \n\
        For a plain git to use a login: git -c credential.helper='!so auth git-credential' push. \
        git adds the operation as the last word and writes its request on stdin, key=value lines \
        up to a blank line; at most 64 KiB are read. get prints two lines on stdout, \
        username=x-access-token and password= with the login's token, when the request's \
        protocol is https (or http to a loopback address) and its host is exactly a login's, \
        port included, of a provider this build knows. For anything else it prints nothing and \
        exits 0, and git asks its next helper. store, erase and any other word print nothing and \
        change nothing: a remote that refuses the token does not remove the login.\n\
        \n\
        It prints no envelope: stdout belongs to git. A login file that is refused, a request \
        that cannot be read and a command line it refuses have their envelope on stderr, with \
        its exit code, and nothing on stdout. It uses no store and needs no identity. No other \
        command prints a token.";

    const SUBCOMMANDS: [&str; 4] = ["login", "status", "logout", "git-credential"];

    fn login_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<AuthCommand, ::clap::Error> {
        Ok(AuthCommand::Login {
            gh: __clap_support::required(matches, "gh")?,
            with_token: __clap_support::required(matches, "with_token")?,
            scope: __clap_support::many(matches, "scope"),
        })
    }

    fn login_update(
        command: &mut AuthCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let AuthCommand::Login {
            gh,
            with_token,
            scope,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("gh") {
            *gh = __clap_support::required(matches, "gh")?;
        }
        if matches.contains_id("with_token") {
            *with_token = __clap_support::required(matches, "with_token")?;
        }
        if matches.contains_id("scope") {
            *scope = __clap_support::many(matches, "scope");
        }
        Ok(())
    }

    fn login_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("login");
        let members = ["gh", "with_token", "scope"];
        let group = ::clap::ArgGroup::new("Login").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("gh")
            .value_name("GH")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Log in to GitHub (github.com)")
            .long("gh");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("with_token")
            .value_name("WITH_TOKEN")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Read the token from stdin, and ask the provider for none")
            .long("with-token");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("scope")
            .value_name("SCOPE")
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Append)
            .help("A scope to ask the provider for (repeatable); repo when none is named")
            .long("scope")
            .value_name("SCOPE")
            .conflicts_with("with_token");
        let command = __clap_support::arg(command, arg, update);
        let group = ArgGroup::new("provider").required(true).args(["gh"]);
        command
            .about("Log in to a provider, and keep its token in your login file")
            .long_about(LONG_ABOUT_LOGIN)
            .group(group)
    }

    fn status_command() -> ::clap::Command {
        ::clap::Command::new("status")
            .about("List the logins your login file holds, without their tokens")
            .long_about(LONG_ABOUT_STATUS)
    }

    fn logout_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<AuthCommand, ::clap::Error> {
        Ok(AuthCommand::Logout {
            gh: __clap_support::required(matches, "gh")?,
        })
    }

    fn logout_update(
        command: &mut AuthCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let AuthCommand::Logout { gh } = command else {
            return Ok(());
        };
        if matches.contains_id("gh") {
            *gh = __clap_support::required(matches, "gh")?;
        }
        Ok(())
    }

    fn logout_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("logout");
        let group = ::clap::ArgGroup::new("Logout").multiple(true).args(["gh"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("gh")
            .value_name("GH")
            .required(false)
            .value_parser(::clap::value_parser!(bool))
            .action(::clap::ArgAction::SetTrue)
            .help("Log out of GitHub (github.com)")
            .long("gh");
        let command = __clap_support::arg(command, arg, update);
        let group = ArgGroup::new("provider").required(true).args(["gh"]);
        command
            .about("Remove a provider's login from your login file")
            .long_about(LONG_ABOUT_LOGOUT)
            .group(group)
    }

    fn git_credential_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<AuthCommand, ::clap::Error> {
        Ok(AuthCommand::GitCredential {
            operation: __clap_support::required(matches, "operation")?,
        })
    }

    fn git_credential_update(
        command: &mut AuthCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let AuthCommand::GitCredential { operation } = command else {
            return Ok(());
        };
        if matches.contains_id("operation") {
            *operation = __clap_support::required(matches, "operation")?;
        }
        Ok(())
    }

    fn git_credential_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("git-credential");
        let members = ["operation"];
        let group = ::clap::ArgGroup::new("GitCredential")
            .multiple(true)
            .args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("operation")
            .value_name("OPERATION")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The operation git names: get, store or erase")
            .value_name("OPERATION");
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Answer git's credential-helper protocol from your login file")
            .long_about(LONG_ABOUT_GIT_CREDENTIAL)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(login_command(update))
            .subcommand(status_command())
            .subcommand(logout_command(update))
            .subcommand(git_credential_command(update))
            .about("`auth`'s operations")
            .long_about(None)
    }

    fn own_name(command: &AuthCommand) -> &'static str {
        match command {
            AuthCommand::Login { .. } => "login",
            AuthCommand::Status => "status",
            AuthCommand::Logout { .. } => "logout",
            AuthCommand::GitCredential { .. } => "git-credential",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for AuthCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "login" => login_from(matches),
                "status" => Ok(Self::Status),
                "logout" => logout_from(matches),
                "git-credential" => git_credential_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Login { .. } => login_update(self, matches)?,
                Self::Logout { .. } => logout_update(self, matches)?,
                Self::GitCredential { .. } => git_credential_update(self, matches)?,
                Self::Status => {}
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for AuthCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// `sync`'s operation besides syncing.
#[derive(Debug)]
pub enum SyncCommand {
    /// Show how main and a git remote's followed branch stand, as the last fetch saw it.
    ///
    /// Offline: it reads the store and its mirror only, takes no lock and runs no git. A branch
    /// never fetched gives fetched false.
    Status {
        /// The remote, by its name.
        remote: String,
        /// The most unpublished changesets to list.
        limit: usize,
    },
}

const _: () = {
    const ABOUT_STATUS: &str =
        "Show how main and a git remote's followed branch stand, as the last fetch saw it";
    const LONG_ABOUT_STATUS: &str = "Show how main and a git remote's followed branch stand, as \
        the last fetch saw it.\n\
        \n\
        Offline: it reads the store and its mirror only, takes no lock and runs no git. A branch \
        never fetched gives fetched false.";

    const SUBCOMMANDS: [&str; 1] = ["status"];

    fn default_status_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_SYNC_STATUS_LIMIT))
    }

    fn status_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<SyncCommand, ::clap::Error> {
        Ok(SyncCommand::Status {
            remote: __clap_support::required(matches, "remote")?,
            limit: __clap_support::required(matches, "limit")?,
        })
    }

    fn status_update(
        command: &mut SyncCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let SyncCommand::Status { remote, limit } = command;
        if matches.contains_id("remote") {
            *remote = __clap_support::required(matches, "remote")?;
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        Ok(())
    }

    fn status_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("status");
        let members = ["remote", "limit"];
        let group = ::clap::ArgGroup::new("Status").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("remote")
            .value_name("REMOTE")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .help("The remote, by its name");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most unpublished changesets to list")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_status_limit());
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_STATUS).long_about(LONG_ABOUT_STATUS)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(status_command(update))
            .about("`sync`'s operation besides syncing")
            .long_about(None)
    }

    fn own_name(command: &SyncCommand) -> &'static str {
        match command {
            SyncCommand::Status { .. } => "status",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for SyncCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "status" => status_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Status { .. } => status_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for SyncCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

/// A class of git content `git import --lossy` allows, or all of them (`swarmops_api::LossyClass`
/// gives each class's meaning).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

const _: () = {
    const HELP_PATHS: &str =
        "A name that is no path component: not UTF-8, . or .., empty, or holding a /: dropped";
    const HELP_MODES: &str = "A mode git does not write, such as 100664: normalized";
    const HELP_TREE_ORDER: &str =
        "A tree out of git's order, or naming an entry twice: put in order";
    const HELP_NONSTANDARD: &str =
        "A commit whose bytes the changeset cannot keep: kept as its fields hold it";

    #[automatically_derived]
    impl ::clap::ValueEnum for LossyArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[
                Self::Gitlinks,
                Self::Paths,
                Self::Modes,
                Self::TreeOrder,
                Self::EmptyTrees,
                Self::Nonstandard,
                Self::All,
            ]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Gitlinks => ("gitlinks", "A submodule's entry: dropped"),
                Self::Paths => ("paths", HELP_PATHS),
                Self::Modes => ("modes", HELP_MODES),
                Self::TreeOrder => ("tree_order", HELP_TREE_ORDER),
                Self::EmptyTrees => ("empty_trees", "An entry naming an empty tree: dropped"),
                Self::Nonstandard => ("nonstandard", HELP_NONSTANDARD),
                Self::All => ("all", "Every class"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

/// A kind of forge a remote may live on (`swarmops_api::ForgeKind` gives each its word).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeArg {
    /// GitHub.
    Github,
    /// Forgejo.
    Forgejo,
    /// Gitea.
    Gitea,
}

const _: () = {
    #[automatically_derived]
    impl ::clap::ValueEnum for ForgeArg {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Github, Self::Forgejo, Self::Gitea]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Github => ("github", "GitHub"),
                Self::Forgejo => ("forgejo", "Forgejo"),
                Self::Gitea => ("gitea", "Gitea"),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gitlinks {
    /// Refuse the commit that holds one (E_GIT_IMPORT_LOSSY).
    Refuse,
    /// Drop it, and name the class in the changeset's git.lossy metadata.
    Drop,
}

const _: () = {
    const HELP_REFUSE: &str = "Refuse the commit that holds one (E_GIT_IMPORT_LOSSY)";
    const HELP_DROP: &str = "Drop it, and name the class in the changeset's git.lossy metadata";

    #[automatically_derived]
    impl ::clap::ValueEnum for Gitlinks {
        fn value_variants<'a>() -> &'a [Self] {
            &[Self::Refuse, Self::Drop]
        }

        fn to_possible_value(&self) -> Option<::clap::builder::PossibleValue> {
            let (name, help) = match self {
                Self::Refuse => ("refuse", HELP_REFUSE),
                Self::Drop => ("drop", HELP_DROP),
            };
            Some(::clap::builder::PossibleValue::new(name).help(help))
        }
    }
};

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
#[derive(Debug, Clone)]
pub enum OpCommand {
    /// List the store's operations, newest first: each write transaction, its changesets and
    /// its ref moves.
    Log {
        /// List the operations numbered below OP: the last op of a page reads on from there.
        before: Option<u64>,
        /// The most operations to list.
        limit: usize,
        /// The most changesets to list for each operation.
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
        op: String,
    },
}

const _: () = {
    const ABOUT_LOG: &str = "List the store's operations, newest first: each write transaction, \
        its changesets and its ref moves";
    const HELP_LOG_BEFORE: &str =
        "List the operations numbered below OP: the last op of a page reads on from there";
    const LONG_ABOUT_UNDO: &str = "Move every ref operation OP moved back to what it named before, \
        all or none.\n\
        \n\
        Each ref must still name what the operation set it to (or what it named before, which is \
        skipped): one that was moved since stops the undo with E_CAS_MISMATCH, and nothing is \
        written. An undo run again is a replay (already_applied). Changesets are never removed.\n\
        \n\
        main moves only forward: an undo that would move it back is E_REF_PROTECTED, and nothing \
        is written; land a change that reverts it instead.";
    const HELP_UNDO_OP: &str = "The operation's id, as op log prints it: <op>:<crc> (4:9f3a01c2). \
        A bare number is E_INVALID_ARG.";

    const SUBCOMMANDS: [&str; 2] = ["log", "undo"];

    fn default_log_limit() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_OP_LOG_LIMIT))
    }

    fn default_log_max_changesets() -> &'static str {
        static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
        TEXT.get_or_init(|| usize::to_string(&DEFAULT_MAX_CHANGESETS))
    }

    fn log_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<OpCommand, ::clap::Error> {
        Ok(OpCommand::Log {
            before: matches.remove_one("before"),
            limit: __clap_support::required(matches, "limit")?,
            max_changesets: __clap_support::required(matches, "max_changesets")?,
        })
    }

    fn log_update(
        command: &mut OpCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let OpCommand::Log {
            before,
            limit,
            max_changesets,
        } = command
        else {
            return Ok(());
        };
        if matches.contains_id("before") {
            *before = matches.remove_one("before");
        }
        if matches.contains_id("limit") {
            *limit = __clap_support::required(matches, "limit")?;
        }
        if matches.contains_id("max_changesets") {
            *max_changesets = __clap_support::required(matches, "max_changesets")?;
        }
        Ok(())
    }

    fn log_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("log");
        let members = ["before", "limit", "max_changesets"];
        let group = ::clap::ArgGroup::new("Log").multiple(true).args(members);
        let command = command.group(group);
        let arg = ::clap::Arg::new("before")
            .value_name("BEFORE")
            .value_parser(::clap::value_parser!(u64))
            .action(::clap::ArgAction::Set)
            .help(HELP_LOG_BEFORE)
            .long("before")
            .value_name("OP");
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("limit")
            .value_name("LIMIT")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most operations to list")
            .short('n')
            .long("limit")
            .value_name("N")
            .default_value(default_log_limit());
        let command = __clap_support::arg(command, arg, update);
        let arg = ::clap::Arg::new("max_changesets")
            .value_name("MAX_CHANGESETS")
            .required(false)
            .value_parser(::clap::value_parser!(usize))
            .action(::clap::ArgAction::Set)
            .help("The most changesets to list for each operation")
            .long("max-changesets")
            .value_name("N")
            .default_value(default_log_max_changesets());
        let command = __clap_support::arg(command, arg, update);
        command.about(ABOUT_LOG).long_about(None)
    }

    fn undo_from(
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<OpCommand, ::clap::Error> {
        Ok(OpCommand::Undo {
            op: __clap_support::required(matches, "op")?,
        })
    }

    fn undo_update(
        command: &mut OpCommand,
        matches: &mut ::clap::ArgMatches,
    ) -> ::core::result::Result<(), ::clap::Error> {
        let OpCommand::Undo { op } = command else {
            return Ok(());
        };
        if matches.contains_id("op") {
            *op = __clap_support::required(matches, "op")?;
        }
        Ok(())
    }

    fn undo_command(update: bool) -> ::clap::Command {
        let command = ::clap::Command::new("undo");
        let group = ::clap::ArgGroup::new("Undo").multiple(true).args(["op"]);
        let command = command.group(group);
        let arg = ::clap::Arg::new("op")
            .value_name("OP")
            .required(true)
            .value_parser(::clap::value_parser!(String))
            .action(::clap::ArgAction::Set)
            .value_name("OP")
            .help(HELP_UNDO_OP);
        let command = __clap_support::arg(command, arg, update);
        command
            .about("Move every ref operation OP moved back to what it named before, all or none")
            .long_about(LONG_ABOUT_UNDO)
    }

    fn augment(command: ::clap::Command, update: bool) -> ::clap::Command {
        command
            .subcommand(log_command(update))
            .subcommand(undo_command(update))
            .about("`op`'s operations: the operation log, and undo")
            .long_about(None)
    }

    fn own_name(command: &OpCommand) -> &'static str {
        match command {
            OpCommand::Log { .. } => "log",
            OpCommand::Undo { .. } => "undo",
        }
    }

    #[automatically_derived]
    impl ::clap::FromArgMatches for OpCommand {
        fn from_arg_matches(
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            Self::from_arg_matches_mut(&mut matches.clone())
        }

        fn from_arg_matches_mut(
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<Self, ::clap::Error> {
            let Some((name, mut matches)) = matches.remove_subcommand() else {
                return Err(__clap_support::missing());
            };
            let matches = &mut matches;
            if matches.contains_id("") {
                return Err(__clap_support::unrecognized(&name));
            }
            match name.as_str() {
                "log" => log_from(matches),
                "undo" => undo_from(matches),
                _ => Err(__clap_support::unrecognized(&name)),
            }
        }

        fn update_from_arg_matches(
            &mut self,
            matches: &::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            self.update_from_arg_matches_mut(&mut matches.clone())
        }

        fn update_from_arg_matches_mut(
            &mut self,
            matches: &mut ::clap::ArgMatches,
        ) -> ::core::result::Result<(), ::clap::Error> {
            let Some(name) = matches.subcommand_name() else {
                return Ok(());
            };
            if name != own_name(self) {
                *self = Self::from_arg_matches_mut(matches)?;
                return Ok(());
            }
            let Some((_, mut matches)) = matches.remove_subcommand() else {
                return Ok(());
            };
            let matches = &mut matches;
            match self {
                Self::Log { .. } => log_update(self, matches)?,
                Self::Undo { .. } => undo_update(self, matches)?,
            }
            Ok(())
        }
    }

    #[automatically_derived]
    impl ::clap::Subcommand for OpCommand {
        fn augment_subcommands(command: ::clap::Command) -> ::clap::Command {
            augment(command, false)
        }

        fn augment_subcommands_for_update(command: ::clap::Command) -> ::clap::Command {
            augment(command, true)
        }

        fn has_subcommand(name: &str) -> bool {
            SUBCOMMANDS.contains(&name)
        }
    }
};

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
    let path: Vec<&str> = path.iter().map(<S as AsRef<str>>::as_ref).collect();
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

/// A path given on the command line, read as text: every path of the program is UTF-8, so one that
/// is not is refused as any other argument's is, and an empty one is taken as it stands. clap's own
/// parser of a [`PathBuf`] takes the first and refuses the second.
fn utf8_path_arg() -> impl clap::builder::TypedValueParser<Value = PathBuf> {
    use clap::builder::TypedValueParser as _;
    clap::builder::StringValueParser::new().map(PathBuf::from)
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

/// What the clap impls of this module share. Generated by swarmops-expand.
mod __clap_support {
    // Parts of this module follow clap's derive (MIT OR Apache-2.0); see swarmops-expand's NOTICE.md.

    /// Adds `arg` to `command`. A command that updates a value it already has asks for nothing.
    pub(super) fn arg(command: ::clap::Command, arg: ::clap::Arg, update: bool) -> ::clap::Command {
        command.arg(if update { arg.required(false) } else { arg })
    }

    /// Adds the arguments of `T` to `command`.
    pub(super) fn args<T: ::clap::Args>(command: ::clap::Command, update: bool) -> ::clap::Command {
        if update {
            T::augment_args_for_update(command)
        } else {
            T::augment_args(command)
        }
    }

    /// Adds the subcommands of `T` to `command`.
    pub(super) fn subcommands<T>(command: ::clap::Command, update: bool) -> ::clap::Command
    where
        T: ::clap::Subcommand,
    {
        if update {
            T::augment_subcommands_for_update(command)
        } else {
            T::augment_subcommands(command)
        }
    }

    /// `command`, asking for no subcommand when it updates a value it already has.
    pub(super) fn relaxed(command: ::clap::Command, update: bool) -> ::clap::Command {
        if update {
            command
                .subcommand_required(false)
                .arg_required_else_help(false)
        } else {
            command
        }
    }

    /// Takes the value of the argument `id`, which the parser has seen to.
    pub(super) fn required<T>(
        matches: &mut ::clap::ArgMatches,
        id: &str,
    ) -> Result<T, ::clap::Error>
    where
        T: ::core::any::Any + Clone + Send + Sync + 'static,
    {
        matches.remove_one::<T>(id).ok_or_else(|| {
            let message = format!("the following required argument was not provided: {id}");
            ::clap::Error::raw(::clap::error::ErrorKind::MissingRequiredArgument, message)
        })
    }

    /// Takes the values of the argument `id`; none when it was not given.
    pub(super) fn many<T>(matches: &mut ::clap::ArgMatches, id: &str) -> Vec<T>
    where
        T: ::core::any::Any + Clone + Send + Sync + 'static,
    {
        matches
            .remove_many::<T>(id)
            .map_or_else(Vec::new, Iterator::collect)
    }

    /// Reads the subcommand of `matches` if it is one of `T`'s.
    pub(super) fn optional<T>(matches: &mut ::clap::ArgMatches) -> Result<Option<T>, ::clap::Error>
    where
        T: ::clap::FromArgMatches + ::clap::Subcommand,
    {
        if matches.subcommand_name().is_some_and(T::has_subcommand) {
            T::from_arg_matches_mut(matches).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Updates `value` from `matches`, or reads it when there is none yet.
    pub(super) fn refresh<T>(
        value: &mut Option<T>,
        matches: &mut ::clap::ArgMatches,
    ) -> Result<(), ::clap::Error>
    where
        T: ::clap::FromArgMatches,
    {
        if let Some(value) = value {
            value.update_from_arg_matches_mut(matches)
        } else {
            *value = Some(T::from_arg_matches_mut(matches)?);
            Ok(())
        }
    }

    /// The error for the subcommand `name`, which no variant has.
    pub(super) fn unrecognized(name: &str) -> ::clap::Error {
        let message = format!("the subcommand '{name}' wasn't recognized");
        ::clap::Error::raw(::clap::error::ErrorKind::InvalidSubcommand, message)
    }

    /// The error for a subcommand that was not given.
    pub(super) fn missing() -> ::clap::Error {
        ::clap::Error::raw(
            ::clap::error::ErrorKind::MissingSubcommand,
            "a subcommand is required but one was not provided",
        )
    }

    /// The name `value` has on the command line. A default has one.
    pub(super) fn name_of<T: ::clap::ValueEnum>(value: &T) -> String {
        let possible = value.to_possible_value();
        let possible = possible.expect("a default value is one the command line can name");
        possible.get_name().to_owned()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt as _;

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
        assert_eq!(ops.len(), 77);
        ops.sort_unstable();
        ops.dedup();
        assert_eq!(ops.len(), 77, "two subcommands name one op");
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
            std::ffi::OsStr::from_bytes(&[0xff]).to_owned(),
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
