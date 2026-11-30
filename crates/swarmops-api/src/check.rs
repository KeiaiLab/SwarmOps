//! A tree's checks (M30): what `check list` answers, from the check file of a changeset's tree,
//! `.swarmops/checks.toml`, or, in a tree without one, `check.argv` of
//! `.swarmops/workspaces.json` as the one check `default`.
//!
//! ```text
//!   CheckListReq {rev, stage?} ──▶ the tree rev names ──▶ .swarmops/checks.toml (version 1)
//!                                                         or workspaces.json's check.argv
//!   CheckListResp {vouched, tree, file, version, stage, checks: [CheckOut sorted by name]}
//!   CheckOut {name, argv, dir, timeout_s, definition_digest, stages, reports, inputs, needs,
//!             always, group?, line}
//! ```
//!
//! `check plan` says which of a tree's checks a change needs, and why ([`CheckPlanResp`]):
//!
//! ```text
//!   CheckPlanReq {head, base?, target, idempotency_key?, stage?, checks}
//!   CheckPlanResp {vouched, file?, version?, stage?, target?, onto?, head?, workspace?, outcome?,
//!                  tree?, changed?, widened_by?,
//!                  checks: [CheckPlanCheckOut {name, state, reason, …} sorted by name],
//!                  removed}
//! ```
//!
//! `check lint` says what the check file of a tree names that cannot work ([`CheckLintResp`]):
//!
//! ```text
//!   CheckLintReq {rev}
//!   CheckLintResp {vouched, tree?, file?, version?, checks, faults: [CheckLintFaultOut {check,
//!                  kind, key, value, line?}], faults_omitted?}
//! ```
//!
//! `check run` runs one stage's checks, one at a time, and answers one [`CheckRunResp`]: an
//! outcome per check ([`CheckRunOut`]), each check's log, its findings ([`CheckFindingOut`]) and
//! the reports they came from ([`CheckReportReadOut`]), and, for a check that did not pass, the
//! tails of its output.
//!
//! ```text
//!   CheckRunReq {workspace, stage, checks, shadow?} ──▶ the workspace held clean and locked
//!   CheckRunResp {vouched, run, stage, workspace?, changeset?, tree?, file, version, dir,
//!                 inherited_env, inherited_all, cancelled, failed, shadow?, would_skip?,
//!                 misses?, plan_error?, findings_omitted?, duration_ms,
//!                 checks: [CheckRunOut {name, outcome, …, findings, findings_total, reports, …}
//!                          in run order]}
//! ```
//!
//! `check log` reads one check's log of a run ([`CheckLogResp`]): its lines, each with its time
//! and stream, and whether it has ended. Asked for the failed checks ([`CheckLogReq::failed`]),
//! it answers the first one's log the same way, with the names of all of them and the logs of
//! the others beside it:
//!
//! ```text
//!   CheckLogReq {workspace, check | failed: true, run?, tail}
//!   CheckLogResp {vouched, run, check, log?, ended, …, lines,
//!                 failed?: [every check that did not pass, in run order],
//!                 more?: [CheckLogMoreOut, the log of each failed check after the first],
//!                 logs_omitted?}
//! ```
//!
//! Each check a run reaches leaves one run line ([`CheckRunLine`]) in a diagnostics file on the
//! host that ran it: which check, of which run and tree, how long it waited and ran, and how it
//! ended. Nothing decides from a run line.
//!
//! ```text
//!   run-lines.jsonl:  {at, run, check, attempt, stage, tree?, vouched, workspace?,
//!                      definition_digest, wait_ms, group?, group_wait_ms?, duration_ms, outcome,
//!                      not_started?, shadow?, plan?, plan_reason?, exit_code?, findings?,
//!                      labels?, peak_rss_kib?, run_dir?}      one JSON object a line
//! ```
//!
//! `check runs` reads those lines, newest first, filtered, a page at a time:
//!
//! ```text
//!   CheckRunsReq {workspace, checks, tree?, outcomes, run?, since?, until?, selection?, limit,
//!                 cursor?}
//!   CheckRunsResp {vouched, source: run_lines, dir, runs: [CheckRunLine newest first],
//!                  cursor?, scanned, skipped?, selection?: {lines, would_skip, misses,
//!                  checks: [{check, lines, would_skip, misses}], checks_omitted}}
//! ```
//!
//! No request carries a path of the caller's host: a directory the caller names is read and
//! run by the CLI alone, and its answer is the same type with `vouched` set. A result names the
//! host's paths of its run directory and logs: a run happens on one host, and its logs stay
//! there.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ops::{ItemOutcome, default_target};
use crate::rev::Rev;

/// `check_list` (CLI `check list`): the checks the tree of `rev` describes. Reads only: no lock,
/// no identity, nothing written.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckListReq {
    /// The changeset whose tree's checks to list; `main` when omitted.
    #[serde(default = "default_rev")]
    pub rev: Rev,
    /// Only the checks of this stage; every check when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CheckStage>,
}

impl Default for CheckListReq {
    /// The request a JSON object without fields reads: `main`'s checks, every stage.
    fn default() -> Self {
        Self {
            rev: default_rev(),
            stage: None,
        }
    }
}

impl CheckListReq {
    /// The checks of `rev`'s tree, every stage.
    pub fn new(rev: impl Into<Rev>) -> Self {
        Self {
            rev: rev.into(),
            stage: None,
        }
    }
}

/// `check_list`: the checks a tree describes, sorted by name. The same tree gives the same
/// answer byte for byte, whichever changeset names it.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckListResp {
    /// Whether only the caller stands behind the file: `true` when it was read from a directory
    /// the caller named (`check list --dir`), which no gate accepts; `false` when it was read
    /// from the store, at `tree`.
    pub vouched: bool,
    /// The root tree the file was read from: 64 hex digits. Omitted for a directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The file the checks came from: `.swarmops/checks.toml`, or `.swarmops/workspaces.json`
    /// for the one check `default`. Omitted when the tree holds neither, or a `workspaces.json`
    /// with no `check.argv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The check file's `version`, 1. Omitted unless `file` is `.swarmops/checks.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// The stage asked for: `checks` holds only the checks of it. Omitted when every check is
    /// listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CheckStage>,
    /// The checks, sorted by name, bytewise; empty when the tree describes none (or none of
    /// `stage`).
    pub checks: Vec<CheckOut>,
}

impl CheckListResp {
    /// `checks`, vouched for by the caller or not, with no tree, file or version.
    pub fn new(vouched: bool, checks: Vec<CheckOut>) -> Self {
        Self {
            vouched,
            tree: None,
            file: None,
            version: None,
            stage: None,
            checks,
        }
    }
}

/// One check: a command run with no shell, in a directory of the tree, for at most its time.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckOut {
    /// Its name: 1 to 64 bytes of `a-z`, `0-9`, `-` and `_`, starting with a letter or digit.
    pub name: String,
    /// The program and its arguments, run with no shell: at least the program.
    pub argv: Vec<String>,
    /// The directory of the tree it runs in, as a repository path; `.` is the root.
    pub dir: String,
    /// The most seconds it may run, its default (900) filled in. For the check `default` of
    /// `.swarmops/workspaces.json`, this is what a later runner will use: `ws land --check` does
    /// not read it, and takes its own `--check-timeout`.
    pub timeout_s: u64,
    /// The digest of its definition (`argv`, `dir`, `timeout_s`, `reports`, `inputs`, `needs`,
    /// `always`, the defaults filled in; not its name, nor its stages, nor its group): 64 hex
    /// digits. Two checks that differ only in name share it. Provisional: the recipe may change in a later release, so compare digests
    /// of one release only.
    pub definition_digest: String,
    /// When its answer is wanted: one to six stages, in the stages' own order (`before-land`,
    /// `after-land`, `scheduled`, `release`, `manual`, `deploy`), whatever order the file wrote
    /// them in; `before-land` by default, and for the check `default` of
    /// `.swarmops/workspaces.json`.
    #[serde(default = "default_stages")]
    pub stages: Vec<CheckStage>,
    /// The JUnit and SARIF reports it leaves in its tree, which `check run` reads into findings
    /// once it has ended, in the order the file declares them. Omitted when it declares none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<CheckReportOut>,
    /// The patterns of the paths it reads, sorted bytewise whatever order the file wrote them
    /// in. A pattern is names between `/`: a name stands for itself, `*` for any one name, and a
    /// last `**` for everything below that point, never the directory itself. A pattern is read
    /// from the tree's root, whatever the check's `dir`, and meets files, executables and
    /// symbolic links, a link at its own path. Omitted when it declares none: it reads the whole
    /// tree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// The checks that must pass before this one starts, sorted bytewise whatever order the file
    /// wrote them in. `check run` runs a check after what it needs, and does not start it when
    /// one of them did not pass, unless it is `always`. Each is the name of a check of the same
    /// file; whether it names one, and one of every stage this check is of, is not judged by
    /// `check list` but by `check run` and `check lint`. Omitted when it needs none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// Whether `check run` starts it even when a check it needs did not pass. Omitted when
    /// `false`, its default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    /// The group it names: only one check of a group runs on a host at a time, the others wait
    /// for it, up to the group's `wait_s`. Not part of `definition_digest`. Omitted when it names
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<CheckGroupOut>,
    /// The most seconds old a `passed` result may be and still count (M32-9), 1 to 31,536,000:
    /// `check status` reads an older one as `expired`. Not part of `definition_digest`, so
    /// setting it makes no result stale. Omitted when the check sets none: its results do not
    /// age.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_s: Option<u64>,
    /// The line of `.swarmops/checks.toml` that starts its table. Omitted for the check
    /// `default` read from `.swarmops/workspaces.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

impl CheckOut {
    /// Takes the required fields; `stages` is `before-land` alone, no report, no input, no need,
    /// not `always`, `line` none.
    pub fn new(
        name: impl Into<String>,
        argv: Vec<String>,
        dir: impl Into<String>,
        timeout_s: u64,
        definition_digest: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            argv,
            dir: dir.into(),
            timeout_s,
            definition_digest: definition_digest.into(),
            stages: default_stages(),
            reports: Vec::new(),
            inputs: Vec::new(),
            needs: Vec::new(),
            always: false,
            group: None,
            max_age_s: None,
            line: None,
        }
    }
}

