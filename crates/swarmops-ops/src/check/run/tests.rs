//! `check run` in the directory form: selection, outcomes, the environment, the runs kept.

use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;
use swarmops_api::{CheckOutcome, CheckReportState, CheckStage, OpError};
use swarmops_store::utf8_path;

use super::*;
use crate::check::log::{Kind, parse};

/// A directory holding `.swarmops/checks.toml` with `checks`, and a runs root beside it.
fn tree(checks: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(std::fs::canonicalize(tmp.path()).unwrap()).unwrap();
    let dir = base.join("tree");
    std::fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::fs::write(
        dir.join(".swarmops/checks.toml"),
        format!("version = 1\n{checks}"),
    )
    .unwrap();
    (tmp, dir, base.join("runs"))
}

/// The caller's environment of the tests: a few names, one of them secret-looking.
fn caller(name: &str) -> Option<OsString> {
    match name {
        "PATH" => Some(OsString::from("/usr/bin:/bin")),
        "HOME" => Some(OsString::from("/home/agent")),
        "FOO" => Some(OsString::from("bar")),
        "SWARMOPS_TEST_LEAK" => Some(OsString::from("1")),
        "SWARMOPS_CHECK_NAME" => Some(OsString::from("forged")),
        _ => None,
    }
}

/// Runs the `stage` checks `names` of `dir`, runs below `runs`, passing `pass`.
fn run(dir: &Path, runs: &Path, names: &[&str], pass: &[&str]) -> Result<CheckRunResp, OpError> {
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.to_owned());
    opts.pass = pass.iter().map(|p| (*p).to_owned()).collect();
    let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    run_dir(dir, CheckStage::BeforeLand, &names, &opts)
}

/// The run an `E_CHECK_FAILED` carries.
fn run_of(error: &OpError) -> CheckRunResp {
    assert_eq!(error.code, "E_CHECK_FAILED", "{error:?}");
    serde_json::from_value(error.details["run"].clone()).unwrap()
}

/// The names of the variables a check printed with `/usr/bin/env` into its log.
fn printed(log: &str) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(log).unwrap();
    let mut vars: Vec<(String, String)> = (parse(&text).into_iter())
        .filter(|line| line.kind == Kind::Out)
        .filter_map(|line| {
            let (name, value) = line.text.split_once('=')?;
            Some((name.to_owned(), value.to_owned()))
        })
        .collect();
    vars.sort();
    vars
}

/// One passing and one failing check: both run, in name order; the run is `E_CHECK_FAILED`
/// naming the failing one with its exit code and tails, the passing one without tails.
#[test]
fn a_failing_check_fails_the_run_and_every_check_runs() {
    let (_tmp, dir, runs) = tree(
        "[check.ok]\nargv = [\"/usr/bin/true\"]\n\
         [check.bad]\nargv = [\"/bin/sh\", \"-c\", \"echo out; echo boom >&2; exit 3\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    assert_eq!(
        error.message,
        "1 of 2 checks did not pass: bad failed (exit 3)"
    );
    let resp = run_of(&error);
    let names: Vec<(&str, CheckOutcome)> = resp
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.outcome))
        .collect();
    assert_eq!(
        names,
        [("bad", CheckOutcome::Failed), ("ok", CheckOutcome::Passed)]
    );
    assert_eq!(resp.failed, ["bad"]);
    let bad = &resp.checks[0];
    assert_eq!(
        (bad.exit_code, bad.stderr_tail.as_deref()),
        (Some(3), Some("boom\n"))
    );
    assert_eq!(bad.stdout_tail.as_deref(), Some("out\n"));
    assert_eq!(resp.checks[1].stdout_tail, None);
    assert!(resp.vouched && !resp.cancelled && resp.tree.is_none());
    assert!(error.hint.unwrap().contains("check log bad --dir"));

    // The record says the run ended, with the same result.
    let record: Value =
        serde_json::from_slice(&std::fs::read(Path::new(&resp.dir).join(RUN_FILE)).unwrap())
            .unwrap();
    assert_eq!(
        (&record["format"], &record["state"]),
        (&Value::from(1), &Value::from("ended"))
    );
    assert_eq!(record["result"], serde_json::to_value(&resp).unwrap());
}

/// The record of a run that still runs holds each check ended so far: the second check, which
/// reads it, finds the first one's failure there, the state still `running`.
#[test]
fn a_running_record_holds_what_ended() {
    let reads = r#"record="${SWARMOPS_CHECK_REPORT%/checks/*}/run.json"
/usr/bin/grep -q '"state": "running"' "$record" || exit 3
/usr/bin/grep -q '"outcome": "failed"' "$record" || exit 4"#;
    let reads = toml::Value::from(reads);
    let (_tmp, dir, runs) = tree(&format!(
        "[check.a-bad]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\n\
         [check.b-reads]\nargv = [\"/bin/sh\", \"-c\", {reads}]\n",
    ));
    let resp = run_of(&run(&dir, &runs, &[], &[]).unwrap_err());
    let outcomes: Vec<(&str, CheckOutcome, Option<i32>)> = (resp.checks.iter())
        .map(|c| (c.name.as_str(), c.outcome, c.exit_code))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("a-bad", CheckOutcome::Failed, Some(1)),
            ("b-reads", CheckOutcome::Passed, Some(0))
        ]
    );
}