/// The group a check names (`group` of its table): a check of a group runs only while no other
/// check of it runs on the same host.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckGroupOut {
    /// The group's name: a check name's grammar, 1 to 64 bytes of `a-z`, `0-9`, `-` and `_`,
    /// starting with a letter or digit. It names the lock file `<name>.lock` in the directory
    /// `check run` is given for the host's locks.
    pub name: String,
    /// What the group's lock is held across: `host`.
    pub scope: CheckGroupScope,
    /// The most seconds `check run` waits for the group, 0 to 86,400; 0 tries once and does not
    /// wait. 900 when the file names none.
    pub wait_s: u64,
}

impl CheckGroupOut {
    /// The group `name` of `scope`, waited for `wait_s` seconds.
    pub fn new(name: impl Into<String>, scope: CheckGroupScope, wait_s: u64) -> Self {
        Self {
            name: name.into(),
            scope,
            wait_s,
        }
    }
}

/// Across what a group's lock is held.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckGroupScope {
    /// The host: every run of every account that is given the same directory of locks.
    Host,
}

impl CheckGroupScope {
    /// Its word in a check file and on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckGroupScope::Host => "host",
        }
    }
}

/// A report a check declares: a file in its tree, of a format `check run` reads into findings.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReportOut {
    /// Its format: `junit` or `sarif`.
    pub format: CheckReportFormat,
    /// Where the check leaves it: a repository path relative to the check's `dir`.
    pub path: String,
}

impl CheckReportOut {
    /// The report of `format` at `path`.
    pub fn new(format: CheckReportFormat, path: impl Into<String>) -> Self {
        Self {
            format,
            path: path.into(),
        }
    }
}

/// When a check's answer is wanted. A check names one or more; `check run` runs one stage's
/// checks.
#[derive(
    Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum CheckStage {
    /// Before a change lands: the gate. The default.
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

impl CheckStage {
    /// Every stage, in the order an answer gives them.
    pub const ALL: [CheckStage; 6] = [
        CheckStage::BeforeLand,
        CheckStage::AfterLand,
        CheckStage::Scheduled,
        CheckStage::Release,
        CheckStage::Manual,
        CheckStage::Deploy,
    ];

    /// Its name, as the check file and the wire write it.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckStage::BeforeLand => "before-land",
            CheckStage::AfterLand => "after-land",
            CheckStage::Scheduled => "scheduled",
            CheckStage::Release => "release",
            CheckStage::Manual => "manual",
            CheckStage::Deploy => "deploy",
        }
    }

    /// The stage named `name`, if it is one.
    pub fn parse(name: &str) -> Option<CheckStage> {
        CheckStage::ALL
            .into_iter()
            .find(|stage| stage.as_str() == name)
    }
}

impl Default for CheckStage {
    /// `before-land`: the stage a check is of when its file names none.
    fn default() -> Self {
        CheckStage::BeforeLand
    }
}

impl std::fmt::Display for CheckStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `check_plan` (CLI `check plan HEAD`): which of the checks of the tree that landing `head`
/// onto `target` would make a change needs, and why. It plans as `land_check` plans one change
/// (a head or base not found, a base that is no ancestor or a merge in the chain fails it, as it
/// fails there). It takes no lock, writes nothing and runs nothing.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckPlanReq {
    /// The change's head.
    pub head: Rev,
    /// Where the change starts, as a land's `base`. When omitted, the merge base of `head` and
    /// the target's head, along first parents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Rev>,
    /// The ref the change would land on: `main` or `release/<name>`, which must exist.
    #[serde(default = "default_target")]
    pub target: String,
    /// The change's land key, as a land's: a change the target holds a land of is `replayed`,
    /// and needs no check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// Only the checks of this stage; every check when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CheckStage>,
    /// Only these checks, each of the stage; empty (the default): every check. A name given
    /// twice counts once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
}

impl CheckPlanReq {
    /// The plan of landing `head` onto `main`, every check.
    pub fn new(head: impl Into<Rev>) -> Self {
        Self {
            head: head.into(),
            base: None,
            target: default_target(),
            idempotency_key: None,
            stage: None,
            checks: Vec::new(),
        }
    }
}

/// `check_plan`: each check of the tree the change would land, `run` or `not_applicable`, with
/// its one reason. A plan informs: it answers whatever the states, and what it cannot read is an
/// error, never an answer with no check.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckPlanResp {
    /// Whether only the caller stands behind what the plan read: `true` for a directory the
    /// caller named, and for a workspace holding edits that no changeset records; `false` for a
    /// change in the store, whose files are those of `tree`.
    pub vouched: bool,
    /// The file the checks came from, as `check list` names it. Omitted when the tree holds no
    /// check file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The check file's `version`, 1. Omitted unless `file` is `.swarmops/checks.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// The stage asked for: `checks` holds only the checks of it. Omitted when every check is
    /// planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CheckStage>,
    /// The ref the change would land on. Omitted for a directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The target's head the plan was made on, a full id: a land with `expect_target` set to it
    /// lands the tree planned for, or nothing. Omitted for a directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onto: Option<String>,
    /// The change's head, a full id. Omitted for a directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// The workspace the plan is of, in the workspace form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// What landing the change would come to, as `land_check` says it. Omitted for a directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ItemOutcome>,
    /// The root tree the plan is for: 64 hex digits. Omitted for a directory, for a workspace
    /// holding edits, and for a change that conflicts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// How many changed paths the plan read. Omitted when they are not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<u64>,
    /// Why the whole plan widened every check to `run`, when it could not tell what changed or
    /// what the files at the target are. When several causes apply, the first of `conflict`,
    /// `definitions_merged`, `changes_unknown`, `changes_truncated`, `path_unreadable` and
    /// `edits_outside`. Omitted when the plan was not widened as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widened_by: Option<CheckPlanWidened>,
    /// The checks, sorted by name, bytewise; empty when the file defines none (of `stage`).
    pub checks: Vec<CheckPlanCheckOut>,
    /// The checks the target's file defines (of `stage`) that the tree planned for does not: a
    /// deleted check, a renamed check's old name, a check moved out of the stage. Sorted by name.
    /// Omitted when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
}

impl CheckPlanResp {
    /// `checks`, vouched for by the caller or not, and nothing else known.
    pub fn new(vouched: bool, checks: Vec<CheckPlanCheckOut>) -> Self {
        Self {
            vouched,
            file: None,
            version: None,
            stage: None,
            target: None,
            onto: None,
            head: None,
            workspace: None,
            outcome: None,
            tree: None,
            changed: None,
            widened_by: None,
            checks,
            removed: Vec::new(),
        }
    }
}

/// One check of a plan: whether it is to run, and the one reason.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckPlanCheckOut {
    /// Its name.
    pub name: String,
    /// Whether it is to run.
    pub state: CheckPlanState,
    /// Why: the first of the plan's rules that holds.
    pub reason: CheckPlanReason,
    /// The digest of its definition, as `check list` gives it.
    pub definition_digest: String,
    /// When its answer is wanted, as `check list` gives them.
    #[serde(default = "default_stages")]
    pub stages: Vec<CheckStage>,
    /// The checks it needs, sorted by name. Omitted when it needs none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// The check that needs it, when that is the reason it runs. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needed_by: Option<String>,
}

impl CheckPlanCheckOut {
    /// Takes the required fields; `stages` is `before-land` alone, and it needs nothing.
    pub fn new(
        name: impl Into<String>,
        state: CheckPlanState,
        reason: CheckPlanReason,
        definition_digest: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            state,
            reason,
            definition_digest: definition_digest.into(),
            stages: default_stages(),
            needs: Vec::new(),
            needed_by: None,
        }
    }
}

/// What a plan makes of one check.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckPlanState {
    /// The check is to run.
    Run,
    /// The change touches nothing the check reads, and its definition is the target's: its answer
    /// at the target holds.
    NotApplicable,
}

impl CheckPlanState {
    /// Its word on the wire and in a run line.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckPlanState::Run => "run",
            CheckPlanState::NotApplicable => "not_applicable",
        }
    }
}

/// Why a plan makes a check `run` or `not_applicable`: the first rule that holds.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckPlanReason {
    /// A changed path matches one of the check's `inputs` (`run`).
    InputChanged,
    /// The check declares no `inputs` and a path changed (`run`).
    WholeTree,
    /// The check's definition or its stages differ from the target's, or the target has no such
    /// check (`run`).
    DefinitionChanged,
    /// The plan could not tell, so the check runs (`run`): the plan's `widened_by` says why when
    /// the whole plan could not, and a check that needs one the file does not define, or one not
    /// of the stage asked, runs for that.
    Widened,
    /// A check that runs needs it: it would not be `run`, but what needs it is, so it runs for
    /// it (`run`). `needed_by` names the check.
    Needed,
    /// No changed path matches the check's `inputs`, or no path changed (`not_applicable`).
    NoInputChanged,
}

impl CheckPlanReason {
    /// Its word on the wire and in a run line.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckPlanReason::InputChanged => "input_changed",
            CheckPlanReason::WholeTree => "whole_tree",
            CheckPlanReason::DefinitionChanged => "definition_changed",
            CheckPlanReason::Widened => "widened",
            CheckPlanReason::Needed => "needed",
            CheckPlanReason::NoInputChanged => "no_input_changed",
        }
    }
}

/// Why a whole plan widened every check to `run`.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckPlanWidened {
    /// The directory form was given no list of changed paths.
    ChangesUnknown,
    /// A changed path is not a repository path, holds a control character, or is a quoted line of
    /// a list that was not NUL separated.
    PathUnreadable,
    /// More changed paths than the plan reads: a land check lists at most 1,000, a plan reads at
    /// most 100,000, and a list read from a file is cut at 16 MiB.
    ChangesTruncated,
    /// The change conflicts with the target.
    Conflict,
    /// The check file, or a file it is read through, was changed on both sides and merges into
    /// content no changeset holds.
    DefinitionsMerged,
    /// A sparse workspace holds edits off its prefixes.
    EditsOutside,
}

/// `check_lint` (CLI `check lint`): the definitions of the tree of `rev` that cannot work. It
/// reads the check file as `check list` reads it, and looks at what each check names: the checks
/// it needs, the paths it reads and the directory it runs in. Reads only: no lock, no identity,
/// nothing written, nothing run.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLintReq {
    /// The changeset whose tree's checks to lint; `main` when omitted.
    #[serde(default = "default_rev")]
    pub rev: Rev,
}

impl Default for CheckLintReq {
    /// The request a JSON object without fields reads: `main`'s checks.
    fn default() -> Self {
        Self { rev: default_rev() }
    }
}

impl CheckLintReq {
    /// The checks of `rev`'s tree.
    pub fn new(rev: impl Into<Rev>) -> Self {
        Self { rev: rev.into() }
    }
}

/// `check_lint`: what the check file of a tree names that cannot work, ordered by check, then
/// kind, then value. A tree with no fault answers it with `faults` empty; one with a fault is
/// `E_CHECK_FILE` (`details.reason` `lint`) whose `details.lint` is this whole result.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLintResp {
    /// Whether only the caller stands behind the file: `true` when it was read from a directory
    /// the caller named (`check lint --dir`); `false` when it was read from the store, at `tree`.
    pub vouched: bool,
    /// The root tree the file was read from: 64 hex digits. Omitted for a directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The file the checks came from, as `check list` names it. Omitted when the tree holds no
    /// check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The check file's `version`, 1. Omitted unless `file` is `.swarmops/checks.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// How many checks the file defines.
    pub checks: u64,
    /// What cannot work, at most 1,000 of them: ordered by check name, then by kind (`need_undefined`,
    /// `need_off_stage`, `input_matches_nothing`, `dir_missing`), then by value.
    pub faults: Vec<CheckLintFaultOut>,
    /// The faults past the 1,000 returned, counted. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub faults_omitted: u64,
}

impl CheckLintResp {
    /// An answer of `checks` checks with no fault, vouched for by the caller or not.
    pub fn new(vouched: bool, checks: u64) -> Self {
        Self {
            vouched,
            tree: None,
            file: None,
            version: None,
            checks,
            faults: Vec::new(),
            faults_omitted: 0,
        }
    }
}

/// One definition that cannot work.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLintFaultOut {
    /// The check whose definition it is.
    pub check: String,
    /// What is wrong.
    pub kind: CheckLintKind,
    /// The key at fault, as a dotted path: `check.<name>.needs`, `.inputs` or `.dir`.
    pub key: String,
    /// What the key names that cannot work: the need, the pattern or the directory.
    pub value: String,
    /// The line of `.swarmops/checks.toml` that starts the check's table. Omitted for the check
    /// `default` of `.swarmops/workspaces.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

impl CheckLintFaultOut {
    /// The fault `kind` of `check` at `key`, naming `value`; no line.
    pub fn new(
        check: impl Into<String>,
        kind: CheckLintKind,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            check: check.into(),
            kind,
            key: key.into(),
            value: value.into(),
            line: None,
        }
    }
}

/// What makes a check's definition unable to work, in the order a check's faults are listed.
#[derive(
    Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckLintKind {
    /// A need that names no check of the file.
    NeedUndefined,
    /// A need that is a check of the file but not of every stage the check that names it is of:
    /// `check run` of one of those stages refuses the run.
    NeedOffStage,
    /// An input pattern that matches no entry of the tree.
    InputMatchesNothing,
    /// A `dir` that is no directory of the tree.
    DirMissing,
}

/// `check_run` (CLI `check run`): run the checks of one stage of a workspace's tree, one at a
/// time, each after the checks it needs and otherwise in name order; a check whose need did not
/// pass is skipped, unless it is `always`. The workspace must be clean (no edits, not rebasing,
/// not stale); its lock is held while the checks run, and the store is never written.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRunReq {
    /// The workspace, by its name in the store's registry.
    pub workspace: String,
    /// The stage whose checks to run; `before-land` when omitted.
    #[serde(default)]
    pub stage: CheckStage,
    /// The checks to run, each of the stage, and the checks they need, transitively; empty (the
    /// default): every check of the stage. A name given twice runs once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
    /// Run in shadow mode: every check runs as it would, and the run records beside each what a
    /// plan of the workspace's change said of it (`plan`, `plan_reason`), names the checks the
    /// plan would have skipped (`would_skip`) and those of them that showed the plan wrong
    /// (`misses`). Nothing is skipped because of a plan, and no outcome or exit status changes.
    /// A plan that cannot be made stops nothing: it is recorded (`plan_error`) and every check
    /// runs. A check's `SWARMOPS_CHECK_CHANGED` names the plan's changed paths. `false` by
    /// default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
}

impl CheckRunReq {
    /// Every `before-land` check of `workspace`, not in shadow mode.
    pub fn new(workspace: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            stage: CheckStage::BeforeLand,
            checks: Vec::new(),
            shadow: false,
        }
    }
}

/// `check_run`: every selected check's outcome, in the order they ran. A run where any check
/// did not pass is `E_CHECK_FAILED`, whose `details.run` is this whole result.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "four independent facts of a run, each a key of the wire type"
)]
#[non_exhaustive]
pub struct CheckRunResp {
    /// Whether only the caller stands behind the files the checks ran on: `true` in the
    /// directory form (`check run --dir`), which no gate accepts; `false` in a workspace, whose
    /// files were checked against `tree` first.
    pub vouched: bool,
    /// The run's id: a UUID v7, so that runs sort by their start.
    pub run: String,
    /// The stage run.
    pub stage: CheckStage,
    /// The workspace's name. Omitted in the directory form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The changeset the workspace's files stood for. Omitted in the directory form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changeset: Option<String>,
    /// That changeset's root tree, 64 hex digits: the tree every check ran on. Omitted in the
    /// directory form, which knows no tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The file the checks came from: `.swarmops/checks.toml`, or `.swarmops/workspaces.json`
    /// for the one check `default`.
    pub file: String,
    /// The check file's `version`, 1. Omitted unless `file` is `.swarmops/checks.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// The run's directory on the host it ran on, absolute: `run.json`, the logs and each
    /// check's own directory.
    pub dir: String,
    /// The names of the caller's variables the checks got besides the pinned ones, sorted; no
    /// values. Empty when `inherited_all`.
    pub inherited_env: Vec<String>,
    /// Whether the checks got the caller's whole environment: only the check `default` of
    /// `.swarmops/workspaces.json`, which keeps what `ws land --check` gives it.
    pub inherited_all: bool,
    /// Whether a signal stopped the run before its checks ended: the check running then is
    /// `cancelled`, those after it `not_run`. A signal once the last check has exited stops
    /// nothing: the run ends as its checks did. A check `skipped` for a need that did not pass
    /// does not set it.
    pub cancelled: bool,
    /// The checks that did not pass, in run order; empty when every one passed. A `skipped`
    /// check did not pass.
    pub failed: Vec<String>,
    /// Whether the run was in shadow mode (`check run --shadow`): every check ran, and each
    /// records what the plan said of it. Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    /// In a shadow run, the checks the plan marked `not_applicable`, in run order, whatever
    /// became of them (a check `skipped` or `not_run` among them). Omitted when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub would_skip: Vec<String>,
    /// Those of `would_skip` that showed the plan wrong: a check that `failed` or `timed_out`, or
    /// did not start because its program or its directory is missing. A held group, a log that
    /// could not be written, a stop and a need that failed are none. Omitted when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub misses: Vec<String>,
    /// Why a shadow run's plan could not be made: the error's code and one line. Every check then
    /// ran, `run` with the reason `widened`. Omitted when the plan was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_error: Option<CheckPlanErrorOut>,
    /// The findings of the run that were counted and not returned: past the run's bound of
    /// 10,000 findings and 4 MiB of their text, every later finding is counted in its check's
    /// `findings_total` and here, and none is returned. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub findings_omitted: u64,
    /// The run's milliseconds, from its first check's start to its last's end.
    pub duration_ms: u64,
    /// One per selected check, in the order they ran: each after the checks it needs, and
    /// otherwise by name.
    pub checks: Vec<CheckRunOut>,
}

impl CheckRunResp {
    /// A run `run` of `stage`, of the checks of `file`, kept in `dir`; vouched for by the
    /// caller or not; no check yet, nothing failed, nothing inherited.
    pub fn new(
        vouched: bool,
        run: impl Into<String>,
        stage: CheckStage,
        file: impl Into<String>,
        dir: impl Into<String>,
    ) -> Self {
        Self {
            vouched,
            run: run.into(),
            stage,
            workspace: None,
            changeset: None,
            tree: None,
            file: file.into(),
            version: None,
            dir: dir.into(),
            inherited_env: Vec::new(),
            inherited_all: false,
            cancelled: false,
            failed: Vec::new(),
            shadow: false,
            would_skip: Vec::new(),
            misses: Vec::new(),
            plan_error: None,
            findings_omitted: 0,
            duration_ms: 0,
            checks: Vec::new(),
        }
    }
}

/// One check of a run: how it ended, and where its log is.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRunOut {
    /// Its name.
    pub name: String,
    /// How it ended; only `passed` passes.
    pub outcome: CheckOutcome,
    /// The digest of its definition, as `check list` gives it (provisional).
    pub definition_digest: String,
    /// The timeout it ran under, in seconds.
    pub timeout_s: u64,
    /// Its milliseconds, from its start to the end of its output; 0 for `not_started`,
    /// `not_run` and `skipped`.
    pub duration_ms: u64,
    /// Its exit code, when it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The signal that ended it, for a check `failed` by a signal the runner did not send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    /// Why it did not start, for `not_started`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_started: Option<CheckNotStarted>,
    /// The host's words for why it did not start, one line, for `not_started`; or, for a check
    /// that ran and is `failed` because its log could not be written, why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The check that kept it from starting, for `skipped`: the first by name of the checks it
    /// needs that did not pass (or were skipped themselves). Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<String>,
    /// The name of the group the check names. Omitted when it names none, and for `not_run` and
    /// `skipped`, which never reached its group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The milliseconds `check run` waited for the group, a whole number of its 250 ms pauses;
    /// it is included in the check's wait on the run's clock. Omitted without `group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_wait_ms: Option<u64>,
    /// What the plan of a shadow run said of it: `run` or `not_applicable`. Omitted outside a
    /// shadow run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<CheckPlanState>,
    /// The plan's reason, with `plan`. Omitted outside a shadow run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_reason: Option<CheckPlanReason>,
    /// Its log's path on the host it ran on, absolute. Omitted for `not_run`, `skipped` and a
    /// check `not_started` because its group stayed held, which have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// The sections it opened with a marker line, in order. Omitted when it opened none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<CheckSectionOut>,
    /// The bytes of its output its log left out, past the log's bounds. Omitted when none.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub dropped_bytes: u64,
    /// Its findings that the run returns, in order: those of its report file, in line order,
    /// then those of each report it declares, in declared order. Findings change no outcome.
    /// Omitted when none is returned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<CheckFindingOut>,
    /// Every finding read from its reports, returned or not: more than `findings` holds once
    /// the run's bound is reached. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub findings_total: u64,
    /// The reports its findings were read from, as this run read them: its report file first,
    /// when it wrote one. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<CheckReportReadOut>,
    /// The last 8 KiB of its stdout, for a check that ran and did not pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout_tail: Option<String>,
    /// The last 8 KiB of its stderr, for a check that ran and did not pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
}