/// A check of `.swarmops/checks.toml` gets the pinned variables and, of the caller's, only the
/// fixed list and what `--pass` names; a pinned name is never the caller's.
#[test]
fn a_check_gets_the_pinned_variables_and_only_those_listed() {
    let (_tmp, dir, runs) = tree("[check.env]\nargv = [\"/usr/bin/env\"]\n");
    let resp = run(&dir, &runs, &[], &[]).unwrap();
    assert_eq!(resp.inherited_env, ["HOME", "PATH"]);
    assert!(!resp.inherited_all);
    let vars = printed(resp.checks[0].log.as_deref().unwrap());
    let names: Vec<&str> = vars.iter().map(|(n, _)| n.as_str()).collect();
    let mut want = vec![
        "HOME",
        "PATH",
        env::ENV_ARTIFACTS,
        env::ENV_ATTEMPT,
        env::ENV_CHANGED,
        env::ENV_NAME,
        env::ENV_OUTPUTS,
        env::ENV_REPORT,
        env::ENV_RUN,
        env::ENV_STAGE,
        env::ENV_SUMMARY,
        env::ENV_TREE,
    ];
    want.sort_unstable();
    assert_eq!(names, want);
    let value = |name: &str| {
        vars.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(value(env::ENV_NAME), Some("env"));
    assert_eq!(value(env::ENV_STAGE), Some("before-land"));
    assert_eq!(value(env::ENV_TREE), Some(""));
    assert_eq!(value(env::ENV_RUN), Some(resp.run.as_str()));
    let own = format!("{}/checks/env", resp.dir);
    assert_eq!(
        value(env::ENV_REPORT),
        Some(format!("{own}/report.jsonl").as_str())
    );
    assert!(Path::new(&own).join("artifacts").is_dir());
    assert!(!Path::new(&own).join("report.jsonl").exists());

    // With --pass FOO, FOO too; a name the caller has not set is left out.
    let resp = run(&dir, &runs, &[], &["FOO", "UNSET_HERE"]).unwrap();
    assert_eq!(resp.inherited_env, ["FOO", "HOME", "PATH"]);
    let vars = printed(resp.checks[0].log.as_deref().unwrap());
    assert!(vars.contains(&("FOO".to_owned(), "bar".to_owned())));
    assert!(
        !vars
            .iter()
            .any(|(n, _)| n == "SWARMOPS_TEST_LEAK" || n == "UNSET_HERE")
    );
}

/// `--pass` takes a variable's name, not a pinned one, at most 64 of them.
#[test]
fn a_bad_pass_is_refused_before_anything_runs() {
    let (_tmp, dir, runs) = tree("[check.ok]\nargv = [\"/usr/bin/true\"]\n");
    for bad in [
        "",
        "1A",
        "A-B",
        "SWARMOPS_CHECK_NAME",
        "SWARMOPS_WS",
        &"A".repeat(129),
    ] {
        let error = run(&dir, &runs, &[], &[bad]).unwrap_err();
        assert_eq!(
            (error.code.as_str(), &error.details["reason"]),
            ("E_INVALID_ARG", &Value::from("pass")),
            "{bad:?}"
        );
    }
    let many: Vec<String> = (0..65).map(|n| format!("V{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(
        run(&dir, &runs, &[], &many).unwrap_err().details["reason"],
        "pass"
    );
    assert!(!runs.exists(), "nothing ran");
}

/// The legacy check keeps the caller's whole environment, the pinned names set over it.
#[test]
fn the_legacy_check_inherits_everything() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = utf8_path::from_path_buf(std::fs::canonicalize(tmp.path()).unwrap()).unwrap();
    std::fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::fs::write(
        dir.join(".swarmops/workspaces.json"),
        r#"{"check": {"argv": ["/usr/bin/env"]}}"#,
    )
    .unwrap();
    let runs = dir.join("runs");
    let resp = run(&dir, &runs, &[], &[]).unwrap();
    assert_eq!(
        (resp.file.as_str(), resp.inherited_all),
        (".swarmops/workspaces.json", true)
    );
    assert_eq!(resp.inherited_env, Vec::<String>::new());
    let vars = printed(resp.checks[0].log.as_deref().unwrap());
    let value = |name: &str| vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    assert_eq!(value(env::ENV_NAME).as_deref(), Some("default"));
    // The process's own environment reaches it: this test's PATH, whatever it is.
    assert_eq!(value("PATH"), std::env::var("PATH").ok());
}

/// Names select checks of the stage; an unknown name, one of another stage, and a selection of
/// none are refused before anything runs; a name given twice runs once.
#[test]
fn names_select_checks_of_the_stage() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/usr/bin/true\"]\n\
         [check.b]\nargv = [\"/usr/bin/true\"]\n\
         [check.m]\nargv = [\"/usr/bin/true\"]\nstages = [\"manual\"]\n",
    );
    let resp = run(&dir, &runs, &["b", "b"], &[]).unwrap();
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["b"]);
    let all = run(&dir, &runs, &[], &[]).unwrap();
    assert_eq!(all.checks.len(), 2);

    let unknown = run(&dir, &runs, &["zz"], &[]).unwrap_err();
    assert_eq!(
        (&unknown.details["reason"], &unknown.details["check"]),
        (&Value::from("check"), &Value::from("zz"))
    );
    let other = run(&dir, &runs, &["m"], &[]).unwrap_err();
    assert_eq!(other.details["reason"], "stage");
    assert_eq!(other.details["stages"], serde_json::json!(["manual"]));
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    let none = run_dir(&dir, CheckStage::Deploy, &[], &opts).unwrap_err();
    assert_eq!(
        (none.code.as_str(), &none.details["reason"]),
        ("E_INVALID_ARG", &Value::from("no_checks"))
    );
    let (_tmp2, empty, runs2) = tree("");
    std::fs::remove_file(empty.join(".swarmops/checks.toml")).unwrap();
    assert_eq!(
        run(&empty, &runs2, &[], &[]).unwrap_err().details["reason"],
        "no_checks"
    );
    assert!(!runs2.exists(), "nothing ran");
}

/// A program that does not start, and a directory that is not there, are `not_started`, each
/// with its reason; their logs hold the start and the end.
#[test]
fn a_check_that_cannot_start_is_not_started() {
    let (_tmp, dir, runs) = tree(
        "[check.gone]\nargv = [\"swarmops-no-such-program\"]\n\
         [check.nodir]\nargv = [\"/usr/bin/true\"]\ndir = \"missing\"\n",
    );
    let resp = run_of(&run(&dir, &runs, &[], &[]).unwrap_err());
    let gone = &resp.checks[0];
    assert_eq!(
        (gone.outcome, gone.not_started),
        (CheckOutcome::NotStarted, Some(CheckNotStarted::Program))
    );
    assert!(
        gone.message
            .as_deref()
            .unwrap()
            .contains("swarmops-no-such-program")
    );
    assert_eq!(gone.stdout_tail, None);
    let nodir = &resp.checks[1];
    assert_eq!(nodir.not_started, Some(CheckNotStarted::Dir));
    assert!(nodir.message.as_deref().unwrap().contains("missing"));
    let text = std::fs::read_to_string(gone.log.as_deref().unwrap()).unwrap();
    let lines = parse(&text);
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].event("start").is_some() && lines[1].event("end").is_some());
}

/// A stop flag set before the run starts runs nothing: every check `not_run`, without a log,
/// and the run `cancelled`.
#[test]
fn a_stopped_run_runs_nothing_more() {
    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let stop = AtomicBool::new(true);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs);
    opts.stop = Some(&stop);
    let error = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
    assert_eq!(error.message, "the run was stopped: 1 not run");
    let resp = run_of(&error);
    assert!(resp.cancelled);
    assert_eq!(
        (resp.checks[0].outcome, &resp.checks[0].log),
        (CheckOutcome::NotRun, &None)
    );
}

/// A directory keeps its newest 20 runs: the 21st removes the oldest, but never one whose lock
/// is held. No runs root: refused, naming the variable.
#[test]
fn a_directory_keeps_20_runs() {
    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let first = run(&dir, &runs, &[], &[]).unwrap();
    let keyed = Path::new(&first.dir).parent().unwrap().to_owned();
    let held_lock = File::open(Path::new(&first.dir).join(RUN_LOCK)).unwrap();
    held_lock.lock().unwrap();
    let count = || {
        (utf8_path::read_dir(&keyed).unwrap().flatten())
            .filter(|e| e.file_type().unwrap().is_dir())
            .count()
    };
    for _ in 0..20 {
        run(&dir, &runs, &[], &[]).unwrap();
    }
    assert_eq!(count(), 21, "the oldest's lock is held: it stays");
    held_lock.unlock().unwrap();
    run(&dir, &runs, &[], &[]).unwrap();
    assert_eq!(count(), 20);
    assert!(!Path::new(&first.dir).exists());
    assert_eq!(
        std::fs::read_to_string(keyed.join("dir")).unwrap(),
        format!("{dir}\n", dir = dir.display())
    );

    let opts = RunOpts::new(&caller);
    let nowhere = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
    assert!(nowhere.message.contains(CHECK_RUNS_DIR_ENV), "{nowhere:?}");
}

/// A lock that cannot be opened to write (another account's run, a read-only copy) is still tried
/// for the run that holds it, and one that cannot be opened at all is taken as held: either way
/// the run is not pruned. Running as root, which opens any file, the second half is passed over.
#[test]
fn a_lock_that_cannot_be_written_is_still_held() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let first = run(&dir, &runs, &[], &[]).unwrap();
    let lock_path = Path::new(&first.dir).join(RUN_LOCK);
    let held_lock = File::open(&lock_path).unwrap();
    held_lock.lock().unwrap();
    let mode = |bits: u32| {
        std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(bits)).unwrap();
    };

    // 1. Read-only: held, as it is.
    mode(0o444);
    assert!(held(&lock_path));
    held_lock.unlock().unwrap();
    assert!(!held(&lock_path));

    // 2. Unreadable: taken as held, and the run outlives the pruning of 20 runs after it.
    mode(0o000);
    if File::open(&lock_path).is_err() {
        assert!(held(&lock_path));
        for _ in 0..20 {
            run(&dir, &runs, &[], &[]).unwrap();
        }
        assert!(Path::new(&first.dir).exists());
    }
    mode(0o644);
}

/// The directories a run makes are its owner's alone: the runs root, the directory's key
/// directory and the run's own, as a workspace's `.swarmws/` is, since a log holds whatever a
/// check printed.
#[test]
fn a_run_s_directories_are_its_owner_s_alone() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let ran = run(&dir, &runs, &[], &[]).unwrap();
    let run_dir = Path::new(&ran.dir);
    let key = run_dir.parent().unwrap();
    for made in [
        &runs,
        key,
        run_dir,
        &run_dir.join("logs"),
        &run_dir.join("checks/a"),
    ] {
        let mode = std::fs::metadata(made).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode,
            RUNS_DIR_MODE,
            "{made}: {mode:o}",
            made = made.display()
        );
    }
}

/// A run of one directory removes the runs of another directory that is gone, unless one of them
/// still holds its lock; the runs of a directory that is there stay.
#[test]
fn the_runs_of_a_directory_that_is_gone_go() {
    // 1. Runs of three directories: one stays, one is removed, one is removed while running.
    let checks = "version = 1\n[check.a]\nargv = [\"/usr/bin/true\"]\n";
    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let base = dir.parent().unwrap();
    let other = |name: &str| {
        let made = base.join(name);
        std::fs::create_dir_all(made.join(".swarmops")).unwrap();
        std::fs::write(made.join(".swarmops/checks.toml"), checks).unwrap();
        made
    };
    let (kept, gone, busy) = (other("kept"), other("gone"), other("busy"));
    let key_of = |dir: &Path| {
        let ran = run(dir, &runs, &[], &[]).unwrap();
        let key = Path::new(&ran.dir).parent().unwrap().to_owned();
        (key, Path::new(&ran.dir).join(RUN_LOCK))
    };
    let (kept_key, _) = key_of(&kept);
    let (gone_key, _) = key_of(&gone);
    let (busy_key, busy_lock) = key_of(&busy);
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::remove_dir_all(&busy).unwrap();
    let lock = File::open(&busy_lock).unwrap();
    lock.lock().unwrap();

    // 2. A run of the first: the gone directory's runs go; the others stay.
    run(&dir, &runs, &[], &[]).unwrap();
    assert!(kept_key.exists() && busy_key.exists());
    assert!(!gone_key.exists());

    // 3. Its lock let go, the next run removes the busy one's too.
    lock.unlock().unwrap();
    run(&dir, &runs, &[], &[]).unwrap();
    assert!(!busy_key.exists() && kept_key.exists());
}

/// The run lines beside the runs of `resp`'s directory, in file order.
fn run_lines(resp: &CheckRunResp) -> Vec<swarmops_api::CheckRunLine> {
    let keyed = Path::new(&resp.dir).parent().unwrap();
    let text = std::fs::read_to_string(keyed.join(lines::RUN_LINES_FILE)).unwrap();
    (text.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A run of three checks leaves three lines beside the directory's runs, in run order: each
/// with the run's id and directory, its check's outcome and duration, a wait no shorter than
/// the one before, and a start at or after it.
#[test]
fn three_checks_leave_three_lines_in_run_order() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", \"sleep 0.05\"]\n\
         [check.b]\nargv = [\"/bin/sh\", \"-c\", \"exit 3\"]\n\
         [check.c]\nargv = [\"/usr/bin/true\"]\n",
    );
    let resp = run_of(&run(&dir, &runs, &[], &[]).unwrap_err());
    let lines = run_lines(&resp);
    let names: Vec<&str> = lines.iter().map(|line| line.check.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    for (line, out) in lines.iter().zip(&resp.checks) {
        assert_eq!(
            (line.run.as_str(), line.run_dir.as_deref()),
            (resp.run.as_str(), Some(resp.dir.as_str()))
        );
        assert_eq!(
            (line.outcome, line.duration_ms, line.exit_code),
            (out.outcome, out.duration_ms, out.exit_code)
        );
        assert_eq!(line.definition_digest, out.definition_digest);
        assert_eq!((line.attempt, line.stage), (1, CheckStage::BeforeLand));
        assert!(line.vouched && line.tree.is_none() && line.workspace.is_none());
        assert!(lines::valid(line), "{line:?}");
    }
    assert!(lines[0].wait_ms <= lines[1].wait_ms && lines[1].wait_ms <= lines[2].wait_ms);
    assert!(lines[1].wait_ms >= 50, "b waited for a: {lines:?}");
    assert!(lines[0].at <= lines[1].at && lines[1].at <= lines[2].at);

    // The line's start is its log's.
    let log = std::fs::read_to_string(resp.checks[0].log.as_deref().unwrap()).unwrap();
    let start = parse(&log)[0].event("start").unwrap();
    assert_eq!(start["started_at_ms"], lines[0].at, "{log}");

    // A second run adds its lines after them; a directory the caller names gets them instead.
    let elsewhere = runs.join("elsewhere");
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.lines = Some(elsewhere.clone());
    let again = run_of(&run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err());
    assert_eq!(
        run_lines(&resp).len(),
        3,
        "the directory's own file is as it was"
    );
    let text = std::fs::read_to_string(elsewhere.join(lines::RUN_LINES_FILE)).unwrap();
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.contains(&again.run), "{text}");
}

/// A check that a stop cut short leaves a `cancelled` line, and the checks never reached none;
/// a program that does not start leaves a `not_started` line of no duration.
#[test]
fn a_check_not_reached_leaves_no_line() {
    // 1. `a` is stopped once it runs; `b` is never reached.
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", \"touch started; sleep 60\"]\n\
         [check.b]\nargv = [\"/usr/bin/true\"]\n",
    );
    let stop = AtomicBool::new(false);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.stop = Some(&stop);
    let started = dir.join("started");
    let error = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !started.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            stop.store(true, Ordering::SeqCst);
        });
        run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err()
    });
    let resp = run_of(&error);
    assert_eq!(
        (resp.checks[0].outcome, resp.checks[1].outcome),
        (CheckOutcome::Cancelled, CheckOutcome::NotRun)
    );
    let lines = run_lines(&resp);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        (lines[0].check.as_str(), lines[0].outcome),
        ("a", CheckOutcome::Cancelled)
    );

    // 2. A program that is not there: `not_started`, duration 0, no exit code.
    let (_tmp, dir, runs) = tree("[check.gone]\nargv = [\"swarmops-no-such-program\"]\n");
    let resp = run_of(&run(&dir, &runs, &[], &[]).unwrap_err());
    let lines = run_lines(&resp);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        (lines[0].outcome, lines[0].duration_ms, lines[0].exit_code),
        (CheckOutcome::NotStarted, 0, None)
    );
    assert!(lines[0].at > 0, "when it was tried: {lines:?}");

    // 3. A stop before the first check: no line, no file.
    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let stop = AtomicBool::new(true);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs);
    opts.stop = Some(&stop);
    let resp = run_of(&run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err());
    let keyed = Path::new(&resp.dir).parent().unwrap();
    assert!(!keyed.join(lines::RUN_LINES_FILE).exists(), "no line");
}