impl CheckRunOut {
    /// Check `name` of `definition_digest` and `timeout_s`, ended as `outcome`; nothing else
    /// known yet.
    pub fn new(
        name: impl Into<String>,
        outcome: CheckOutcome,
        definition_digest: impl Into<String>,
        timeout_s: u64,
    ) -> Self {
        Self {
            name: name.into(),
            outcome,
            definition_digest: definition_digest.into(),
            timeout_s,
            duration_ms: 0,
            exit_code: None,
            signal: None,
            not_started: None,
            message: None,
            need: None,
            group: None,
            group_wait_ms: None,
            plan: None,
            plan_reason: None,
            log: None,
            sections: Vec::new(),
            dropped_bytes: 0,
            findings: Vec::new(),
            findings_total: 0,
            reports: Vec::new(),
            stdout_tail: None,
            stderr_tail: None,
        }
    }
}

/// How a check of a run ended. Only `passed` passes.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckOutcome {
    /// It exited 0.
    Passed,
    /// It exited with another code, or a signal it was not sent by the runner ended it.
    Failed,
    /// It ran past its timeout, and its process group was killed.
    TimedOut,
    /// Its directory is missing, or its program did not start.
    NotStarted,
    /// It was running when a signal stopped the run, and its process group was killed.
    Cancelled,
    /// The run was stopped before it started: no process, no log.
    NotRun,
    /// A check it needs did not pass, and it is not `always`: no process, no log, no run line.
    /// `need` of the check's result names the check.
    Skipped,
}

impl CheckOutcome {
    /// Its word on the wire and in a log.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckOutcome::Passed => "passed",
            CheckOutcome::Failed => "failed",
            CheckOutcome::TimedOut => "timed_out",
            CheckOutcome::NotStarted => "not_started",
            CheckOutcome::Cancelled => "cancelled",
            CheckOutcome::NotRun => "not_run",
            CheckOutcome::Skipped => "skipped",
        }
    }
}

/// Why a check did not start.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckNotStarted {
    /// Its directory is not a directory of the tree on disk (a sparse workspace may lack it).
    Dir,
    /// Its program could not be started: not found, or not executable.
    Program,
    /// Its log, or its own directory in the run's, could not be made or written (a full disk,
    /// say): nothing was run without a log.
    Log,
    /// Its group, which only one check of at a time runs on the host, stayed held by another
    /// for the whole of the group's `wait_s`: no process, no log. The next check goes on.
    Group,
}

impl CheckNotStarted {
    /// Its word on the wire and in a run line.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckNotStarted::Dir => "dir",
            CheckNotStarted::Program => "program",
            CheckNotStarted::Log => "log",
            CheckNotStarted::Group => "group",
        }
    }
}

/// A section a check opened with a marker line: from its marker to the next one, or to the end
/// of the check's output.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckSectionOut {
    /// Its title, as the marker gave it (at most 200 bytes, cut with `…`).
    pub title: String,
    /// When it opened: milliseconds since the check's start.
    pub start_ms: u64,
    /// How long it lasted, in milliseconds.
    pub duration_ms: u64,
}

impl CheckSectionOut {
    /// The section `title`, opened at `start_ms`, of `duration_ms`.
    pub fn new(title: impl Into<String>, start_ms: u64, duration_ms: u64) -> Self {
        Self {
            title: title.into(),
            start_ms,
            duration_ms,
        }
    }
}

/// One finding of a check: something it reports at a level, about a path and lines of the tree
/// or about the tree as a whole. Read from the report file the check writes
/// (`SWARMOPS_CHECK_REPORT`, JSON lines), after the check has ended.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckFindingOut {
    /// How much it matters.
    pub level: CheckFindingLevel,
    /// What it is, in one line: at most 200 bytes, cut with `…`.
    pub title: String,
    /// What the report groups it under, when the report gives one. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The file it is about: a repository path from the tree's root. Omitted when the finding
    /// names no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Its first line in `path`, from 1. Omitted when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    /// Its last line in `path`, at or after `line`. Omitted when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u64>,
    /// What to know about it, its line breaks kept: at most 4 KiB, cut with `…`. Omitted when
    /// empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The report it came from: its index, from 0, in its check's `reports`.
    pub report: u32,
}

impl CheckFindingOut {
    /// A finding of `level`, `title`, from report 0; no group, path, lines or message.
    pub fn new(level: CheckFindingLevel, title: impl Into<String>) -> Self {
        Self {
            level,
            title: title.into(),
            group: None,
            path: None,
            line: None,
            end_line: None,
            message: None,
            report: 0,
        }
    }
}

/// How much a finding matters. Findings change no check's outcome.
#[derive(
    Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckFindingLevel {
    /// Something wrong.
    Error,
    /// Something likely wrong, or to look at.
    Warning,
    /// Something to know.
    Notice,
}

impl CheckFindingLevel {
    /// Every level, from the most to the least.
    pub const ALL: [CheckFindingLevel; 3] = [
        CheckFindingLevel::Error,
        CheckFindingLevel::Warning,
        CheckFindingLevel::Notice,
    ];

    /// Its word, as a report file and the wire write it.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckFindingLevel::Error => "error",
            CheckFindingLevel::Warning => "warning",
            CheckFindingLevel::Notice => "notice",
        }
    }

    /// The level named `name`, if it is one.
    pub fn parse(name: &str) -> Option<CheckFindingLevel> {
        CheckFindingLevel::ALL
            .into_iter()
            .find(|level| level.as_str() == name)
    }
}

/// A report a check's findings were read from, as one run read it, after the check ended.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReportReadOut {
    /// Its format.
    pub format: CheckReportFormat,
    /// Where it was: the report file's absolute path on the host the check ran on; a declared
    /// report's path as its check declares it, relative to the check's `dir`.
    pub path: String,
    /// What came of it.
    pub state: CheckReportState,
    /// Why it was not read, for `refused`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<CheckReportFault>,
    /// One line: for `refused`, why, in the host's words where they apply; for the report
    /// file, its first invalid line and why, or that it was cut. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The findings it gave, returned or not, for `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings: Option<u64>,
    /// The report file's lines that are no finding, each skipped. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub invalid_lines: u64,
    /// Whether the report file was past 64 MiB: its lines up to the bound were read, the rest
    /// not. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// A JUnit report's test cases, for `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<u64>,
    /// Those of them that failed or ended in an error, each a finding, for a JUnit report
    /// `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<u64>,
    /// Those of them skipped, for a JUnit report `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<u64>,
    /// A SARIF report's results, every kind, for `read`; those of kind `fail` are its findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<u64>,
}

impl CheckReportReadOut {
    /// The report of `format` at `path`, ended in `state`; nothing else known yet.
    pub fn new(
        format: CheckReportFormat,
        path: impl Into<String>,
        state: CheckReportState,
    ) -> Self {
        Self {
            format,
            path: path.into(),
            state,
            fault: None,
            message: None,
            findings: None,
            invalid_lines: 0,
            cut: false,
            tests: None,
            failed: None,
            skipped: None,
            results: None,
        }
    }
}

/// The format of a report a check's findings come from.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckReportFormat {
    /// The check's report file: one finding a line, as JSON, at `SWARMOPS_CHECK_REPORT`. Never
    /// declared.
    Findings,
    /// A JUnit XML report of test cases: each case that failed or ended in an error is a
    /// finding.
    Junit,
    /// A SARIF 2.1.0 log of results: each result of kind `fail` is a finding.
    Sarif,
}

impl CheckReportFormat {
    /// The formats a check may declare, in the order a message lists them.
    pub const DECLARED: [CheckReportFormat; 2] =
        [CheckReportFormat::Junit, CheckReportFormat::Sarif];

    /// Its word on the wire and in the check file.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckReportFormat::Findings => "findings",
            CheckReportFormat::Junit => "junit",
            CheckReportFormat::Sarif => "sarif",
        }
    }
}

/// What came of a report after its check.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckReportState {
    /// Read: its findings are the check's.
    Read,
    /// Not there after the check.
    Missing,
    /// There, but not written by this run of the check: left from before, and not read.
    Stale,
    /// There, and not read as its format: `fault` says why.
    Refused,
}

/// Why a report was not read. A report that is not read is a state of that report, never an
/// error of the run.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckReportFault {
    /// Past its size bound.
    TooLarge,
    /// A symbolic link, a directory, a FIFO or another kind of entry; nothing behind it read.
    NotAFile,
    /// Not UTF-8.
    NotText,
    /// Not of its format's syntax.
    Syntax,
    /// A document type declaration, which is refused before anything is read.
    Doctype,
    /// Nested past its depth bound.
    TooDeep,
    /// Well formed, but not of its format's shape.
    Shape,
    /// It could not be read: the host's words are in `message`.
    Io,
}

/// One run line: one check of one run of `check run`, as the host that ran it appends it to its
/// run lines file (`run-lines.jsonl`), one JSON object a line. Diagnostics: the file is not
/// synced and nothing decides from it. Later releases add keys; none is removed or changes its
/// meaning.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRunLine {
    /// When the check started (for `not_started`: when it was tried), in Unix milliseconds on
    /// the host that ran it.
    pub at: u64,
    /// The run's id: a UUID v7.
    pub run: String,
    /// The check's name.
    pub check: String,
    /// Which attempt of the check in its run this is, from 1.
    pub attempt: u32,
    /// The stage run.
    pub stage: CheckStage,
    /// The root tree the check ran on: 64 hex digits. Omitted in the directory form, which knows
    /// no tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// Whether only the caller stands behind the files the check ran on: `true` in the directory
    /// form.
    pub vouched: bool,
    /// The workspace's name. Omitted in the directory form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The digest of the check's definition, as `check list` gives it (provisional).
    pub definition_digest: String,
    /// The milliseconds from the run's start to the check's start: in a run of one check at a
    /// time, the time the checks before it took, and the wait for its group.
    pub wait_ms: u64,
    /// The name of the group the check names. Omitted when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The milliseconds the check waited for its group (a whole number of 250 ms pauses). Omitted
    /// without `group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_wait_ms: Option<u64>,
    /// The check's milliseconds, from its start to the end of its output; 0 for `not_started`.
    pub duration_ms: u64,
    /// How it ended; never `not_run` or `skipped`, which leave no line.
    pub outcome: CheckOutcome,
    /// Why it did not start, for `not_started`: the word of `CheckNotStarted` as the build that
    /// ran it wrote it (`dir`, `program`, `log`, `group`, or one a later release adds). A string,
    /// so that a word this build does not know still reads. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_started: Option<String>,
    /// Whether the run was in shadow mode (`check run --shadow`): `plan` says what the plan said.
    /// Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    /// What the plan said of the check in a shadow run: `run` or `not_applicable`, or a word a
    /// later release adds. A string, so that a word this build does not know still reads, and is
    /// counted in `check runs --selection` as a line that skipped nothing. Omitted outside a
    /// shadow run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// The plan's reason, with `plan`: a word of `CheckPlanReason`, or one a later release adds.
    /// Omitted outside a shadow run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_reason: Option<String>,
    /// Its exit code, when it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The findings read from its reports. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub findings: u64,
    /// The runner labels the check requires. Omitted when it requires none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The most resident memory the check's process group held at once, in KiB, as the runner
    /// sampled it: the sum over the group's processes, about once a second, on Linux. A spike
    /// between two samples is not seen. Omitted on other hosts, and for a check no sample saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_rss_kib: Option<u64>,
    /// The run's directory on the host it ran on, absolute: where its record and logs are while
    /// the host keeps the run. Omitted when longer than 1,024 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_dir: Option<String>,
}

impl CheckRunLine {
    /// The line of `check` of `run`, started at `at`, of `stage`, ended as `outcome`: attempt
    /// 1, not vouched, no digest, no wait, no duration, nothing else known.
    pub fn new(
        at: u64,
        run: impl Into<String>,
        check: impl Into<String>,
        stage: CheckStage,
        outcome: CheckOutcome,
    ) -> Self {
        Self {
            at,
            run: run.into(),
            check: check.into(),
            attempt: 1,
            stage,
            tree: None,
            vouched: false,
            workspace: None,
            definition_digest: String::new(),
            wait_ms: 0,
            group: None,
            group_wait_ms: None,
            duration_ms: 0,
            outcome,
            not_started: None,
            shadow: false,
            plan: None,
            plan_reason: None,
            exit_code: None,
            findings: 0,
            labels: Vec::new(),
            peak_rss_kib: None,
            run_dir: None,
        }
    }
}

/// `check_runs` (CLI `check runs`): the run lines of a workspace's checks, newest first, those
/// that match every filter given, a page at a time. Reads only: no lock, no identity, nothing
/// written. Diagnostics: nothing decides from a run line.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRunsReq {
    /// The workspace, by its name in the store's registry.
    pub workspace: String,
    /// Only the lines of these checks; every check when empty (the default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
    /// Only the lines whose tree starts with these 12 to 64 lowercase hex digits. A line with
    /// no tree (a run of the directory form) never matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// Only the lines that ended as one of these: `passed`, `failed`, `timed_out`, `cancelled`
    /// or `not_started` (`not_run` and `skipped` leave no line, and are refused); every outcome
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<CheckOutcome>,
    /// Only the lines of this run, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Only the lines of checks that started at or after this time, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// Only the lines of checks that started before this time, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
    /// Read the lines of shadow runs only (`check run --shadow`), and count them: `all` lists
    /// each of them, `would_skip` those whose plan would have skipped the check, `misses` those
    /// that showed the plan wrong. The answer's `selection` counts every shadow line the other
    /// filters take, whatever this value, the cursor and the limit are. Omitted: every line, and
    /// no count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<CheckSelection>,
    /// The most lines of a page: 1 to 1,000; 100 when omitted.
    #[serde(default = "default_runs_limit")]
    #[schemars(range(min = 1, max = MAX_CHECK_RUNS_LIMIT))]
    pub limit: usize,
    /// The cursor a page gave, to read the page after it, with the same filters: pass it back
    /// as it was returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl CheckRunsReq {
    /// The newest run lines of `workspace`: no filter, the first page of 100.
    pub fn new(workspace: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            checks: Vec::new(),
            tree: None,
            outcomes: Vec::new(),
            run: None,
            since: None,
            until: None,
            selection: None,
            limit: DEFAULT_CHECK_RUNS_LIMIT,
            cursor: None,
        }
    }
}

/// The default [`CheckRunsReq::limit`]: 100 lines.
pub const DEFAULT_CHECK_RUNS_LIMIT: usize = 100;

/// The most lines [`CheckRunsReq::limit`] may ask for.
pub const MAX_CHECK_RUNS_LIMIT: usize = 1_000;

/// `check_runs`: one page of run lines, newest first. Diagnostics: the lines are what the hosts
/// that ran the checks appended, unsynced, and nothing decides from them.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRunsResp {
    /// Whether only the caller stands behind where the lines were read from: `true` for a
    /// directory's lines (`check runs --dir`) and for a directory the caller named; `false`
    /// for a workspace's own state.
    pub vouched: bool,
    /// What the lines were read from.
    pub source: CheckRunsSource,
    /// The directory the lines were read from, on this host, absolute.
    pub dir: String,
    /// The page: the lines that match, newest first, by the time each check started.
    pub runs: Vec<CheckRunLine>,
    /// The cursor of the next page; omitted when no more lines match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The lines read from the files, matching or not.
    pub scanned: u64,
    /// The lines among them that did not read as a run line, each passed over. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub skipped: u64,
    /// The counts of the shadow lines, when `selection` was asked. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<CheckSelectionOut>,
}

impl CheckRunsResp {
    /// An empty page of the run lines in `dir`, vouched for by the caller or not.
    pub fn new(vouched: bool, dir: impl Into<String>) -> Self {
        Self {
            vouched,
            source: CheckRunsSource::RunLines,
            dir: dir.into(),
            runs: Vec::new(),
            cursor: None,
            scanned: 0,
            skipped: 0,
            selection: None,
        }
    }
}

/// Which shadow lines `check runs --selection` lists.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckSelection {
    /// Every line of a shadow run.
    All,
    /// The lines whose plan would have skipped the check.
    WouldSkip,
    /// The lines that showed the plan wrong: a check the plan would have skipped that `failed` or
    /// `timed_out`, or did not start because its program or its directory is missing.
    Misses,
}

/// The counts `check runs --selection` gives: every shadow line the other filters take, by check.
/// They count lines read, not distinct keys: a line the files hold twice counts twice, so `lines`
/// can exceed the lines the pages list.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckSelectionOut {
    /// The shadow lines counted.
    pub lines: u64,
    /// Those whose plan would have skipped the check.
    pub would_skip: u64,
    /// Those that were misses (a would-be skip that failed, timed out, or could not start for its
    /// program or its directory).
    pub misses: u64,
    /// The counts of each check, sorted by name bytewise: the 1,000 smallest names.
    pub checks: Vec<CheckSelectionCheckOut>,
    /// The lines of the checks `checks` does not list. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub checks_omitted: u64,
}

impl CheckSelectionOut {
    /// The counts `lines`, `would_skip` and `misses`, no check listed.
    pub fn new(lines: u64, would_skip: u64, misses: u64) -> Self {
        Self {
            lines,
            would_skip,
            misses,
            checks: Vec::new(),
            checks_omitted: 0,
        }
    }
}

/// One check's counts in a selection.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckSelectionCheckOut {
    /// The check's name.
    pub check: String,
    /// Its shadow lines counted.
    pub lines: u64,
    /// Those whose plan would have skipped it.
    pub would_skip: u64,
    /// Those that were misses.
    pub misses: u64,
}

impl CheckSelectionCheckOut {
    /// The counts of `check`.
    pub fn new(check: impl Into<String>, lines: u64, would_skip: u64, misses: u64) -> Self {
        Self {
            check: check.into(),
            lines,
            would_skip,
            misses,
        }
    }
}

/// Why a shadow run's plan could not be made.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckPlanErrorOut {
    /// The error's `E_*` code.
    pub code: String,
    /// The error's message, one line.
    pub message: String,
}

impl CheckPlanErrorOut {
    /// The error `code` with its `message`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// What a page of `check_runs` was read from.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckRunsSource {
    /// The run lines' files of a host: diagnostics that `check run` appended there.
    RunLines,
}

/// `check_log` (CLI `check log`): a check's log of a run of a workspace, its last lines; or,
/// with `failed`, the logs of the checks of a run that did not pass. Exactly one of `check` and
/// `failed` is given. Reads only: no lock, nothing written.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLogReq {
    /// The workspace, by its name in the store's registry.
    pub workspace: String,
    /// The check whose log to read. Omitted with `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Read the logs of the checks of the run that did not pass, instead of one check's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// The run, by its id; when omitted, the newest run of the workspace that ran `check`, or
    /// with `failed` the newest run of the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The most lines to give of a log, the last ones: 1 to 100,000; 1,000 when omitted. With
    /// `failed`, of each log.
    #[serde(default = "default_log_tail")]
    pub tail: usize,
}

impl CheckLogReq {
    /// The last lines of `check`'s log of the newest run of `workspace` that ran it.
    pub fn new(workspace: impl Into<String>, check: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            check: Some(check.into()),
            failed: false,
            run: None,
            tail: DEFAULT_CHECK_LOG_TAIL,
        }
    }

    /// The last lines of the log of each check that did not pass in the newest run of
    /// `workspace`.
    pub fn failed(workspace: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            check: None,
            failed: true,
            run: None,
            tail: DEFAULT_CHECK_LOG_TAIL,
        }
    }
}

/// The default [`CheckLogReq::tail`]: 1,000 lines.
pub const DEFAULT_CHECK_LOG_TAIL: usize = 1_000;