/// Lines that cannot be appended change nothing a run answers: its outcomes, its record and its
/// error are those of a run whose lines were written.
#[test]
fn a_failed_append_changes_no_answer() {
    let (_tmp, dir, runs) = tree(
        "[check.bad]\nargv = [\"/bin/sh\", \"-c\", \"exit 3\"]\n\
         [check.ok]\nargv = [\"/usr/bin/true\"]\n",
    );
    let file = dir.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.lines = Some(file.clone());
    let unwritten = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
    let written = run(&dir, &runs, &[], &[]).unwrap_err();
    assert_eq!(unwritten.message, written.message);
    assert_eq!(unwritten.hint.is_some(), written.hint.is_some());
    let (a, b) = (run_of(&unwritten), run_of(&written));
    let outcomes = |resp: &CheckRunResp| -> Vec<(String, CheckOutcome, Option<i32>)> {
        (resp.checks.iter())
            .map(|c| (c.name.clone(), c.outcome, c.exit_code))
            .collect()
    };
    assert_eq!(outcomes(&a), outcomes(&b));
    assert_eq!((a.failed, a.cancelled), (b.failed, b.cancelled));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x", "untouched");
}

/// Two checks that did not pass: the hint names `check log --failed` and the run, after the
/// first one's findings when it has any; one failed check keeps the hint it had.
#[test]
fn two_failed_checks_are_hinted_to_their_logs_together() {
    // 1. Two failures, the first without findings.
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\n\
         [check.b]\nargv = [\"/bin/sh\", \"-c\", \"exit 2\"]\n\
         [check.c]\nargv = [\"/usr/bin/true\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    let resp = run_of(&error);
    assert_eq!(
        error.hint.as_deref(),
        Some(
            format!(
                "read their logs: swarmops check log --failed --dir {dir} --run {}",
                resp.run,
                dir = dir.display()
            )
            .as_str()
        )
    );

    // 2. Two failures, the first with a finding.
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", \"echo '{\\\"level\\\":\\\"error\\\",\\\"title\\\":\\\"t\\\"}' > \\\"$SWARMOPS_CHECK_REPORT\\\"; exit 1\"]\n\
         [check.b]\nargv = [\"/bin/sh\", \"-c\", \"exit 2\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    let resp = run_of(&error);
    assert_eq!(resp.checks[0].findings_total, 1, "{resp:?}");
    assert_eq!(
        error.hint.as_deref(),
        Some(
            format!(
                "read its findings in details.run.checks[0].findings, then the logs: swarmops \
                 check log --failed --dir {dir} --run {}",
                resp.run,
                dir = dir.display()
            )
            .as_str()
        )
    );

    // 3. One failure: the hint names its log, as before.
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/usr/bin/true\"]\n\
         [check.b]\nargv = [\"/bin/sh\", \"-c\", \"exit 2\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    let resp = run_of(&error);
    assert_eq!(
        error.hint.as_deref(),
        Some(
            format!(
                "read its log: swarmops check log b --dir {dir} --run {}",
                resp.run,
                dir = dir.display()
            )
            .as_str()
        )
    );
}

// Needs (M30-7).

/// The names of `resp`'s checks with their outcomes, in the order they are given.
fn outcomes_of(resp: &CheckRunResp) -> Vec<(&str, CheckOutcome)> {
    (resp.checks.iter())
        .map(|c| (c.name.as_str(), c.outcome))
        .collect()
}

/// A check runs after the checks it needs, and otherwise in name order: the first of those that
/// can run, then what it freed. The order of `checks` and of the run lines is the order they ran.
#[test]
fn checks_run_after_what_they_need() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/usr/bin/true\"]\nneeds = [\"c\"]\n\
         [check.b]\nargv = [\"/usr/bin/true\"]\n\
         [check.c]\nargv = [\"/usr/bin/true\"]\n\
         [check.d]\nargv = [\"/usr/bin/true\"]\nneeds = [\"a\", \"b\"]\n",
    );
    let resp = run(&dir, &runs, &[], &[]).unwrap();
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["b", "c", "a", "d"]);
    let lines = run_lines(&resp);
    let ran: Vec<&str> = lines.iter().map(|line| line.check.as_str()).collect();
    assert_eq!(ran, names, "the run lines are in run order");

    // A file without needs runs in name order, as before.
    let (_tmp, dir, runs) =
        tree("[check.b]\nargv = [\"/usr/bin/true\"]\n[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let resp = run(&dir, &runs, &[], &[]).unwrap();
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
}

/// A check one of whose needs did not pass is not started: it is `skipped`, names the smallest
/// need that did not pass, has no log and no run line, and counts among the checks that failed,
/// not among those cancelled; what needs it is skipped too.
#[test]
fn a_failed_need_skips_its_dependants() {
    let (_tmp, dir, runs) = tree(
        "[check.build]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\n\
         [check.docs]\nargv = [\"/usr/bin/true\"]\nneeds = [\"test\"]\n\
         [check.other]\nargv = [\"/usr/bin/true\"]\n\
         [check.test]\nargv = [\"/usr/bin/true\"]\nneeds = [\"build\", \"other\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    assert_eq!(
        error.message,
        "3 of 4 checks did not pass: build failed (exit 1), test skipped (need build), \
         docs skipped (need test)"
    );
    let resp = run_of(&error);
    assert_eq!(
        outcomes_of(&resp),
        [
            ("build", CheckOutcome::Failed),
            ("other", CheckOutcome::Passed),
            ("test", CheckOutcome::Skipped),
            ("docs", CheckOutcome::Skipped),
        ]
    );
    assert_eq!(resp.failed, ["build", "test", "docs"]);
    assert!(!resp.cancelled);
    let (test, docs) = (&resp.checks[2], &resp.checks[3]);
    assert_eq!(test.need.as_deref(), Some("build"));
    assert_eq!(docs.need.as_deref(), Some("test"));
    for skipped in [test, docs] {
        assert!(
            skipped.log.is_none() && skipped.exit_code.is_none(),
            "{skipped:?}"
        );
        assert!(skipped.stdout_tail.is_none() && skipped.not_started.is_none());
        assert_eq!(skipped.duration_ms, 0);
        assert!(
            !Path::new(&resp.dir)
                .join("logs")
                .join(format!("{}.log", skipped.name))
                .exists()
        );
    }
    let lines = run_lines(&resp);
    let ran: Vec<&str> = lines.iter().map(|line| line.check.as_str()).collect();
    assert_eq!(
        ran,
        ["build", "other"],
        "a skipped check leaves no run line"
    );

    // The record says the same, and the hint reads the log of the check that failed.
    let record: Value =
        serde_json::from_slice(&std::fs::read(Path::new(&resp.dir).join(RUN_FILE)).unwrap())
            .unwrap();
    assert_eq!(record["result"], serde_json::to_value(&resp).unwrap());
    assert_eq!(record["result"]["checks"][2]["outcome"], "skipped");
    assert!(error.hint.unwrap().contains("check log build --dir"));

    // Of two needs that did not pass, the first by name is named.
    let (_tmp, dir, runs) = tree(
        "[check.x]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\n\
         [check.y]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\n\
         [check.z]\nargv = [\"/usr/bin/true\"]\nneeds = [\"y\", \"x\"]\n",
    );
    let resp = run_of(&run(&dir, &runs, &[], &[]).unwrap_err());
    assert_eq!(resp.checks[2].need.as_deref(), Some("x"));
}