/// The most lines [`CheckLogReq::tail`] may ask for, and the most lines the failed checks' logs
/// of one answer hold together.
pub const MAX_CHECK_LOG_TAIL: usize = 100_000;

/// The most logs one answer of the failed checks' logs holds: the rest are named and counted.
pub const MAX_FAILED_LOGS: usize = 20;

/// `check_log`: lines of a check's log, and whether it has ended. `check log --follow` prints one
/// of these first, then one for each batch of lines the check writes, the last with `ended`.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLogResp {
    /// As the run's: `true` for a run of the directory form.
    pub vouched: bool,
    /// The run's id.
    pub run: String,
    /// The check's name.
    pub check: String,
    /// The log's path on the host it ran on. Omitted for a check the run never started
    /// (`not_run`) or skipped (`skipped`), which has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// Whether the log is complete: no line follows.
    pub ended: bool,
    /// How it ended, when `ended`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<CheckLogEnd>,
    /// The check's outcome, when `ended_by` is `end`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<CheckOutcome>,
    /// The check's milliseconds, when its log's `end` line gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The number of the first line given, from 1.
    pub first_line: u64,
    /// The log's lines so far.
    pub total_lines: u64,
    /// The lines given, in order.
    pub lines: Vec<CheckLogLineOut>,
    /// With `failed`: every check of the run that did not pass, in run order; `check` is the
    /// first of them. Omitted for one check's log.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// With `failed`: the logs of the failed checks after the first, in run order. Omitted when
    /// there is no other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<CheckLogMoreOut>,
    /// With `failed`: the failed checks whose logs this answer leaves out, past 20 logs or
    /// 100,000 lines; `failed` names them. Omitted when 0.
    #[serde(default, skip_serializing_if = "crate::ops::is_zero")]
    pub logs_omitted: u64,
}

impl CheckLogResp {
    /// The log of `check` of run `run`, vouched for or not; not ended, no line.
    pub fn new(vouched: bool, run: impl Into<String>, check: impl Into<String>) -> Self {
        Self {
            vouched,
            run: run.into(),
            check: check.into(),
            log: None,
            ended: false,
            ended_by: None,
            outcome: None,
            duration_ms: None,
            first_line: 1,
            total_lines: 0,
            lines: Vec::new(),
            failed: Vec::new(),
            more: Vec::new(),
            logs_omitted: 0,
        }
    }
}

/// The log of one more failed check, in an answer of the failed checks' logs: what `check_log`
/// answers for that check alone, key for key.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLogMoreOut {
    /// As the run's: `true` for a run of the directory form.
    pub vouched: bool,
    /// The run's id.
    pub run: String,
    /// The check's name.
    pub check: String,
    /// The log's path on the host it ran on. Omitted for a check the run never started, which
    /// has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// Whether the log is complete: no line follows.
    pub ended: bool,
    /// How it ended, when `ended`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<CheckLogEnd>,
    /// The check's outcome, when `ended_by` is `end`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<CheckOutcome>,
    /// The check's milliseconds, when its log's `end` line gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The number of the first line given, from 1.
    pub first_line: u64,
    /// The log's lines so far.
    pub total_lines: u64,
    /// The lines given, in order.
    pub lines: Vec<CheckLogLineOut>,
}

impl From<CheckLogResp> for CheckLogMoreOut {
    /// `log`, one check's log, as one more of an answer: its own keys, and none of `failed`,
    /// `more` and `logs_omitted`.
    fn from(log: CheckLogResp) -> Self {
        Self {
            vouched: log.vouched,
            run: log.run,
            check: log.check,
            log: log.log,
            ended: log.ended,
            ended_by: log.ended_by,
            outcome: log.outcome,
            duration_ms: log.duration_ms,
            first_line: log.first_line,
            total_lines: log.total_lines,
            lines: log.lines,
        }
    }
}

/// One line of a check's log.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckLogLineOut {
    /// Its number in the log, from 1.
    pub n: u64,
    /// Its time: milliseconds since the check's start. Omitted for a line of `other`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    /// Where it came from.
    pub stream: CheckLogStream,
    /// Its text.
    pub text: String,
}

impl CheckLogLineOut {
    /// Line `n` of `stream`, `text`, with no time.
    pub fn new(n: u64, stream: CheckLogStream, text: impl Into<String>) -> Self {
        Self {
            n,
            at_ms: None,
            stream,
            text: text.into(),
        }
    }
}

/// Where a line of a check's log came from.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckLogStream {
    /// The check's stdout.
    Out,
    /// The check's stderr.
    Err,
    /// The runner's own line: `start`, `section`, `cut` or `end`, and a JSON object.
    Run,
    /// A line not in the log's format, as a check writing into its own log could leave.
    Other,
}

/// How a check's log ended.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckLogEnd {
    /// Its `end` line, or the run's record of a check it never started.
    End,
    /// The run's lock was let go with no `end` line: the runner died.
    RunnerGone,
}

fn default_runs_limit() -> usize {
    DEFAULT_CHECK_RUNS_LIMIT
}

fn default_log_tail() -> usize {
    DEFAULT_CHECK_LOG_TAIL
}

fn default_rev() -> Rev {
    Rev::from("main")
}

fn default_stages() -> Vec<CheckStage> {
    vec![CheckStage::BeforeLand]
}

// ---- check record (M7-C1, M32-2) ----

/// A check record's state: the store's Check fact type, frozen with it.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckRecordState {
    /// Not final: the check runs, or waits to.
    Pending,
    /// The check passed: the only pass.
    Passed,
    /// The check failed.
    Failed,
    /// The check ran out of time.
    TimedOut,
    /// The check was cancelled.
    Cancelled,
    /// The infrastructure failed, not the check: a check that could not be started among them.
    Error,
    /// Final, neither a pass nor a failure.
    Neutral,
}

impl CheckRecordState {
    /// Every state, in the store's order.
    pub const ALL: [CheckRecordState; 7] = [
        Self::Pending,
        Self::Passed,
        Self::Failed,
        Self::TimedOut,
        Self::Cancelled,
        Self::Error,
        Self::Neutral,
    ];

    /// Its name, as the wire and the CLI write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Error => "error",
            Self::Neutral => "neutral",
        }
    }

    /// The state named `name`; `None` for a name no state has.
    pub fn parse(name: &str) -> Option<CheckRecordState> {
        Self::ALL.into_iter().find(|state| state.as_str() == name)
    }
}

/// How many findings of each level a check report counts, the ones it lists and the ones it
/// does not.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReportCounts {
    /// Findings at level `error`.
    pub error: u64,
    /// Findings at level `warning`.
    pub warning: u64,
    /// Findings at level `note`.
    pub note: u64,
}

impl CheckReportCounts {
    /// `error`, `warning` and `note` findings.
    pub fn new(error: u64, warning: u64, note: u64) -> Self {
        Self {
            error,
            warning,
            note,
        }
    }
}

/// A check record's report, version 1, stored as a blob beside the record: at most 1 MiB
/// encoded, at most 1,000 findings listed. `check record --report` refuses a file holding a field
/// this version does not know.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReportBlob {
    /// The report's version: 1.
    pub version: u32,
    /// The findings it lists, at most 1,000.
    pub findings: Vec<CheckFindingOut>,
    /// How many findings the check reported, those not listed among them.
    pub findings_total: u64,
    /// How many findings of each level the check reported.
    pub counts: CheckReportCounts,
    /// The digest of the check's log: 64 hex digits. Omitted when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_digest: Option<String>,
    /// How long the check ran, in milliseconds. Omitted when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// When the check started, in Unix seconds. Omitted when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
}

impl CheckReportBlob {
    /// A version 1 report of `findings`, all of them listed and counted by level.
    pub fn new(findings: Vec<CheckFindingOut>) -> Self {
        let mut counts = CheckReportCounts::default();
        for finding in &findings {
            match finding.level {
                CheckFindingLevel::Error => counts.error += 1,
                CheckFindingLevel::Warning => counts.warning += 1,
                _ => counts.note += 1,
            }
        }
        Self {
            version: 1,
            findings_total: u64::try_from(findings.len()).unwrap_or(u64::MAX),
            findings,
            counts,
            log_digest: None,
            duration_ms: None,
            started_at: None,
        }
    }
}

/// `check_record`: write a check's result on a tree as a check record, under the check key the
/// store computes for that check of the tree's check file. The same record again is written once
/// when it is the last under its key for its stage, completed at the same time (a result with no
/// completion time completes when it is recorded, so only a repeat within the same second) and
/// the held record is at most a day old: the answer is that record, `replayed`. A re-run records
/// a new result. Give `rev` or `tree`, not both.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRecordReq {
    /// The changeset whose tree the result is about. Give this or `tree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<Rev>,
    /// The tree the result is about, by its full id. Give this or `rev`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The check, by its name in the tree's check file.
    pub check: String,
    /// The result.
    pub state: CheckRecordState,
    /// What the result was, in one line: 1 to 255 bytes, no control characters.
    pub summary: String,
    /// The stage the result is for, one of the check's stages; `before-land` when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The report, stored as a blob beside the record. Omitted for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<CheckReportBlob>,
    /// The check key the caller expects, 64 hex digits: another key is refused
    /// (`E_INVALID_ARG`, `details.reason` `key_mismatch`, `details.key` the store's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_key: Option<String>,
    /// When the check completed, in Unix seconds, no later than the record's time; 0 (the
    /// default) for the record's own time.
    #[serde(default)]
    pub completed_at: i64,
}

impl CheckRecordReq {
    /// A result of `check` on the tree of `rev`: `state`, `summary`, stage `before-land`, no
    /// report, no expected key, completed at the record's time.
    pub fn new(
        rev: impl Into<Rev>,
        check: impl Into<String>,
        state: CheckRecordState,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            rev: Some(rev.into()),
            tree: None,
            check: check.into(),
            state,
            summary: summary.into(),
            stage: None,
            report: None,
            expect_key: None,
            completed_at: 0,
        }
    }
}

/// `check_record`'s answer: the record written, or the same one found.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "two independent facts of an answer, each a key of the wire type"
)]
#[non_exhaustive]
pub struct CheckRecordResp {
    /// The record's id: 64 hex digits.
    pub record: String,
    /// The tree it is about: a full id.
    pub tree: String,
    /// The check's name.
    pub check: String,
    /// The check key it is under: 64 hex digits.
    pub key: String,
    /// The result.
    pub state: CheckRecordState,
    /// The stage it is for.
    pub stage: String,
    /// Whether the store held the same record already, and nothing was written.
    pub replayed: bool,
    /// Whether the result counts towards a gate.
    pub counted: bool,
}

impl CheckRecordResp {
    /// A new record, counted.
    pub fn new(
        record: impl Into<String>,
        tree: impl Into<String>,
        check: impl Into<String>,
        key: impl Into<String>,
        outcome: CheckRecordState,
        stage: impl Into<String>,
    ) -> Self {
        Self {
            record: record.into(),
            tree: tree.into(),
            check: check.into(),
            key: key.into(),
            state: outcome,
            stage: stage.into(),
            replayed: false,
            counted: true,
        }
    }
}

/// One check record, as the store holds it.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRecordOut {
    /// The record's id: 64 hex digits.
    pub record: String,
    /// The tree it is about: a full id.
    pub tree: String,
    /// The check's name.
    pub check: String,
    /// The check key it is under: 64 hex digits.
    pub key: String,
    /// The result.
    pub state: CheckRecordState,
    /// The stage it is for.
    pub stage: String,
    /// Where it was recorded: `local`, `serve` or `forge`; `unknown` for a word a later build
    /// wrote.
    pub origin: String,
    /// Who recorded it.
    pub actor: String,
    /// When it was recorded, in Unix seconds.
    pub recorded_at: i64,
    /// When the check completed, in Unix seconds.
    pub completed_at: i64,
    /// What the result was, in one line.
    pub summary: String,
    /// The blob that holds its report: 64 hex digits. Omitted when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

impl CheckRecordOut {
    /// A record of `check` on `tree` under `key`, with no report; recorded and completed at
    /// `recorded_at`, origin `local`.
    #[allow(clippy::too_many_arguments, reason = "the record's required fields")]
    pub fn new(
        record: impl Into<String>,
        tree: impl Into<String>,
        check: impl Into<String>,
        key: impl Into<String>,
        outcome: CheckRecordState,
        stage: impl Into<String>,
        actor: impl Into<String>,
        recorded_at: i64,
    ) -> Self {
        Self {
            record: record.into(),
            tree: tree.into(),
            check: check.into(),
            key: key.into(),
            state: outcome,
            stage: stage.into(),
            origin: "local".to_owned(),
            actor: actor.into(),
            recorded_at,
            completed_at: recorded_at,
            summary: String::new(),
            report: None,
        }
    }
}

// ---- check status (M32-3, M32-9, M32-13) ----

/// `check_status` (CLI `check status`): the roll-up of a tree's checks for a stage, from the
/// check records the store holds. Give at most one of `rev`, `tree` and `git_commit`; with none,
/// the head of `target`, or of `main` when that is omitted too. Reads only: no lock, no identity,
/// nothing written.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckStatusReq {
    /// The changeset whose tree to roll up. Give this, `tree` or `git_commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<Rev>,
    /// The tree to roll up, by its full id (64 hex digits). Give this, `rev` or `git_commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The git commit whose tree to roll up, by its full oid (40 hex digits), found through the
    /// store's external id index: a commit the store neither imported nor exported is
    /// `E_REV_NOT_FOUND` (`details.reason` `git_commit_unknown`). Give this, `rev` or `tree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_commit: Option<String>,
    /// The stage to roll up; `before-land` when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CheckStage>,
    /// A ref whose head's check file is read too: a check of the stage that file defines and the
    /// tree's does not is `removed`, and fails the verdict when it is required. With a matching
    /// `[[target]]` of the store's `rules.toml` for the stage, only that rule's checks are
    /// required (`required_by` `rules`) and only their removal fails; without a rule, every
    /// check of the stage is required. With a `rules.toml` in the store, `target` must name a ref
    /// (`E_INVALID_ARG`, `details.reason` `target_not_a_ref`), and one that cannot be read
    /// refuses the call (`E_POLICY_DENIED`, `rules_file_invalid`). With none of `rev`, `tree` and
    /// `git_commit`, the tree is this ref's head. Omitted: the tree's file only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Only these checks are listed in `checks`, each a check of the stage, a name the rules
    /// require that no file defines, or one `removed`; empty (the default): every one. The
    /// verdict and `required_count` always cover every required check of the stage, whatever is
    /// listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
}

impl CheckStatusReq {
    /// The roll-up of the head of `main` for `before-land`, every check.
    pub fn new() -> Self {
        Self::default()
    }
}

/// `check_wait` (CLI `check wait`): wait until every required check of a tree's stage has a final
/// result, then answer the roll-up `check_status` gives. The subject and the narrowing are
/// `check_status`'s; a roll-up that stays `pending` past `timeout_s`, or whose results do not
/// change for `stall_s`, is `E_CHECK_PENDING`, and one that fails is `E_CHECK_FAILED`. Reads only:
/// no lock, no identity, nothing written.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckWaitReq {
    /// The changeset whose tree to roll up. Give this, `tree` or `git_commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<Rev>,
    /// The tree to roll up, by its full id (64 hex digits). Give this, `rev` or `git_commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The git commit whose tree to roll up, by its full oid (40 hex digits), found through the
    /// store's external id index: a commit the store neither imported nor exported is
    /// `E_REV_NOT_FOUND` (`details.reason` `git_commit_unknown`). Give this, `rev` or `tree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_commit: Option<String>,
    /// The stage to roll up; `before-land` when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CheckStage>,
    /// A ref whose head's check file is read too: a check of the stage that file defines and the
    /// tree's does not is `removed`, and fails the verdict when it is required. With a matching
    /// `[[target]]` of the store's `rules.toml` for the stage, only that rule's checks are
    /// required (`required_by` `rules`) and only their removal fails; without a rule, every
    /// check of the stage is required. With a `rules.toml` in the store, `target` must name a ref
    /// (`E_INVALID_ARG`, `details.reason` `target_not_a_ref`), and one that cannot be read
    /// refuses the call (`E_POLICY_DENIED`, `rules_file_invalid`). With none of `rev`, `tree` and
    /// `git_commit`, the tree is this ref's head. Omitted: the tree's file only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Only these checks are listed in `checks` of a pass, each a check of the stage, a name the
    /// rules require that no file defines, or one `removed`; empty (the default): every one. The verdict, `required_count`, the failing and
    /// waiting checks of an error and the stall always cover every required check of the stage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
    /// The most seconds to wait: 3,600 when omitted on the command line, 60 over MCP; at most
    /// 86,400, over MCP 600. 0 looks once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u64>,
    /// Ends the wait with `stalled` when no required check's result changed for this long: 600
    /// when omitted; at most 86,400.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_s: Option<u64>,
}

impl CheckWaitReq {
    /// A wait on the roll-up of the head of `main` for `before-land`, every check, the default
    /// timeout and stall.
    pub fn new() -> Self {
        Self::default()
    }
}

/// What a check's roll-up reads as: a final state a counted record gave, `pending`, or what no
/// counted record gives.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckStatusState {
    /// The latest counted final result passed, and has not expired.
    Passed,
    /// It failed.
    Failed,
    /// It ran out of time.
    TimedOut,
    /// It was cancelled.
    Cancelled,
    /// The infrastructure failed, not the check.
    Error,
    /// It was final, neither a pass nor a failure: not a pass.
    Neutral,
    /// No counted final result, and a counted `pending` one for this tree.
    Pending,
    /// No counted result at all.
    Missing,
    /// The latest counted final result is not to be trusted any more: see `expired_by`. Never a
    /// pass.
    Expired,
}

/// Why a result reads `expired`, computed when it is read and never written.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckExpiredBy {
    /// A `passed` result older than its check's `max_age_s`.
    MaxAge,
    /// A result recorded under a definition of the check that has been replaced.
    DefinitionReplaced,
    /// A result recorded in the future: its time is more than 300 seconds past the clock.
    Clock,
}

/// What a check that is not decided is waiting for.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckWaitsOn {
    /// A record: a result recorded for the check on this tree or one with the same key.
    Record,
}

/// What makes a check required.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckRequiredBy {
    /// Every check of the stage in the tree's check file is required.
    Stage,
    /// The store's rules.toml names the target's required checks for this stage; the stage's
    /// other checks are listed, not required.
    Rules,
}

/// The roll-up's verdict. `passed` only when there is a required check and every one of them
/// passed.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckVerdict {
    /// No check is required: never `passed`.
    None,
    /// A required check's latest counted result is final and not a pass, or a check the target
    /// defines is `removed`.
    Failed,
    /// Every required check passed, and none has expired.
    Passed,
    /// Otherwise: some required check is pending, missing or expired.
    Pending,
}

/// One check record as the roll-up shows it.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckStatusRecordOut {
    /// The record's id: 64 hex digits.
    pub id: String,
    /// The tree it is about: a full id. Another than the rolled-up tree's when the check's key is
    /// the same there.
    pub tree: String,
    /// The result it holds.
    pub state: CheckRecordState,
    /// The stage it is for.
    pub stage: String,
    /// Where it was recorded: `local`, `serve` or `forge`; `unknown` for a word a later build
    /// wrote.
    pub origin: String,
    /// Who recorded it.
    pub recorded_by: String,
    /// When it was recorded, in Unix seconds.
    pub at: i64,
    /// When the check completed, in Unix seconds; 0 when it gave none (the record's own time).
    pub completed_at: i64,
    /// How old it is, in seconds: from `completed_at` when set, else from `at`, never from a time
    /// later than `at`, and never negative.
    pub age_s: u64,
    /// What the result was, in one line.
    pub summary: String,
    /// The blob that holds its report: 64 hex digits. Omitted when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

impl CheckStatusRecordOut {
    /// A record `id` of `tree`, result `outcome` for `stage`, recorded by `recorded_by` at `at`,
    /// `age_s` old; completed at its own time, local, with no summary or report.
    #[allow(clippy::too_many_arguments, reason = "the record's required fields")]
    pub fn new(
        id: impl Into<String>,
        tree: impl Into<String>,
        outcome: CheckRecordState,
        stage: impl Into<String>,
        recorded_by: impl Into<String>,
        at: i64,
        age_s: u64,
    ) -> Self {
        Self {
            id: id.into(),
            tree: tree.into(),
            state: outcome,
            stage: stage.into(),
            origin: "local".to_owned(),
            recorded_by: recorded_by.into(),
            at,
            completed_at: 0,
            age_s,
            summary: String::new(),
            report: None,
        }
    }
}