/// A check that is `always` runs whatever became of its needs, a skipped one among them; the
/// checks that need it then run if it passes.
#[test]
fn an_always_check_runs_after_a_failed_need() {
    let (_tmp, dir, runs) = tree(
        "[check.build]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\n\
         [check.test]\nargv = [\"/usr/bin/true\"]\nneeds = [\"build\"]\n\
         [check.report]\nargv = [\"/usr/bin/true\"]\nneeds = [\"test\"]\nalways = true\n\
         [check.publish]\nargv = [\"/usr/bin/true\"]\nneeds = [\"report\"]\n",
    );
    let resp = run_of(&run(&dir, &runs, &[], &[]).unwrap_err());
    assert_eq!(
        outcomes_of(&resp),
        [
            ("build", CheckOutcome::Failed),
            ("test", CheckOutcome::Skipped),
            ("report", CheckOutcome::Passed),
            ("publish", CheckOutcome::Passed),
        ]
    );
    assert_eq!(resp.failed, ["build", "test"]);
    assert!(resp.checks[2].need.is_none());
}

/// A check named brings, transitively, the checks it needs, and no other.
#[test]
fn a_named_check_brings_what_it_needs() {
    let (_tmp, dir, runs) = tree(
        "[check.build]\nargv = [\"/usr/bin/true\"]\n\
         [check.docs]\nargv = [\"/usr/bin/true\"]\nneeds = [\"test\"]\n\
         [check.other]\nargv = [\"/usr/bin/true\"]\n\
         [check.test]\nargv = [\"/usr/bin/true\"]\nneeds = [\"build\"]\n",
    );
    let resp = run(&dir, &runs, &["docs"], &[]).unwrap();
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["build", "test", "docs"]);
    let resp = run(&dir, &runs, &["other", "test"], &[]).unwrap();
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["build", "other", "test"]);
}

/// A need of a selected check that is not of the stage refuses the run before anything starts:
/// `E_CHECK_FILE`, `reason` `need`, the dependant's key and line, the need and the stage; for the
/// smallest dependant, then its smallest faulty need. A check not selected is not judged.
#[test]
fn a_need_outside_the_stage_refuses_the_run() {
    let (_tmp, dir, runs) = tree(
        "[check.build]\nargv = [\"/usr/bin/true\"]\nstages = [\"manual\"]\n\
         [check.docs]\nargv = [\"/usr/bin/true\"]\nneeds = [\"build\"]\n\
         [check.other]\nargv = [\"/usr/bin/true\"]\n\
         [check.site]\nargv = [\"/usr/bin/true\"]\nneeds = [\"build\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    assert_eq!(error.code, "E_CHECK_FILE", "{error:?}");
    assert_eq!(
        Value::Object(error.details.clone()),
        serde_json::json!({
            "file": ".swarmops/checks.toml", "reason": "need", "vouched": true,
            "line": 5, "key": "check.docs.needs",
            "check": "docs", "need": "build", "stage": "before-land",
        })
    );
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.docs.needs \"build\", which is not of the stage \
         before-land (line 5)"
    );
    assert_eq!(error.hint.as_deref(), Some(crate::check::file::NEEDS_HINT));
    assert!(!runs.exists(), "nothing started");

    // Naming the checks that are fine runs them; naming one that is not is refused as well, and
    // so is a check that needs it.
    assert_eq!(run(&dir, &runs, &["other"], &[]).unwrap().checks.len(), 1);
    assert_eq!(
        run(&dir, &runs, &["site"], &[]).unwrap_err().details["check"],
        "site"
    );

    // The stage that holds the need runs it, and what needs it is not of that stage.
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    let manual = run_dir(&dir, CheckStage::Manual, &[], &opts).unwrap();
    assert_eq!(manual.checks.len(), 1);
}

/// A need that names no check of the file refuses the run the same way; of several, the
/// smallest.
#[test]
fn a_need_that_names_nothing_refuses_the_run() {
    let (_tmp, dir, runs) = tree(
        "[check.build]\nargv = [\"/usr/bin/true\"]\n\
         [check.docs]\nargv = [\"/usr/bin/true\"]\nneeds = [\"zz\", \"ghost\", \"build\"]\n",
    );
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    assert_eq!(error.code, "E_CHECK_FILE", "{error:?}");
    assert_eq!(
        Value::Object(error.details.clone()),
        serde_json::json!({
            "file": ".swarmops/checks.toml", "reason": "need", "vouched": true,
            "line": 4, "key": "check.docs.needs",
            "check": "docs", "need": "ghost", "stage": "before-land",
        })
    );
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.docs.needs \"ghost\", which is no check of the file \
         (line 4)"
    );
    assert!(!runs.exists(), "nothing started");
}

// Exclusive groups (M31-8).

/// The check file's table of a check `name` running `script` with the group `heavy`, waited for
/// `wait_s` seconds.
fn grouped(name: &str, script: &str, wait_s: u64) -> String {
    format!(
        "[check.{name}]\nargv = [\"/bin/sh\", \"-c\", {script:?}]\n\
         group = {{ name = \"heavy\", scope = \"host\", wait_s = {wait_s} }}\n"
    )
}

/// The directory of the host's locks beside `runs`, made.
fn locks_beside(runs: &Path) -> PathBuf {
    let locks = runs.parent().unwrap().join("locks");
    std::fs::create_dir_all(&locks).unwrap();
    locks
}

/// The lock of the group `heavy` in `locks`, taken by the test: the file, for it to let go.
fn held_by_test(locks: &Path) -> File {
    let file = group::open(locks, "heavy").unwrap();
    file.try_lock().unwrap();
    file
}

/// Whether the lock of the group `heavy` in `locks` is held by someone else right now.
fn heavy_is_held(locks: &Path) -> bool {
    let file = group::open(locks, "heavy").unwrap();
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// Waits up to 60 s for `path` to be there.
fn appears(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        path.exists(),
        "{path} never appeared",
        path = path.display()
    );
}

/// A check that names a group runs with no directory for the locks: refused before anything
/// starts, naming the first group, the flag and the variable; no run directory is made. A
/// directory that is not absolute, or is no directory, is refused alike.
#[test]
fn a_group_with_no_locks_directory_runs_nothing() {
    let (_tmp, dir, runs) = tree(&grouped("a", "true", 900));
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    assert_eq!(error.code, "E_INVALID_ARG", "{error:?}");
    assert_eq!(error.details["reason"], "group_locks_dir");
    assert_eq!(error.details["group"], "heavy");
    let hint = error.hint.unwrap();
    assert!(
        hint.contains("--group-locks") && hint.contains("SWARMOPS_CHECK_GROUP_LOCKS_DIR"),
        "{hint}"
    );
    assert!(!runs.exists(), "no run directory");

    for given in ["relative/locks", "/nonexistent-swarmops/locks"] {
        let mut opts = RunOpts::new(&caller);
        opts.runs_root = Some(runs.clone());
        opts.group_locks = Some(PathBuf::from(given));
        let error = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
        assert_eq!(
            error.details["reason"], "group_locks_dir",
            "{given}: {error:?}"
        );
        assert!(!runs.exists());
    }
}

/// A check holds its group while it runs: the check makes a file, then waits for a second one;
/// the test, once the first is there, finds the lock taken, makes the second, and the run
/// passes. The group is free once the run is over, and the check's log and line name it.
#[test]
fn a_check_holds_its_group_while_it_runs() {
    let script = "touch started; while [ ! -e second ]; do sleep 0.05; done";
    let (_tmp, dir, runs) = tree(&grouped("a", script, 900));
    let locks = locks_beside(&runs);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.group_locks = Some(locks.clone());
    let resp = std::thread::scope(|scope| {
        scope.spawn(|| {
            appears(&dir.join("started"));
            assert!(
                heavy_is_held(&locks),
                "the group is held while the check runs"
            );
            std::fs::write(dir.join("second"), "").unwrap();
        });
        run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap()
    });
    assert_eq!(resp.checks[0].outcome, CheckOutcome::Passed);
    assert!(!heavy_is_held(&locks), "the group is let go with the run");
    let check = &resp.checks[0];
    assert_eq!(
        (check.group.as_deref(), check.group_wait_ms),
        (Some("heavy"), Some(0))
    );

    // Its log's start line and its run line say the same.
    let text = std::fs::read_to_string(check.log.as_deref().unwrap()).unwrap();
    let start = parse(&text)[0].event("start").unwrap();
    assert_eq!(
        (&start["group"], &start["group_wait_ms"]),
        (&Value::from("heavy"), &Value::from(0))
    );
    let lines = run_lines(&resp);
    assert_eq!(
        (lines[0].group.as_deref(), lines[0].group_wait_ms),
        (Some("heavy"), Some(0))
    );
    assert!(lines::valid(&lines[0]));
}

/// A group held by someone else, for a check whose `wait_s` is 0, leaves the check `not_started`
/// with the reason `group`: no log, the next check still runs, the run is `E_CHECK_FAILED`; its
/// run line names the group and the wait, 0 ms. The check that names no group has neither key.
#[test]
fn a_held_group_leaves_the_check_not_started() {
    let (_tmp, dir, runs) = tree(&format!(
        "{}[check.b]\nargv = [\"/usr/bin/true\"]\n",
        grouped("a", "true", 0)
    ));
    let locks = locks_beside(&runs);
    let holder = held_by_test(&locks);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.group_locks = Some(locks.clone());
    let error = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
    assert_eq!(error.message, "1 of 2 checks did not pass: a did not start");
    let resp = run_of(&error);
    assert_eq!(
        outcomes_of(&resp),
        [("a", CheckOutcome::NotStarted), ("b", CheckOutcome::Passed)]
    );
    let a = &resp.checks[0];
    assert_eq!(a.not_started, Some(CheckNotStarted::Group));
    assert_eq!(
        a.message.as_deref(),
        Some("the group heavy stayed held for 0 s")
    );
    assert!(a.log.is_none(), "{a:?}");
    assert!(!Path::new(&resp.dir).join("logs/a.log").exists());
    assert_eq!(
        (a.group.as_deref(), a.group_wait_ms),
        (Some("heavy"), Some(0))
    );
    let b = &resp.checks[1];
    assert_eq!((b.group.as_deref(), b.group_wait_ms), (None, None));
    let lines = run_lines(&resp);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        (
            lines[0].outcome,
            lines[0].group.as_deref(),
            lines[0].group_wait_ms
        ),
        (CheckOutcome::NotStarted, Some("heavy"), Some(0))
    );
    assert!(lines[1].group.is_none() && lines[1].group_wait_ms.is_none());
    assert!(heavy_is_held(&locks), "the test's hold is the test's");
    drop(holder);
}

/// A stop that comes while a check waits for its group leaves this check and the later ones
/// `not_run`, the run `cancelled`, and no line: nothing of the run ran.
#[test]
fn a_stop_while_waiting_leaves_the_check_not_run() {
    let (_tmp, dir, runs) = tree(&format!(
        "{}[check.b]\nargv = [\"/usr/bin/true\"]\n",
        grouped("a", "true", 3_600)
    ));
    let locks = locks_beside(&runs);
    let _holder = held_by_test(&locks);
    let stop = AtomicBool::new(false);
    let pause = |_: Duration| stop.store(true, Ordering::SeqCst);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.group_locks = Some(locks);
    opts.stop = Some(&stop);
    opts.pause = &pause;
    let error = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
    assert_eq!(error.message, "the run was stopped: 2 not run");
    let resp = run_of(&error);
    assert!(resp.cancelled);
    assert_eq!(
        outcomes_of(&resp),
        [("a", CheckOutcome::NotRun), ("b", CheckOutcome::NotRun)]
    );
    assert!(
        resp.checks
            .iter()
            .all(|c| c.log.is_none() && c.group.is_none())
    );
    let keyed = Path::new(&resp.dir).parent().unwrap();
    assert!(!keyed.join(lines::RUN_LINES_FILE).exists(), "no line");
}

/// The wait comes before the check's reports are looked at: a report that is at the declared path
/// only because it was written while the check waited is there before the check starts, and a
/// check that writes none does not have it read as its own (`stale`, no findings).
#[test]
fn a_report_written_during_the_wait_is_not_this_run_s() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/usr/bin/true\"]\n\
         group = { name = \"heavy\", scope = \"host\", wait_s = 60 }\n\
         reports = [{ format = \"junit\", path = \"r.xml\" }]\n",
    );
    let locks = locks_beside(&runs);
    let holder = held_by_test(&locks);
    let report = "<testsuite><testcase name=\"t\"><failure message=\"x\"/></testcase></testsuite>";
    let calls = Cell::new(0_u32);
    let pause = |_: Duration| {
        calls.set(calls.get() + 1);
        std::fs::write(dir.join("r.xml"), report).unwrap();
        holder.unlock().unwrap();
    };
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs);
    opts.group_locks = Some(locks);
    opts.pause = &pause;
    let resp = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap();
    assert_eq!(calls.get(), 1);
    let check = &resp.checks[0];
    assert_eq!(check.outcome, CheckOutcome::Passed);
    assert_eq!(check.group_wait_ms, Some(250), "one pause of 250 ms");
    assert_eq!(check.findings_total, 0, "{check:?}");
    assert_eq!(check.reports.len(), 1);
    assert_eq!(check.reports[0].state, CheckReportState::Stale);
}