/// One check of a roll-up: a required one, or with the store's rules a listed one that is not.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "four independent facts of a check, each a key of the wire type"
)]
#[non_exhaustive]
pub struct CheckStatusCheckOut {
    /// The check's name.
    pub name: String,
    /// Whether it is required: by the stage, or by the store's rules for the target
    /// (`required_by` says which).
    pub required: bool,
    /// What it reads as.
    pub state: CheckStatusState,
    /// Its check key on the tree: 64 hex digits.
    pub key: String,
    /// The digest of its definition in the tree's check file: 64 hex digits.
    pub definition_digest: String,
    /// The `max_age_s` in force, when there is one: the tree's own, or with `target`, the stricter
    /// (the smaller) of the tree's and the target's for the same check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_s: Option<u64>,
    /// With `target`: the check is in both check files and its definition digest differs between
    /// them, or, with `required_by` `rules`, it is required and only the tree's file defines it (a
    /// required check a change introduces counts as a changed definition). Omitted when false. It
    /// does not change the verdict.
    #[serde(default, skip_serializing_if = "is_false")]
    pub definition_changed: bool,
    /// The record `state` comes from: the latest counted final result, or the pending one shown,
    /// or the expired one. Omitted for `missing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<CheckStatusRecordOut>,
    /// Whether `record` is about another tree, with the same key.
    pub reused: bool,
    /// Why `state` is `expired`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_by: Option<CheckExpiredBy>,
    /// What it waits for: `record`, for `missing`, `pending` and `expired`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_on: Option<CheckWaitsOn>,
    /// How long the `pending` record shown has been pending, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_s: Option<u64>,
    /// How many records for this check on this tree's key and stage the store holds that do not
    /// count (their recorder is not granted the check now), those past retention excepted.
    /// Counted, never shown.
    pub uncounted: u64,
    /// True for a required name that no check file defines: judged under its outside key, with no
    /// definition.
    #[serde(default, skip_serializing_if = "is_false")]
    pub outside: bool,
    /// For a required name that no check file defines, one sentence saying that nothing can be
    /// recorded for it yet. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl CheckStatusCheckOut {
    /// A required check in `state`, with its `key` and `definition_digest`: no record, not reused,
    /// nothing uncounted.
    pub fn new(
        name: impl Into<String>,
        state: CheckStatusState,
        key: impl Into<String>,
        definition_digest: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            required: true,
            state,
            key: key.into(),
            definition_digest: definition_digest.into(),
            max_age_s: None,
            definition_changed: false,
            record: None,
            reused: false,
            expired_by: None,
            waits_on: None,
            waiting_s: None,
            uncounted: 0,
            outside: false,
            note: None,
        }
    }
}

/// A counted result for the tree under a name its check file does not define: shown, never
/// required.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckOutsideOut {
    /// The name the record is under.
    pub name: String,
    /// Its state.
    pub state: CheckRecordState,
    /// The record: the latest counted final one, else the latest counted pending one.
    pub record: CheckStatusRecordOut,
}

impl CheckOutsideOut {
    /// The result `record` under `name`.
    pub fn new(name: impl Into<String>, record: CheckStatusRecordOut) -> Self {
        Self {
            name: name.into(),
            state: record.state,
            record,
        }
    }
}

/// Why no record counts: the access file cannot be used.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckUncountedOut {
    /// `no_access_file` (the store has none) or `access_file_invalid` (it cannot be read).
    pub reason: String,
    /// The refusal's words, as the access file's own refusal gives them: for an invalid file,
    /// its error line.
    pub message: String,
}

impl CheckUncountedOut {
    /// No record counts, for `reason`, in these `message` words.
    pub fn new(reason: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            message: message.into(),
        }
    }
}

/// `check_status`'s answer: each required check's latest counting result, and the verdict. With
/// `target` and a matching rule in the store's `rules.toml`, only the rule's checks are required
/// (the stage's other checks are listed, not required); without a rule, every check of the stage
/// is. A roll-up that reads red is still an answer.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckStatusResp {
    /// The tree rolled up: a full id.
    pub tree: String,
    /// The changeset `rev` or `git_commit` named, or the head `target` or `main` gave. Omitted
    /// for a tree named by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changeset: Option<String>,
    /// The ref whose check file was compared, when `target` was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The stage rolled up.
    pub stage: CheckStage,
    /// The check file the tree's checks came from, as `check list` names it. Omitted when the
    /// tree holds none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The check file's `version`. Omitted unless `file` is `.swarmops/checks.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// What makes a check required.
    pub required_by: CheckRequiredBy,
    /// How many checks are required: those of the stage in the tree's file, or with
    /// `required_by` `rules` the names the rules list, whatever `checks` lists.
    pub required_count: u64,
    /// Whether `checks` was narrowed by the request's `checks`: the verdict and `required_count`
    /// still cover every required check. Omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub narrowed: bool,
    /// The roll-up: `none`, `failed`, `passed` or `pending`.
    pub verdict: CheckVerdict,
    /// The checks listed, by name.
    pub checks: Vec<CheckStatusCheckOut>,
    /// The checks of the stage that `target`'s file defines and the tree's does not, by name.
    /// Only a required one fails the verdict: with a matching rule, a name the rule lists; without
    /// one, every removed check. Empty without `target`.
    pub removed: Vec<String>,
    /// The names of `removed` that are required: only these fail the verdict, and `check wait`
    /// lists only these. Without a matching rule every removed check is required; with one, those
    /// the rule lists. Omitted when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_required: Vec<String>,
    /// Counted results for the tree and stage under names no check file read defines, by name, at
    /// most 100; never required.
    pub outside: Vec<CheckOutsideOut>,
    /// How many more such names there were. Omitted when none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub outside_omitted: u64,
    /// The days results stay in the roll-up: the access file's `[checks] retention_days`, 90 when
    /// it names none or the file cannot be used.
    pub retention_days: u32,
    /// Set when no record counts because the access file cannot be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncounted_because: Option<CheckUncountedOut>,
}

/// Whether `n` is 0, for a count that is left out then.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if takes a reference"
)]
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Whether `flag` is false, for a flag that is left out then.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if takes a reference"
)]
fn is_false(flag: &bool) -> bool {
    !*flag
}

impl CheckStatusResp {
    /// A roll-up of `tree` for `stage` with `verdict` over `required_count` required checks listed
    /// in `checks`: no file, no changeset, no target, nothing removed or outside, 90 days.
    pub fn new(
        tree: impl Into<String>,
        stage: CheckStage,
        verdict: CheckVerdict,
        required_count: u64,
        checks: Vec<CheckStatusCheckOut>,
    ) -> Self {
        Self {
            tree: tree.into(),
            changeset: None,
            target: None,
            stage,
            file: None,
            version: None,
            required_by: CheckRequiredBy::Stage,
            required_count,
            narrowed: false,
            verdict,
            checks,
            removed: Vec::new(),
            removed_required: Vec::new(),
            outside: Vec::new(),
            outside_omitted: 0,
            retention_days: 90,
            uncounted_because: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::Value;

    use super::{CheckOutcome, CheckRunLine, CheckStage};

    /// The names of the properties `T`'s schema declares.
    fn properties<T: schemars::JsonSchema>() -> BTreeSet<String> {
        let schema = schemars::schema_for!(T).to_value();
        let names = schema["properties"].as_object().map(|p| p.keys().cloned());
        names.into_iter().flatten().collect()
    }

    /// A run line with every field set writes each of them, the schema names exactly those, and
    /// the line reads back.
    #[test]
    fn every_run_line_field_is_in_the_schema() {
        // 1. Every field set.
        let run = "0193a5b0-0000-7000-8000-000000000001";
        let mut line = CheckRunLine::new(1, run, "unit", CheckStage::Manual, CheckOutcome::Failed);
        line.attempt = 2;
        line.tree = Some("ab".repeat(32));
        line.vouched = true;
        line.workspace = Some("w".to_owned());
        line.definition_digest = "cd".repeat(32);
        line.wait_ms = 3;
        line.group = Some("heavy".to_owned());
        line.group_wait_ms = Some(250);
        line.not_started = Some("dir".to_owned());
        line.shadow = true;
        line.plan = Some("not_applicable".to_owned());
        line.plan_reason = Some("no_input_changed".to_owned());
        line.duration_ms = 4;
        line.exit_code = Some(5);
        line.findings = 6;
        line.labels = vec!["linux".to_owned()];
        line.peak_rss_kib = Some(7);
        line.run_dir = Some("/runs/r".to_owned());

        // 2. Written, its keys are the schema's properties, in the struct's order, and it reads
        //    back.
        let text = serde_json::to_string(&line).unwrap();
        let Value::Object(written) = serde_json::from_str(&text).unwrap() else {
            panic!("a run line is written as an object");
        };
        let keys: BTreeSet<String> = written.keys().cloned().collect();
        assert_eq!(
            keys,
            properties::<CheckRunLine>(),
            "fields against the schema"
        );
        assert!(text.starts_with(r#"{"at":1,"run":"#), "{text}");
        let read: CheckRunLine = serde_json::from_value(Value::Object(written)).unwrap();
        assert_eq!(read, line, "read back");
    }

    /// A line of the fewest keys reads, with a key no build knows; one without a required key
    /// does not.
    #[test]
    fn a_run_line_reads_with_its_required_keys_alone() {
        let least = serde_json::json!({
            "at": 1, "run": "r", "check": "unit", "attempt": 1, "stage": "before-land",
            "vouched": false, "definition_digest": "", "wait_ms": 0, "duration_ms": 0,
            "outcome": "passed", "later": true,
        });
        let read: CheckRunLine = serde_json::from_value(least.clone()).unwrap();
        let built = CheckRunLine::new(1, "r", "unit", CheckStage::BeforeLand, CheckOutcome::Passed);
        assert_eq!(read, built, "the constructor's defaults");
        let mut short = least;
        short.as_object_mut().unwrap().remove("outcome");
        assert!(
            serde_json::from_value::<CheckRunLine>(short).is_err(),
            "no outcome"
        );
    }
}