/// A check whose directory is missing does not wait for its group: `not_started` with the reason
/// `dir` at once, the pause never called, though the group is held and `wait_s` is 60.
#[test]
fn a_missing_dir_does_not_wait_for_the_group() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/usr/bin/true\"]\ndir = \"missing\"\n\
         group = { name = \"heavy\", scope = \"host\", wait_s = 60 }\n",
    );
    let locks = locks_beside(&runs);
    let _holder = held_by_test(&locks);
    let calls = Cell::new(0_u32);
    let pause = |_: Duration| calls.set(calls.get() + 1);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs);
    opts.group_locks = Some(locks);
    opts.pause = &pause;
    let resp = run_of(&run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err());
    assert_eq!(resp.checks[0].not_started, Some(CheckNotStarted::Dir));
    assert_eq!(calls.get(), 0);
}

/// A check that names no group needs no directory for the locks, and a run of it with none set
/// is as it was: no group in its answer, its log or its line.
#[test]
fn a_check_without_a_group_needs_no_directory() {
    let (_tmp, dir, runs) = tree("[check.a]\nargv = [\"/usr/bin/true\"]\n");
    let resp = run(&dir, &runs, &[], &[]).unwrap();
    let check = &resp.checks[0];
    assert_eq!(check.outcome, CheckOutcome::Passed);
    assert_eq!((check.group.as_deref(), check.group_wait_ms), (None, None));
    let log = std::fs::read_to_string(check.log.as_deref().unwrap()).unwrap();
    let start = parse(&log)[0].event("start").unwrap();
    assert!(start.get("group").is_none() && start.get("group_wait_ms").is_none());
    let lines = run_lines(&resp);
    assert!(lines[0].group.is_none() && lines[0].group_wait_ms.is_none());
}

/// A group is let go on every way a check ends: it failed, passed, timed out, or was killed by
/// the stop flag; each later check of the group finds it free (`wait_s = 0` tries once).
#[test]
fn the_group_is_let_go_on_every_kind_of_end() {
    let (_tmp, dir, runs) = tree(&format!(
        "{}{}{}",
        grouped("a-fail", "exit 3", 0),
        grouped("b-pass", "true", 0),
        "[check.c-timeout]\nargv = [\"/bin/sh\", \"-c\", \"sleep 60\"]\ntimeout_s = 1\n\
         group = { name = \"heavy\", scope = \"host\", wait_s = 0 }\n"
    ));
    let locks = locks_beside(&runs);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.clone());
    opts.group_locks = Some(locks.clone());
    let resp = run_of(&run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err());
    assert_eq!(
        outcomes_of(&resp),
        [
            ("a-fail", CheckOutcome::Failed),
            ("b-pass", CheckOutcome::Passed),
            ("c-timeout", CheckOutcome::TimedOut),
        ]
    );
    assert!(resp.checks.iter().all(|c| c.group_wait_ms == Some(0)));
    assert!(!heavy_is_held(&locks));

    // Killed by the stop flag while it runs.
    let (_tmp, dir, runs) = tree(&grouped("a", "touch started; sleep 60", 0));
    let locks = locks_beside(&runs);
    let stop = AtomicBool::new(false);
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs);
    opts.group_locks = Some(locks.clone());
    opts.stop = Some(&stop);
    let error = std::thread::scope(|scope| {
        scope.spawn(|| {
            appears(&dir.join("started"));
            assert!(heavy_is_held(&locks));
            stop.store(true, Ordering::SeqCst);
        });
        run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err()
    });
    assert_eq!(run_of(&error).checks[0].outcome, CheckOutcome::Cancelled);
    assert!(!heavy_is_held(&locks));
}

// Shadow selection (M31-20).

/// Three checks and a change to `docs/x.md`: `a` reads `src/**` (the plan marks it
/// `not_applicable`), `b` reads `docs/**` (`input_changed`) and `c` declares no input
/// (`whole_tree`). Each runs `script`.
fn shadow_tree(script: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let table = |name: &str, inputs: &str| {
        format!("[check.{name}]\nargv = [\"/bin/sh\", \"-c\", {script:?}]\n{inputs}")
    };
    tree(&format!(
        "{}{}{}",
        table("a", "inputs = [\"src/**\"]\n"),
        table("b", "inputs = [\"docs/**\"]\n"),
        table("c", "")
    ))
}

/// Options for a shadow run of the change to `docs/x.md`.
fn shadowing<'a>(runs: &Path, paths: &[&str]) -> RunOpts<'a> {
    let mut opts = RunOpts::new(&caller);
    opts.runs_root = Some(runs.to_owned());
    opts.shadow = true;
    let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
    opts.changed = plan::Changed::known(paths);
    opts
}

/// `(plan, reason)` of each check of `resp`, by name.
fn plans_of(resp: &CheckRunResp) -> Vec<(&str, Option<(&str, &str)>)> {
    (resp.checks.iter())
        .map(|c| {
            let plan = c
                .plan
                .zip(c.plan_reason)
                .map(|(p, r)| (p.as_str(), r.as_str()));
            (c.name.as_str(), plan)
        })
        .collect()
}

/// A shadow run runs every check, as without it, and records beside each what the plan said: one
/// of three is `not_applicable`, all three ran and passed, each has its `plan` and `plan_reason`,
/// `would_skip` names the one, `misses` is empty, the run passes, and three lines carry
/// `shadow` and the plan's words.
#[test]
fn a_shadow_run_runs_every_check_and_records_its_plan() {
    let (_tmp, dir, runs) = shadow_tree("true");
    let resp = run_dir(
        &dir,
        CheckStage::BeforeLand,
        &[],
        &shadowing(&runs, &["docs/x.md"]),
    )
    .unwrap();
    assert!(resp.shadow && resp.plan_error.is_none(), "{resp:?}");
    assert!(
        resp.checks
            .iter()
            .all(|c| c.outcome == CheckOutcome::Passed)
    );
    assert_eq!(
        plans_of(&resp),
        [
            ("a", Some(("not_applicable", "no_input_changed"))),
            ("b", Some(("run", "input_changed"))),
            ("c", Some(("run", "whole_tree"))),
        ]
    );
    assert_eq!(
        (resp.would_skip.as_slice(), resp.misses.as_slice()),
        (&["a".to_owned()][..], &[][..])
    );
    let lines = run_lines(&resp);
    assert_eq!(lines.len(), 3);
    assert!(
        lines.iter().all(|line| line.shadow && lines::valid(line)),
        "{lines:?}"
    );
    assert_eq!(lines[0].plan.as_deref(), Some("not_applicable"));
    assert_eq!(lines[0].plan_reason.as_deref(), Some("no_input_changed"));
    assert_eq!(lines[2].plan_reason.as_deref(), Some("whole_tree"));
}

/// A check the plan would have skipped that exits 1 is a miss: the run is `E_CHECK_FAILED` for
/// the check's own failure, and `details.run.misses` names it.
#[test]
fn a_would_be_skip_that_fails_is_a_miss() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", \"exit 1\"]\ninputs = [\"src/**\"]\n\
         [check.b]\nargv = [\"/usr/bin/true\"]\ninputs = [\"docs/**\"]\n",
    );
    let opts = shadowing(&runs, &["docs/x.md"]);
    let error = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err();
    assert_eq!(error.code, "E_CHECK_FAILED");
    assert_eq!(
        error.message,
        "1 of 2 checks did not pass: a failed (exit 1)"
    );
    let resp = run_of(&error);
    assert_eq!(resp.would_skip, ["a"]);
    assert_eq!(resp.misses, ["a"]);
    assert_eq!(error.details["run"]["misses"], serde_json::json!(["a"]));
}

/// A would-be skip whose group stayed held is no miss: it is in `would_skip`, not in `misses`,
/// and its line holds `not_started: "group"`.
#[test]
fn a_would_be_skip_whose_group_stayed_held_is_no_miss() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"/usr/bin/true\"]\ninputs = [\"src/**\"]\n\
         group = { name = \"heavy\", scope = \"host\", wait_s = 0 }\n",
    );
    let locks = locks_beside(&runs);
    let _holder = held_by_test(&locks);
    let mut opts = shadowing(&runs, &["docs/x.md"]);
    opts.group_locks = Some(locks);
    let resp = run_of(&run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err());
    assert_eq!(resp.checks[0].not_started, Some(CheckNotStarted::Group));
    assert_eq!(
        (resp.would_skip.as_slice(), resp.misses.as_slice()),
        (&["a".to_owned()][..], &[][..])
    );
    let lines = run_lines(&resp);
    assert_eq!(lines[0].not_started.as_deref(), Some("group"));
    assert!(lines[0].shadow);
}

/// A would-be skip whose program is not there is a miss, and so is one whose directory is: the
/// plan would have hidden a check that cannot start on this tree.
#[test]
fn a_would_be_skip_that_cannot_start_is_a_miss() {
    let (_tmp, dir, runs) = tree(
        "[check.a]\nargv = [\"swarmops-no-such-program\"]\ninputs = [\"src/**\"]\n\
         [check.b]\nargv = [\"/usr/bin/true\"]\ndir = \"missing\"\ninputs = [\"src/**\"]\n",
    );
    let opts = shadowing(&runs, &["docs/x.md"]);
    let resp = run_of(&run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap_err());
    assert_eq!(resp.would_skip, ["a", "b"]);
    assert_eq!(resp.misses, ["a", "b"]);
    let lines = run_lines(&resp);
    assert_eq!(lines[0].not_started.as_deref(), Some("program"));
    assert_eq!(lines[1].not_started.as_deref(), Some("dir"));
}

/// A plan that cannot be made stops no check: every check ran, each `run` with the reason
/// `widened`, `plan_error` holds the error's code and its line, stderr's warning is not asserted
/// here, and the outcome is the checks' own.
#[test]
fn a_shadow_run_whose_plan_fails_still_runs_every_check() {
    let (_tmp, dir, runs) = shadow_tree("true");
    let mut opts = shadowing(&runs, &["docs/x.md"]);
    opts.changed_error = Some(crate::error::error(
        swarmops_api::ErrorCode::InvalidArg,
        "--changed-from \"x\" is no file to read",
    ));
    let resp = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap();
    assert!(
        resp.checks
            .iter()
            .all(|c| c.outcome == CheckOutcome::Passed)
    );
    assert!(resp.shadow);
    assert!(
        plans_of(&resp)
            .iter()
            .all(|(_, plan)| *plan == Some(("run", "widened"))),
        "{:?}",
        plans_of(&resp)
    );
    let error = resp
        .plan_error
        .as_ref()
        .expect("the plan error is recorded");
    assert_eq!(error.code, "E_INVALID_ARG");
    assert_eq!(error.message, "--changed-from \"x\" is no file to read");
    assert!(resp.would_skip.is_empty() && resp.misses.is_empty());
    assert!(!Path::new(&resp.dir).join("changed").exists());
}

/// A shadow run writes the plan's changed paths once, sorted, one a line, to `<run dir>/changed`
/// and every check's `SWARMOPS_CHECK_CHANGED` names that file; with an unknown list the variable
/// is empty and no file is made.
#[test]
fn a_shadow_run_gives_each_check_its_changed_paths() {
    let script = "echo \"$SWARMOPS_CHECK_CHANGED\" > var.out; \
                  if [ -n \"$SWARMOPS_CHECK_CHANGED\" ]; then cat \"$SWARMOPS_CHECK_CHANGED\" > paths.out; fi";
    let (_tmp, dir, runs) = tree(&format!(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", {script:?}]\n"
    ));
    let opts = shadowing(&runs, &["src/z.rs", "docs/x.md", "docs/x.md", "a.md"]);
    let resp = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap();
    let file = Path::new(&resp.dir).join("changed");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "a.md\ndocs/x.md\nsrc/z.rs\n"
    );
    let named = std::fs::read_to_string(dir.join("var.out")).unwrap();
    assert_eq!(named.trim_end(), utf8_path::text(&file));
    assert_eq!(
        std::fs::read_to_string(dir.join("paths.out")).unwrap(),
        "a.md\ndocs/x.md\nsrc/z.rs\n"
    );

    // An unknown list: no file, and the variable is empty.
    let mut opts = shadowing(&runs, &[]);
    opts.changed = plan::Changed::unknown();
    let resp = run_dir(&dir, CheckStage::BeforeLand, &[], &opts).unwrap();
    assert!(!Path::new(&resp.dir).join("changed").exists());
    assert_eq!(std::fs::read_to_string(dir.join("var.out")).unwrap(), "\n");
    assert_eq!(
        resp.checks[0].plan_reason,
        Some(swarmops_api::CheckPlanReason::Widened)
    );
}

/// Without shadow no plan is made and none recorded: no new key in the answer, in `run.json` or
/// in the lines but `not_started`, which every line of a check that did not start now carries;
/// no `changed` file; the variable empty.
#[test]
fn a_run_without_shadow_records_no_plan() {
    let script = "echo \"$SWARMOPS_CHECK_CHANGED\" > var.out";
    let (_tmp, dir, runs) = tree(&format!(
        "[check.a]\nargv = [\"/bin/sh\", \"-c\", {script:?}]\ninputs = [\"src/**\"]\n\
         [check.gone]\nargv = [\"swarmops-no-such-program\"]\n"
    ));
    let error = run(&dir, &runs, &[], &[]).unwrap_err();
    let resp = run_of(&error);
    let text = serde_json::to_string(&resp).unwrap();
    for key in [
        "shadow",
        "would_skip",
        "misses",
        "plan_error",
        "plan_reason",
        "\"plan\"",
    ] {
        assert!(!text.contains(key), "{key} in {text}");
    }
    let record = std::fs::read_to_string(Path::new(&resp.dir).join(RUN_FILE)).unwrap();
    assert!(
        !record.contains("\"plan") && !record.contains("shadow"),
        "{record}"
    );
    assert!(!Path::new(&resp.dir).join("changed").exists());
    assert_eq!(std::fs::read_to_string(dir.join("var.out")).unwrap(), "\n");
    let lines = run_lines(&resp);
    for line in &lines {
        let text = serde_json::to_string(line).unwrap();
        assert!(!text.contains("shadow") && !text.contains("plan"), "{text}");
    }
    let gone = lines.iter().find(|line| line.check == "gone").unwrap();
    assert_eq!(gone.not_started.as_deref(), Some("program"));
    let ran = lines.iter().find(|line| line.check == "a").unwrap();
    assert!(ran.not_started.is_none());
}
