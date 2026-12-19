//! `check run` and `check log` (M31-1, M31-2, M31-3, M30-6, M31-4, M31-5) through the binary:
//! outcomes, a timed-out check's process group, the environment a check gets, sections in its
//! log, signals, stages, the workspace form, where runs go, a check's findings and the JUnit and
//! SARIF reports it declares, and a log read, and followed while it grows.
//!
//! Every fixture check is a program with its arguments: `sh -c …` where a script is wanted, since
//! a check may run a shell, but SwarmOps adds none.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};
use serde_json::{Value, json};
use swarmops_testkit::child::Child;

use crate::support;
use crate::ws::{AGENT, Lab, Out, run_in, write};

/// A directory `tree` below a temp dir, holding `.swarmops/checks.toml` with `checks`, and a runs
/// directory beside it.
pub(crate) struct Tree {
    /// The temp dir.
    tmp: tempfile::TempDir,
}

impl Tree {
    /// A tree whose check file holds `version = 1` and `checks`.
    pub(crate) fn new(checks: &str) -> Tree {
        let tree = Tree {
            tmp: tempfile::tempdir().unwrap(),
        };
        write(
            &tree.dir(),
            ".swarmops/checks.toml",
            &format!("version = 1\n{checks}"),
        );
        tree
    }

    /// The tree's directory.
    pub(crate) fn dir(&self) -> PathBuf {
        self.tmp.path().join("tree")
    }

    /// Where its runs go.
    pub(crate) fn runs(&self) -> PathBuf {
        self.tmp.path().join("runs")
    }

    /// The temp dir.
    pub(crate) fn tmp(&self) -> &Path {
        self.tmp.path()
    }

    /// `check run --dir <tree>` and `args`, its runs below [`Tree::runs`], with `env` set.
    pub(crate) fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Out {
        let runs = self.runs();
        let mut all = vec![("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
        all.extend_from_slice(env);
        let dir = self.dir();
        let mut line = vec!["check", "run", "--dir", dir.to_str().unwrap()];
        line.extend_from_slice(args);
        run_in(self.tmp(), &all, &line, None)
    }
}

/// The run an `E_CHECK_FAILED` carries in `details.run`.
pub(crate) fn failed_run(out: &Out) -> Value {
    let mut error = out.err("E_CHECK_FAILED", 1);
    error["details"]["run"].take()
}

/// Check `name` of `run`.
pub(crate) fn check<'r>(run: &'r Value, name: &str) -> &'r Value {
    (run["checks"].as_array().unwrap().iter())
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no check {name} in {run}"))
}

/// The lines of the log at `path`: `(kind, text)`, the time left out.
fn log_lines(path: &str) -> Vec<(String, String)> {
    let text = fs::read_to_string(path).unwrap();
    (text.lines())
        .map(|line| {
            let rest = line.trim_start().split_once(' ').unwrap().1;
            let (kind, text) = rest.split_once(' ').unwrap();
            (kind.to_owned(), text.to_owned())
        })
        .collect()
}

/// The variables a check that ran `/usr/bin/env` printed into the log at `path`, by name.
fn printed_env(path: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = (log_lines(path).into_iter())
        .filter(|(kind, _)| kind == "out")
        .filter_map(|(_, text)| {
            let (name, value) = text.split_once('=')?;
            Some((name.to_owned(), value.to_owned()))
        })
        .collect();
    vars.sort();
    vars
}

/// The pid a script wrote into `file` below `dir`, waiting up to 60 s for it.
fn pid_in(dir: &Path, file: &str) -> Pid {
    let path = dir.join(file);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(text) = fs::read_to_string(&path)
            && let Ok(pid) = text.trim().parse()
        {
            return Pid::from_raw(pid).unwrap();
        }
        assert!(Instant::now() < deadline, "no pid in {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether process `pid` is gone, waiting up to 10 s for it: one killed is a zombie until its
/// new parent reaps it.
fn process_gone(pid: Pid) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while rustix::process::test_kill_process(pid).is_ok() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    rustix::process::test_kill_process(pid).is_err()
}

/// Whether process group `group` is gone, waiting up to 10 s for it.
fn group_gone(group: Pid) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while rustix::process::test_kill_process_group(group).is_ok() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    rustix::process::test_kill_process_group(group).is_err()
}

/// A fixture of one passing and one failing check exits with `E_CHECK_FAILED` and lists both
/// outcomes (M31-1's acceptance): both ran, in name order; the failing one with its exit code and
/// tails, the passing one without tails; both logs end with their `end` line.
#[test]
fn a_passing_and_a_failing_check_both_run_and_fail_the_run() {
    let tree = Tree::new(
        "[check.ok]\nargv = [\"true\"]\n\
         [check.bad]\nargv = [\"sh\", \"-c\", \"echo boom >&2; exit 3\"]\n",
    );
    let out = tree.run(&[], &[]);
    let run = failed_run(&out);
    let outcomes: Vec<(&str, &str)> = (run["checks"].as_array().unwrap().iter())
        .map(|c| (c["name"].as_str().unwrap(), c["outcome"].as_str().unwrap()))
        .collect();
    assert_eq!(outcomes, [("bad", "failed"), ("ok", "passed")]);
    assert_eq!(run["failed"], json!(["bad"]));
    let bad = check(&run, "bad");
    assert_eq!(
        (&bad["exit_code"], &bad["stderr_tail"]),
        (&json!(3), &json!("boom\n"))
    );
    let ok = check(&run, "ok");
    assert!(
        ok.get("stdout_tail").is_none() && ok.get("stderr_tail").is_none(),
        "{ok}"
    );
    for c in [bad, ok] {
        let lines = log_lines(c["log"].as_str().unwrap());
        assert!(lines[0].1.starts_with("start "), "{lines:?}");
        assert!(lines.last().unwrap().1.starts_with("end "), "{lines:?}");
    }
    assert_eq!(run["vouched"], true);
    assert!(run.get("tree").is_none());
}

/// A check past its timeout is `timed_out`, and its process group is gone, the sleeper it
/// started among it (M31-1's acceptance).
#[test]
fn a_timed_out_check_s_group_is_gone() {
    let tree = Tree::new(
        "[check.slow]\nargv = [\"sh\", \"-c\", \"echo $$ > group; sleep 600 & echo $! > sleeper; \
         wait\"]\ntimeout_s = 1\n",
    );
    let started = Instant::now();
    let run = failed_run(&tree.run(&[], &[]));
    assert!(started.elapsed() < Duration::from_secs(60));
    let slow = check(&run, "slow");
    assert_eq!(slow["outcome"], "timed_out");
    assert!(slow.get("exit_code").is_none(), "{slow}");
    assert!(group_gone(pid_in(&tree.dir(), "group")));
    assert!(rustix::process::test_kill_process(pid_in(&tree.dir(), "sleeper")).is_err());
}

/// A check that passes leaves nothing of its process group behind: a sleeper it sent to the
/// background, its output sent away so that the runner has nothing to wait for, is gone once
/// `check run` answers.
#[test]
fn a_passed_check_s_group_is_gone() {
    let tree = Tree::new(
        "[check.leaves]\nargv = [\"sh\", \"-c\", \"echo $$ > group.tmp && mv group.tmp group; \
         sleep 300 >/dev/null 2>&1 </dev/null & echo $! > sleeper; exit 0\"]\n",
    );
    let run = tree.run(&[], &[]).ok();
    assert_eq!(check(&run, "leaves")["outcome"], "passed");
    assert!(group_gone(pid_in(&tree.dir(), "group")));
    assert!(process_gone(pid_in(&tree.dir(), "sleeper")));
}

/// A check that prints its environment shows only the pinned names, and of the caller's
/// variables only the fixed list it has set (M31-2's acceptance): `FOO` and a `SWARMOPS_` name
/// the caller set do not reach it; with `--pass FOO`, `FOO` does, and `inherited_env` says so.
#[test]
fn a_check_sees_only_the_pinned_names_and_those_listed() {
    // 1. The pinned names and the fixed list the test's environment has.
    let tree = Tree::new("[check.env]\nargv = [\"/usr/bin/env\"]\n");
    let caller = [("FOO", "bar"), ("SWARMOPS_TEST_LEAK", "1")];
    let run = tree.run(&[], &caller).ok();
    let fixed: Vec<&str> = ([
        "HOME", "LANG", "LC_ALL", "LC_CTYPE", "LOGNAME", "PATH", "TMPDIR", "TZ", "USER",
    ])
    .into_iter()
    .filter(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
    .collect();
    assert_eq!(run["inherited_env"], json!(fixed));
    let pinned = [
        "SWARMOPS_CHECK_ARTIFACTS",
        "SWARMOPS_CHECK_ATTEMPT",
        "SWARMOPS_CHECK_CHANGED",
        "SWARMOPS_CHECK_NAME",
        "SWARMOPS_CHECK_OUTPUTS",
        "SWARMOPS_CHECK_REPORT",
        "SWARMOPS_CHECK_RUN",
        "SWARMOPS_CHECK_STAGE",
        "SWARMOPS_CHECK_SUMMARY",
        "SWARMOPS_CHECK_TREE",
    ];
    let mut want: Vec<&str> = fixed.iter().copied().chain(pinned).collect();
    want.sort_unstable();
    let log = check(&run, "env")["log"].as_str().unwrap().to_owned();
    let vars = printed_env(&log);
    let names: Vec<&str> = vars.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, want);
    let value = |vars: &[(String, String)], name: &str| {
        vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    };
    assert_eq!(value(&vars, "SWARMOPS_CHECK_NAME").as_deref(), Some("env"));
    assert_eq!(value(&vars, "SWARMOPS_CHECK_TREE").as_deref(), Some(""));

    // 2. With --pass FOO: FOO too, and nothing else more.
    let run = tree.run(&["--pass", "FOO"], &caller).ok();
    assert!(
        run["inherited_env"]
            .as_array()
            .unwrap()
            .contains(&json!("FOO"))
    );
    let vars = printed_env(check(&run, "env")["log"].as_str().unwrap());
    assert_eq!(value(&vars, "FOO").as_deref(), Some("bar"));
    assert_eq!(value(&vars, "SWARMOPS_TEST_LEAK"), None);
    assert_eq!(vars.len(), want.len() + 1);
}

/// The one check of a `check.argv` fixture still sees its caller's variable (M31-2's
/// acceptance), with the pinned names beside it.
#[test]
fn a_check_argv_check_keeps_its_caller_s_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tree");
    write(
        &dir,
        ".swarmops/workspaces.json",
        r#"{"check": {"argv": ["/usr/bin/env"]}}"#,
    );
    let runs = tmp.path().join("runs");
    let env = [
        ("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap()),
        ("FOO", "bar"),
    ];
    let line = ["check", "run", "--dir", dir.to_str().unwrap()];
    let run = run_in(tmp.path(), &env, &line, None).ok();
    assert_eq!(
        (&run["file"], &run["inherited_all"]),
        (&json!(".swarmops/workspaces.json"), &json!(true))
    );
    assert_eq!(run["inherited_env"], json!([]));
    let vars = printed_env(check(&run, "default")["log"].as_str().unwrap());
    assert!(
        vars.contains(&("FOO".to_owned(), "bar".to_owned())),
        "{vars:?}"
    );
    assert!(vars.contains(&("SWARMOPS_CHECK_NAME".to_owned(), "default".to_owned())));
}

/// The log of a fixture check holds its sections in order with durations (M31-3's acceptance):
/// a marker on stdout and one on stderr, written as `run section` lines between `start` and
/// `end`, never as output; the `end` line and the envelope give both, in order, each with its
/// start and its duration. The two streams are read apart, so the script waits between them:
/// each stream's own order is kept, not the order of lines across them.
#[test]
fn a_check_s_log_holds_its_sections_in_order() {
    let tree = Tree::new(
        "[check.sections]\nargv = [\"sh\", \"-c\", \"echo swarmops:section build; echo a; \
         sleep 0.3; echo swarmops:section test >&2; sleep 0.3; echo b; exit 0\"]\n",
    );
    let run = tree.run(&[], &[]).ok();
    let sections = check(&run, "sections");
    let lines = log_lines(sections["log"].as_str().unwrap());
    let kinds: Vec<(&str, &str)> = lines
        .iter()
        .map(|(k, t)| (k.as_str(), t.as_str()))
        .collect();
    assert!(kinds[0].1.starts_with("start "), "{kinds:?}");
    assert_eq!(
        kinds[1..kinds.len() - 1],
        [
            ("run", r#"section {"n":1,"title":"build"}"#),
            ("out", "a"),
            ("run", r#"section {"n":2,"title":"test"}"#),
            ("out", "b"),
        ]
    );
    let end: Value =
        serde_json::from_str(kinds.last().unwrap().1.strip_prefix("end ").unwrap()).unwrap();
    let given = &sections["sections"];
    let titles: Vec<&str> = (given.as_array().unwrap().iter())
        .map(|s| s["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["build", "test"]);
    let starts: Vec<u64> = (given.as_array().unwrap().iter())
        .map(|s| s["start_ms"].as_u64().unwrap())
        .collect();
    assert!(starts[0] < starts[1], "{given}");
    for (at, section) in given.as_array().unwrap().iter().enumerate() {
        assert!(section["duration_ms"].is_u64(), "{section}");
        assert_eq!(end["sections"][at]["title"], section["title"]);
        assert_eq!(end["sections"][at]["start_ms"], section["start_ms"]);
        assert_eq!(end["sections"][at]["duration_ms"], section["duration_ms"]);
    }
}

/// A log that cannot be written whole (here past a file-size limit, as on a full disk) fails its
/// check, which still ran to its end, its exit code and tails kept and the reason in `message`;
/// the checks before and after it keep their outcomes, and the run's record says it ended.
#[test]
fn a_log_that_cannot_be_written_fails_its_check_and_the_run_goes_on() {
    // 1. Three checks; the middle one prints about 200 KB, past a limit of 64 KiB a file.
    let tree = Tree::new(
        "[check.a-ok]\nargv = [\"echo\", \"a\"]\n\
         [check.b-big]\nargv = [\"sh\", \"-c\", \"i=0; while [ $i -lt 4000 ]; do \
         echo line-of-the-big-check-$i-padded-to-fifty-bytes; i=$((i+1)); done; echo done >&2\"]\n\
         [check.c-after]\nargv = [\"echo\", \"c\"]\n",
    );
    let runs = tree.runs();
    let dir = tree.dir();
    let line = ["check", "run", "--dir", dir.to_str().unwrap()];
    let base = support::swarmops(
        &line,
        &[("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())],
    );

    // 2. The binary under a limit of 128 blocks of 512 bytes a file, SIGXFSZ ignored, so that a
    //    write past it fails with EFBIG.
    let mut command = swarmops_process::Command::new("sh");
    command
        .arg("-c")
        .arg("trap '' XFSZ; ulimit -f 128 && exec \"$0\" \"$@\"")
        .arg(base.get_program())
        .args(base.get_args())
        .current_dir(tree.tmp());
    for (name, value) in base.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let output = command.output().unwrap();
    let out = Out {
        exit: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    };

    // 3. b-big failed with its log's reason, its exit code and tails kept; the others passed.
    let run = failed_run(&out);
    assert_eq!(check(&run, "a-ok")["outcome"], "passed", "{run}");
    assert_eq!(check(&run, "c-after")["outcome"], "passed", "{run}");
    let big = check(&run, "b-big");
    assert_eq!(big["outcome"], "failed", "{big}");
    assert_eq!(big["exit_code"], 0, "{big}");
    assert_eq!(big["stderr_tail"], "done\n", "{big}");
    let message = big["message"].as_str().unwrap();
    assert!(
        message.starts_with("its log could not be written: "),
        "{message}"
    );
    assert_eq!(run["failed"], json!(["b-big"]));
    let record = Path::new(run["dir"].as_str().unwrap()).join("run.json");
    let record: Value = serde_json::from_str(&fs::read_to_string(record).unwrap()).unwrap();
    assert_eq!(record["state"], "ended");
    assert_eq!(record["result"]["checks"][1]["outcome"], "failed");
}

/// A check gets no stdin: with a line waiting on `swarmops check run`'s own stdin, a check that
/// reads one gets nothing. That matters most for the MCP tool, whose server's stdin carries the
/// agent's requests.
#[test]
fn a_check_reads_nothing_from_stdin() {
    let tree =
        Tree::new("[check.reads]\nargv = [\"sh\", \"-c\", \"if read line; then exit 1; fi\"]\n");
    let runs = tree.runs();
    let dir = tree.dir();
    let line = ["check", "run", "--dir", dir.to_str().unwrap()];
    let env = [("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
    let run = run_in(tree.tmp(), &env, &line, Some("a request\n")).ok();
    assert_eq!(check(&run, "reads")["outcome"], "passed", "{run}");
}

/// A program that does not exist does not start: `not_started`, `program`, its name in the
/// message.
#[test]
fn a_missing_program_is_not_started() {
    let tree = Tree::new("[check.gone]\nargv = [\"swarmops-no-such-program\"]\n");
    let run = failed_run(&tree.run(&[], &[]));
    let gone = check(&run, "gone");
    assert_eq!(
        (&gone["outcome"], &gone["not_started"]),
        (&json!("not_started"), &json!("program"))
    );
    assert!(
        gone["message"]
            .as_str()
            .unwrap()
            .contains("swarmops-no-such-program")
    );
}

/// SIGINT, SIGTERM, then SIGHUP, to `swarmops check run` while its first check sleeps: that check's
/// group is killed and it is `cancelled`, the second is `not_run` with no log, the run is
/// `E_CHECK_FAILED` with `cancelled`.
#[test]
fn a_signal_stops_the_run() {
    for signal in [Signal::INT, Signal::TERM, Signal::HUP] {
        // 1. Two checks, the first a sleeper writing its group.
        let tree = Tree::new(
            "[check.a]\nargv = [\"sh\", \"a.sh\"]\n\
             [check.b]\nargv = [\"true\"]\n",
        );
        let a = r#"echo '{"level":"error","title":"t"}' > "$SWARMOPS_CHECK_REPORT"
echo $$ > group
sleep 600
"#;
        write(&tree.dir(), "a.sh", a);
        let runs = tree.runs();
        let dir = tree.dir();
        let line = ["check", "run", "--dir", dir.to_str().unwrap()];
        let mut command = support::swarmops(
            &line,
            &[("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())],
        );
        command.current_dir(tree.tmp());
        let mut child = Child::spawn(&mut command);

        // 2. The signal, once the first check runs.
        let group = pid_in(&dir, "group");
        let pid = Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
        rustix::process::kill_process(pid, signal).unwrap();
        let (output, killed) = child.finish(Instant::now() + Duration::from_secs(60));
        assert!(!killed, "the run ended by itself");

        // 3. The answer, and the group gone.
        let out = Out {
            exit: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        };
        let run = failed_run(&out);
        assert_eq!(run["cancelled"], true, "{out}");
        let a = check(&run, "a");
        assert_eq!(a["outcome"], "cancelled");

        // A cancelled check's report file is not read (M31-4): its report is partial.
        let report = Path::new(&run["dir"].as_str().unwrap()).join("checks/a/report.jsonl");
        assert!(report.is_file(), "{}", report.display());
        assert!(
            a.get("reports").is_none() && a.get("findings").is_none(),
            "{a}"
        );
        let b = check(&run, "b");
        assert_eq!(b["outcome"], "not_run");
        assert!(b.get("log").is_none(), "{b}");
        assert!(group_gone(group), "{signal:?}");
        let error = out.envelope();
        assert_eq!(
            error["error"]["message"],
            "the run was stopped: a cancelled, 1 not run"
        );
    }
}

/// A signal that comes once the last check has exited, while a process it left still holds its
/// output, stops nothing: the check passed and the run passes, not `cancelled`. The signal cuts
/// the second's grace short: the group is killed at once, not a second after the exit.
#[test]
fn a_signal_after_the_last_check_exited_stops_nothing() {
    // The check exits at once; a subshell it leaves, holding stdout, signals swarmops later.
    let tree = Tree::new(
        "[check.last]\nargv = [\"sh\", \"-c\", \"(sleep 0.5; kill -INT $PPID; sleep 600) & \
         exit 0\"]\n",
    );
    let run = tree.run(&[], &[]).ok();
    assert_eq!(check(&run, "last")["outcome"], "passed", "{run}");
    assert_eq!(run["cancelled"], false, "{run}");
    assert_eq!(run["failed"], json!([]), "{run}");
    let ms = run["duration_ms"].as_u64().unwrap();
    assert!(ms < 1_000, "the grace was waited out: {ms} ms");
}

// A check's findings (M31-4).

/// A tree whose check `found` runs `found.sh`, which writes three lines of findings to its report
/// file, the second a warning with a path and lines, and exits with `code`; and whose check
/// `quiet` writes none.
fn three_findings(code: i32) -> Tree {
    let tree = Tree::new(
        "[check.found]\nargv = [\"sh\", \"found.sh\"]\n[check.quiet]\nargv = [\"true\"]\n",
    );
    let script = format!(
        r#"cat > "$SWARMOPS_CHECK_REPORT" <<'EOF'
{{"level":"error","title":"first"}}
{{"level":"warning","title":"second","path":"src/a.rs","line":3,"end_line":5,"message":"why"}}
{{"level":"notice","title":"third"}}
EOF
exit {code}
"#
    );
    write(&tree.dir(), "found.sh", &script);
    tree
}

/// A fixture check's three findings come back in order (M31-4's acceptance), field for field,
/// with the report they came from: the check failing, they are in `E_CHECK_FAILED`'s
/// `details.run`, the message counts them and the hint names them; the check passing, they are
/// in the result, and the run passes. A check that writes no report file has no `reports`.
#[test]
fn a_check_s_three_findings_come_back_in_order() {
    // 1. Failing: in details.run, counted in the message, named by the hint.
    let tree = three_findings(1);
    let out = tree.run(&[], &[]);
    let run = failed_run(&out);
    let found = check(&run, "found");
    assert_eq!(
        found["findings"],
        json!([
            {"level": "error", "title": "first", "report": 0},
            {"level": "warning", "title": "second", "path": "src/a.rs", "line": 3,
             "end_line": 5, "message": "why", "report": 0},
            {"level": "notice", "title": "third", "report": 0},
        ])
    );
    assert_eq!(found["findings_total"], 3);
    let report = Path::new(run["dir"].as_str().unwrap()).join("checks/found/report.jsonl");
    assert_eq!(
        found["reports"],
        json!([{"format": "findings", "path": report.to_str().unwrap(), "state": "read",
                "findings": 3}])
    );
    let error = out.envelope();
    assert_eq!(
        error["error"]["message"],
        "1 of 2 checks did not pass: found failed (exit 1, 3 findings)"
    );
    let hint = error["error"]["hint"].as_str().unwrap();
    assert!(
        hint.starts_with("read its findings in details.run.checks[0].findings, then its log: "),
        "{hint}"
    );
    assert!(run.get("findings_omitted").is_none(), "{run}");

    // 2. A check that wrote no report file has none.
    let quiet = check(&run, "quiet");
    for key in ["findings", "findings_total", "reports"] {
        assert!(quiet.get(key).is_none(), "{quiet}");
    }

    // 3. Passing: the same findings, and the run passes.
    let tree = three_findings(0);
    let run = tree.run(&[], &[]).ok();
    let passed = check(&run, "found");
    assert_eq!(passed["outcome"], "passed");
    assert_eq!(passed["findings"], found["findings"]);
    assert_eq!(passed["findings_total"], 3);
}

/// The 10,001st finding of a run is counted, not returned (M31-4's acceptance): a check of
/// 10,001 findings gives its first 10,000, the last `f10000`, and counts every one; a check
/// after it has its findings counted and none returned; the run counts what it left out.
#[test]
fn the_10001st_finding_is_counted_not_returned() {
    let tree = Tree::new(
        "[check.many]\nargv = [\"sh\", \"many.sh\"]\n[check.more]\nargv = [\"sh\", \"more.sh\"]\n",
    );
    let many = r#"awk 'BEGIN { for (i = 1; i <= 10001; i++)
    printf "{\"level\":\"notice\",\"title\":\"f%d\"}\n", i }' > "$SWARMOPS_CHECK_REPORT"
"#;
    write(&tree.dir(), "many.sh", many);
    let more = r#"echo '{"level":"error","title":"late"}' > "$SWARMOPS_CHECK_REPORT"; exit 2
"#;
    write(&tree.dir(), "more.sh", more);
    let run = failed_run(&tree.run(&[], &[]));
    let many = check(&run, "many");
    let findings = many["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 10_000);
    assert_eq!(findings[0]["title"], "f1");
    assert_eq!(findings[9_999]["title"], "f10000");
    assert_eq!(many["findings_total"], 10_001);
    assert_eq!(many["reports"][0]["findings"], 10_001);
    let more = check(&run, "more");
    assert!(more.get("findings").is_none(), "{more}");
    assert_eq!(more["findings_total"], 1);
    assert_eq!(run["findings_omitted"], 2);
}

// The reports a check declares (M31-5).

/// The JUnit report nextest's `ci` profile wrote for three tests of swarmops-api, two of whose
/// assertions were broken for it.
static NEXTEST_JUNIT: LazyLock<String> = LazyLock::new(|| {
    support::repo_text("crates/swarmops-ops/tests/fixtures/check/nextest-junit.xml")
});

/// A SARIF log of four failing results and one passing, of the tool `fixture-lint`.
static SARIF: LazyLock<String> =
    LazyLock::new(|| support::repo_text("crates/swarmops-ops/tests/fixtures/check/sarif.json"));

/// A tree whose check `test` declares `out/junit.xml` and runs `test.sh`, which copies the nextest
/// fixture there when `copies`, and exits 101 as a failed `cargo nextest run` does.
fn junit_tree(copies: bool) -> Tree {
    let tree = Tree::new(
        "[check.test]\nargv = [\"sh\", \"test.sh\"]\n\
         reports = [{ format = \"junit\", path = \"out/junit.xml\" }]\n",
    );
    write(&tree.dir(), "fixture/junit.xml", NEXTEST_JUNIT.as_str());
    let script = if copies {
        "mkdir -p out && cp fixture/junit.xml out/junit.xml\nexit 101\n"
    } else {
        "exit 101\n"
    };
    write(&tree.dir(), "test.sh", script);
    tree
}

/// This repository's nextest JUnit file with two failed cases gives two findings with their test
/// names (M31-5's acceptance), end to end: a check that leaves nextest's report where its
/// definition declares it and fails gets a finding for each failed test, `error`, titled by the
/// test and grouped by its binary, and the report's counts; the message counts them.
#[test]
fn nextest_s_junit_file_gives_a_finding_per_failed_test() {
    let tree = junit_tree(true);
    let out = tree.run(&[], &[]);
    let run = failed_run(&out);
    let test = check(&run, "test");
    let findings = test["findings"].as_array().unwrap();
    let shown: Vec<(&str, &str, &str)> = (findings.iter())
        .map(|f| {
            (
                f["level"].as_str().unwrap(),
                f["title"].as_str().unwrap(),
                f["group"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                "error",
                "schema::check::a_check_log_request_defaults_to_the_newest_run",
                "swarmops-api::all"
            ),
            (
                "error",
                "schema::check::a_check_run_request_defaults_to_the_whole_gate",
                "swarmops-api::all"
            ),
        ]
    );
    for finding in findings {
        assert_eq!(finding["report"], 0, "{finding}");
        assert!(
            finding["message"]
                .as_str()
                .unwrap()
                .contains("assertion `left == right` failed"),
            "{finding}"
        );
    }
    assert_eq!(
        test["reports"],
        json!([{"format": "junit", "path": "out/junit.xml", "state": "read", "findings": 2,
                "tests": 3, "failed": 2, "skipped": 0}])
    );
    assert_eq!(test["findings_total"], 2);
    assert_eq!(
        out.envelope()["error"]["message"],
        "1 of 1 checks did not pass: test failed (exit 101, 2 findings)"
    );
}

/// A report left from before is `stale`: put there before the run and not written by the check,
/// it gives no finding; with nothing there, it is `missing`. Neither is the run's error.
#[test]
fn a_report_left_from_before_is_stale() {
    let tree = junit_tree(false);
    let run = failed_run(&tree.run(&[], &[]));
    let test = check(&run, "test");
    assert_eq!(
        test["reports"],
        json!([{"format": "junit", "path": "out/junit.xml", "state": "missing"}])
    );
    assert!(test.get("findings").is_none(), "{test}");

    write(&tree.dir(), "out/junit.xml", NEXTEST_JUNIT.as_str());
    let run = failed_run(&tree.run(&[], &[]));
    let test = check(&run, "test");
    assert_eq!(
        test["reports"],
        json!([{"format": "junit", "path": "out/junit.xml", "state": "stale"}])
    );
    assert!(
        test.get("findings").is_none() && test.get("findings_total").is_none(),
        "{test}"
    );
}

/// A declared report that is a link to a file outside the directory is refused `not_a_file`, and
/// nothing of it is read. A SARIF report gives a finding for each failing result, its path
/// joined to the check's `dir`; both kinds of report in one check keep their order.
#[test]
fn a_linked_report_is_refused_and_a_sarif_one_read() {
    // 1. A link out of the tree.
    let tree = Tree::new(
        "[check.lint]\nargv = [\"sh\", \"lint.sh\"]\ndir = \"app\"\n\
         reports = [{ format = \"junit\", path = \"out/junit.xml\" }, \
         { format = \"sarif\", path = \"out/lint.sarif\" }]\n",
    );
    let outside = tree.tmp().join("outside.xml");
    fs::write(&outside, NEXTEST_JUNIT.as_str()).unwrap();
    write(&tree.dir(), "app/lint.sarif.in", SARIF.as_str());
    let script = format!(
        "mkdir -p out && ln -s {} out/junit.xml && cp lint.sarif.in out/lint.sarif\n",
        outside.display()
    );
    write(&tree.dir(), "app/lint.sh", &script);
    let run = tree.run(&[], &[]).ok();
    let lint = check(&run, "lint");
    let reports = lint["reports"].as_array().unwrap();
    assert_eq!(
        (&reports[0]["state"], &reports[0]["fault"]),
        (&json!("refused"), &json!("not_a_file"))
    );
    assert!(reports[0].get("tests").is_none(), "{lint}");

    // 2. The SARIF report: four findings, their paths below app/, of report 1.
    assert_eq!(
        (
            &reports[1]["state"],
            &reports[1]["findings"],
            &reports[1]["results"]
        ),
        (&json!("read"), &json!(4), &json!(5))
    );
    let findings = lint["findings"].as_array().unwrap();
    let paths: Vec<Option<&str>> = findings.iter().map(|f| f["path"].as_str()).collect();
    assert_eq!(
        paths,
        [
            Some("app/src/lib.rs"),
            Some("app/src/my mod.rs"),
            None,
            None
        ]
    );
    assert!(findings.iter().all(|f| f["report"] == 1), "{lint}");
    assert_eq!(findings[0]["group"], "fixture-lint");
    assert_eq!(lint["outcome"], "passed");
}

/// The workspace form reads a declared report as the directory form does: a clean workspace
/// whose committed check file declares the report, its check writing it below an ignored
/// directory, gets the same findings; `vouched` is false. The MCP tool answers with the same.
#[test]
fn the_workspace_form_reads_a_declared_report() {
    let lab = Lab::new();
    lab.publish(".gitignore", "out/\n");
    lab.publish("fixture/junit.xml", NEXTEST_JUNIT.as_str());
    lab.publish(
        "test.sh",
        "mkdir -p out && cp fixture/junit.xml out/junit.xml\nexit 101\n",
    );
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.test]\nargv = [\"sh\", \"test.sh\"]\n\
         reports = [{ format = \"junit\", path = \"out/junit.xml\" }]\n",
    );
    lab.workspace("w1");
    let run = failed_run(&lab.so(&["check", "run", "--ws", "w1"]));
    assert_eq!(run["vouched"], false);
    let test = check(&run, "test");
    assert_eq!(test["findings_total"], 2, "{test}");
    assert_eq!(test["reports"][0]["state"], "read");
    assert_eq!(
        test["findings"][1]["title"],
        "schema::check::a_check_run_request_defaults_to_the_whole_gate"
    );

    // The MCP tool answers with the same findings and reports in `details.run`.
    let mut server = crate::mcp::Server::start(&["--repo", lab.path(), "--as", AGENT], &[]);
    server.initialize();
    let call = server.call("check_run", json!({"workspace": "w1"}));
    let envelope = &call.envelope;
    assert_eq!(envelope["error"]["code"], "E_CHECK_FAILED", "{envelope}");
    let tool = check(&envelope["error"]["details"]["run"], "test");
    assert_eq!(tool["findings"], test["findings"], "{tool}");
    assert_eq!(tool["findings_total"], 2, "{tool}");
    assert_eq!(tool["reports"], test["reports"], "{tool}");
    server.finish_clean();
}

/// Stages (M30-6): a check of two stages runs under each; a check of one runs under that one
/// only; names select; a name not defined, a name of another stage and a stage with no check
/// are refused, and nothing runs; an unknown stage in the file is refused at its line.
#[test]
fn a_check_of_two_stages_runs_in_both() {
    // 1. docs of two stages, lint of before-land.
    let tree = Tree::new(
        "[check.docs]\nargv = [\"true\"]\nstages = [\"before-land\", \"after-land\"]\n\
         [check.lint]\nargv = [\"true\"]\n",
    );
    let names = |run: &Value| -> Vec<String> {
        (run["checks"].as_array().unwrap().iter())
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let before = tree.run(&[], &[]).ok();
    assert_eq!(names(&before), ["docs", "lint"]);
    assert_eq!(before["stage"], "before-land");
    let after = tree.run(&["--stage", "after-land"], &[]).ok();
    assert_eq!(
        (names(&after), &after["stage"]),
        (vec!["docs".to_owned()], &json!("after-land"))
    );
    assert_eq!(names(&tree.run(&["lint"], &[]).ok()), ["lint"]);

    // 2. Refusals, nothing run.
    let unknown = tree.run(&["nope"], &[]).err("E_INVALID_ARG", 2);
    assert_eq!(unknown["details"]["reason"], "check");
    let other = tree
        .run(&["--stage", "after-land", "lint"], &[])
        .err("E_INVALID_ARG", 2);
    assert_eq!(
        (&other["details"]["reason"], &other["details"]["stages"]),
        (&json!("stage"), &json!(["before-land"]))
    );
    let none = tree
        .run(&["--stage", "deploy"], &[])
        .err("E_INVALID_ARG", 2);
    assert_eq!(none["details"]["reason"], "no_checks");

    // 3. Each hint names the directory, and the command it gives answers there; so does
    //    `check log`'s for a check no run ran.
    let dir = tree.dir();
    let dir = dir.to_str().unwrap();
    let list = format!("swarmops check list --dir {dir} --stage before-land");
    assert_eq!(unknown["hint"], list);
    assert_eq!(
        none["hint"],
        format!("swarmops check list --dir {dir} shows each check's stages")
    );
    let hinted = ["check", "list", "--dir", dir, "--stage", "before-land"];
    run_in(tree.tmp(), &[], &hinted, None).ok();
    let runs = tree.runs();
    let env = [("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
    let log = ["check", "log", "nope", "--dir", dir];
    let never = run_in(tree.tmp(), &env, &log, None).err("E_INVALID_ARG", 2);
    assert_eq!(
        never["hint"],
        format!("start one: swarmops check run --dir {dir}")
    );

    // 4. An unknown stage in the file: refused at the item's line.
    let refused = include_str!("fixtures/check/refused-stage.toml");
    write(&tree.dir(), ".swarmops/checks.toml", refused);
    let error = tree.run(&[], &[]).err("E_CHECK_FILE", 1);
    assert_eq!(
        (&error["details"]["line"], &error["details"]["key"]),
        (&json!(8), &json!("check.unit.stages"))
    );
}

/// A relative `SWARMOPS_CHECK_RUNS_DIR` is refused as a host with no runs root is, with
/// `details.reason` `runs_dir`, and a hint naming an absolute directory.
#[test]
fn a_relative_runs_directory_is_refused_with_a_reason() {
    let tree = Tree::new("[check.ok]\nargv = [\"true\"]\n");
    let dir = tree.dir();
    let line = ["check", "run", "--dir", dir.to_str().unwrap()];
    let out = run_in(
        tree.tmp(),
        &[("SWARMOPS_CHECK_RUNS_DIR", "rel")],
        &line,
        None,
    );
    let error = out.err("E_INVALID_ARG", 2);
    assert_eq!(error["details"]["reason"], "runs_dir", "{error}");
    let hint = error["hint"].as_str().unwrap();
    assert!(
        hint.contains("SWARMOPS_CHECK_RUNS_DIR=\"$PWD/rel\""),
        "{hint}"
    );
    assert!(!tree.tmp().join("rel").exists());
}

/// The directory form writes its runs below `SWARMOPS_CHECK_RUNS_DIR` only, else below the
/// state directory of the environment it is given; never into the tree, nor into a home or state
/// directory it is not given.
#[test]
fn runs_go_below_the_runs_directory_or_the_state_directory() {
    let tree = Tree::new("[check.ok]\nargv = [\"true\"]\n");
    let home = tree.tmp().join("home");
    let state = tree.tmp().join("state");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&state).unwrap();
    let host = [
        ("HOME", home.to_str().unwrap()),
        ("XDG_STATE_HOME", state.to_str().unwrap()),
    ];

    // 1. The variable: the run there, the home and state directories left empty.
    let run = tree.run(&[], &host).ok();
    let dir = PathBuf::from(run["dir"].as_str().unwrap());
    assert!(dir.starts_with(tree.runs()), "{}", dir.display());
    assert!(dir.join("run.json").is_file());
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&state).unwrap().count(), 0);
    let held: Vec<_> = fs::read_dir(tree.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(held, [".swarmops"], "nothing written into the tree");

    // 2. The variable empty: the state directory of the environment given.
    let mut unset = host.to_vec();
    unset.push(("SWARMOPS_CHECK_RUNS_DIR", ""));
    let dir = tree.dir();
    let line = ["check", "run", "--dir", dir.to_str().unwrap()];
    let run = run_in(tree.tmp(), &unset, &line, None).ok();
    let kept = PathBuf::from(run["dir"].as_str().unwrap());
    let roots = [
        state.join("swarmops/check-runs"),
        home.join("Library/Application Support/swarmops/check-runs"),
    ];
    assert!(
        roots.iter().any(|root| kept.starts_with(root)),
        "{}",
        kept.display()
    );
}

/// What a check that runs the binary is passed (`--pass`), so that it stays isolated as the
/// test's own runs are: no login, no curl, no automatic update, the shared memo keys.
const ISOLATED: [&str; 8] = [
    "--pass",
    "SWARMOPS_AUTO_UPDATE",
    "--pass",
    "SWARMOPS_AUTH_FILE",
    "--pass",
    "SWARMOPS_CURL",
    "--pass",
    "SWARMOPS_MEMO_KEY_DIR",
];

/// A store whose main holds a check file of four checks (`env`; `writes`, which writes the store,
/// and `locked`, which commits in its workspace, both `manual`; `docs`, in `docs/`, `deploy`), and
/// a workspace `w1` of the whole tree; the workspace's directory.
pub(crate) fn checked_lab() -> (Lab, PathBuf) {
    let lab = Lab::new();
    let bin = env!("CARGO_BIN_EXE_swarmops");
    let store = lab.path().to_owned();
    let main = crate::ws::main_of(&lab);
    let quoted = |args: &[&str]| -> String {
        let items: Vec<String> = args.iter().map(|a| format!("{a:?}")).collect();
        format!("[{}]", items.join(", "))
    };
    let writes = quoted(&[
        bin,
        "--repo",
        &store,
        "--as",
        AGENT,
        "ref",
        "set",
        "release/probe",
        &main,
        "--create",
    ]);
    let locked = quoted(&[
        bin,
        "--as",
        AGENT,
        "ws",
        "commit",
        "-m",
        "x",
        "--status-after",
        "none",
    ]);
    let checks = format!(
        "version = 1\n[check.env]\nargv = [\"/usr/bin/env\"]\n\
         [check.writes]\nargv = {writes}\nstages = [\"manual\"]\n\
         [check.locked]\nargv = {locked}\nstages = [\"manual\"]\n\
         [check.docs]\nargv = [\"true\"]\ndir = \"docs\"\nstages = [\"deploy\"]\n"
    );
    lab.publish(".swarmops/checks.toml", &checks);
    let ws = lab.workspace("w1");
    (lab, ws)
}

/// The workspace form (M31-1): a clean workspace's checks run on the tree its files stand for,
/// read from the store; `SWARMOPS_WS` and the tree reach the check; an edit is `E_WS_DIRTY` and
/// starts nothing; a check may write the store (no writer lock is held) but not run a `ws`
/// mutation of its workspace (its lock is held); a sparse workspace without a check's directory
/// gives `not_started`.
#[test]
fn the_workspace_form_runs_on_the_tree_and_holds_the_workspace() {
    // 1. The checks on main, and a workspace of the whole tree.
    let (lab, ws) = checked_lab();
    let pass = ISOLATED;

    // 2. Clean: the env check sees the workspace and the tree, which the result names.
    let run = lab.so(&["check", "run", "--ws", "w1"]).ok();
    assert_eq!(
        (&run["vouched"], &run["workspace"]),
        (&json!(false), &json!("w1"))
    );
    let shown = lab.so(&["show", run["changeset"].as_str().unwrap()]).ok();
    assert_eq!(run["tree"], shown["root"]);
    assert!(
        PathBuf::from(run["dir"].as_str().unwrap()).starts_with(ws.join(".swarmws/check-runs"))
    );
    let vars = printed_env(check(&run, "env")["log"].as_str().unwrap());
    let value = |name: &str| vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    assert_eq!(value("SWARMOPS_WS").as_deref(), Some("w1"));
    assert_eq!(
        value("SWARMOPS_CHECK_TREE"),
        run["tree"].as_str().map(str::to_owned)
    );

    // 3. A check writes the store: the run holds no writer lock.
    let mut line = vec!["check", "run", "--ws", "w1", "--stage", "manual", "writes"];
    line.extend(&pass);
    let wrote = lab.so(&line).ok();
    assert_eq!(check(&wrote, "writes")["outcome"], "passed", "{wrote}");
    let refs = lab.so(&["ref", "list"]).ok().to_string();
    assert!(refs.contains("release/probe"), "{refs}");

    // 4. A check runs a mutation of its workspace: the lock is held.
    let mut line = vec!["check", "run", "--ws", "w1", "--stage", "manual", "locked"];
    line.extend(&pass);
    let run = failed_run(&lab.so(&line));
    let locked = check(&run, "locked");
    assert!(
        locked["stdout_tail"]
            .as_str()
            .unwrap()
            .contains("E_WS_LOCKED"),
        "{locked}"
    );

    // 5. An edit: E_WS_DIRTY, nothing run.
    let before = fs::read_dir(ws.join(".swarmws/check-runs"))
        .unwrap()
        .count();
    write(&ws, "README.md", "# edited\n");
    let dirty = lab.so(&["check", "run", "--ws", "w1"]).err("E_WS_DIRTY", 1);
    assert_eq!(dirty["details"]["paths"], json!(["README.md"]));
    assert_eq!(
        fs::read_dir(ws.join(".swarmws/check-runs"))
            .unwrap()
            .count(),
        before
    );

    // 6. A sparse workspace without docs/: its check is not started.
    let sparse = lab.beside("w2");
    let made = lab.so(&[
        "ws",
        "create",
        "w2",
        "--path",
        sparse.to_str().unwrap(),
        "--prefix",
        "src",
    ]);
    made.ok();
    let run = failed_run(&lab.so(&["check", "run", "--ws", "w2", "--stage", "deploy"]));
    assert_eq!(check(&run, "docs")["not_started"], "dir");
}

// `check log` (M31-3).

/// A child whose stdout this test reads a line at a time; killed and reaped when dropped.
struct Streamed {
    /// The process.
    child: swarmops_process::Child,
    /// Its stdout's lines, as a thread of their own reads them.
    lines: std::sync::mpsc::Receiver<String>,
}

impl Streamed {
    /// Spawns `swarmops args` in `cwd` with `env`, its stdout read a line at a time.
    fn spawn(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Streamed {
        use std::io::BufRead as _;
        let mut command = support::swarmops(args, env);
        command
            .current_dir(cwd)
            .stdin(swarmops_process::Stdio::null())
            .stdout(swarmops_process::Stdio::piped())
            .stderr(swarmops_process::Stdio::null());
        let mut child = command.spawn().unwrap();
        let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        let (send, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Streamed { child, lines }
    }

    /// The next envelope it prints, within 60 s.
    fn next(&self) -> Value {
        let line =
            (self.lines.recv_timeout(Duration::from_secs(60))).expect("an envelope within 60 s");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }

    /// Its exit code, within 60 s; it fails the test past that.
    fn exit(&mut self) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            assert!(Instant::now() < deadline, "past its deadline");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Streamed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The texts of `envelope`'s lines.
fn texts(envelope: &Value) -> Vec<String> {
    (envelope["result"]["lines"].as_array().unwrap().iter())
        .map(|line| line["text"].as_str().unwrap().to_owned())
        .collect()
}

/// Waits up to 60 s for a run of the tree to start: its record there.
fn run_started(tree: &Tree) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let records = fs::read_dir(tree.runs())
            .into_iter()
            .flatten()
            .flatten()
            .any(|keyed| {
                fs::read_dir(keyed.path())
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|run| run.path().join("run.json").is_file())
            });
        if records {
            return;
        }
        assert!(Instant::now() < deadline, "no run started");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A follower reads a line that the check wrote before its last one (M31-3's acceptance): the
/// check writes `first`, then waits for a file the test makes only once the follower has
/// printed `first`; then it writes `last`, which the follower prints, with the end.
#[test]
fn a_follower_reads_a_line_before_the_check_s_last() {
    // 1. The run, waiting for `go`.
    let tree = Tree::new(
        "[check.probe]\nargv = [\"sh\", \"-c\", \"echo first; while [ ! -e go ]; do sleep 0.05; \
         done; echo last\"]\n",
    );
    let runs = tree.runs();
    let env = [("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
    let dir = tree.dir();
    let dir = dir.to_str().unwrap();
    let mut run = Streamed::spawn(tree.tmp(), &["check", "run", "--dir", dir], &env);
    run_started(&tree);

    // 2. The follower, until it prints `first`; only then `go`.
    let args = [
        "check",
        "log",
        "--dir",
        dir,
        "probe",
        "--follow",
        "--interval-ms",
        "20",
    ];
    let mut follower = Streamed::spawn(tree.tmp(), &args, &env);
    let mut seen = Vec::new();
    while !seen.iter().any(|text: &String| text == "first") {
        let envelope = follower.next();
        assert_eq!(envelope["op"], "check_log");
        assert_eq!(envelope["result"]["ended"], false, "{envelope}");
        seen.extend(texts(&envelope));
    }
    assert!(!dir_holds(&tree.dir(), "go"));
    fs::write(tree.dir().join("go"), "").unwrap();

    // 3. Then `last`, and the end, exit 0; the run passed.
    let mut last = Value::Null;
    while last["result"]["ended"] != true {
        last = follower.next();
        seen.extend(texts(&last));
    }
    assert!(seen.iter().any(|text| text == "last"), "{seen:?}");
    assert_eq!(
        (&last["result"]["ended_by"], &last["result"]["outcome"]),
        (&json!("end"), &json!("passed"))
    );
    assert_eq!(follower.exit(), 0);
    assert_eq!(run.exit(), 0);
}

/// Whether `dir` holds `name`.
fn dir_holds(dir: &Path, name: &str) -> bool {
    dir.join(name).exists()
}

/// A run killed with SIGKILL leaves its check's log without an end: a follower ends with
/// `runner_gone` once the run's lock is free.
#[test]
fn a_follower_ends_when_its_runner_is_gone() {
    let tree =
        Tree::new("[check.sleeper]\nargv = [\"sh\", \"-c\", \"echo $$ > group; sleep 600\"]\n");
    let runs = tree.runs();
    let env = [("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
    let dir = tree.dir();
    let dir = dir.to_str().unwrap();
    let mut run = Streamed::spawn(tree.tmp(), &["check", "run", "--dir", dir], &env);
    let group = pid_in(&tree.dir(), "group");
    let args = [
        "check",
        "log",
        "--dir",
        dir,
        "sleeper",
        "--follow",
        "--interval-ms",
        "20",
    ];
    let mut follower = Streamed::spawn(tree.tmp(), &args, &env);
    assert_eq!(follower.next()["result"]["ended"], false);
    run.child.kill().unwrap();
    run.child.wait().unwrap();
    let mut last = Value::Null;
    while last["result"]["ended"] != true {
        last = follower.next();
    }
    assert_eq!(last["result"]["ended_by"], "runner_gone");
    assert_eq!(follower.exit(), 0);
    let _ = rustix::process::kill_process_group(group, Signal::KILL);
    assert!(group_gone(group));
}

/// SIGTERM to `swarmops mcp` while its `check_run` runs a sleeper: the sleeper's group is killed,
/// the call is answered (`E_CHECK_FAILED`, the check `cancelled`), the run's record says it
/// ended, and the server exits 0 with a line on stderr instead of reading on. Idle, the server
/// still ends at once on SIGTERM, as any process does.
#[test]
fn a_signal_to_the_mcp_server_stops_its_check_run() {
    // 1. A workspace whose one check writes its group, then sleeps.
    let lab = Lab::new();
    let marks = tempfile::tempdir().unwrap();
    let group_file = marks.path().join("group");
    let script = format!(
        "echo $$ > {0}.tmp && mv {0}.tmp {0}; sleep 600",
        group_file.display()
    );
    let checks = format!("version = 1\n[check.sleeper]\nargv = [\"sh\", \"-c\", {script:?}]\n");
    lab.publish(".swarmops/checks.toml", &checks);
    let ws = lab.workspace("w1");

    // 2. The call, sent; SIGTERM once the check runs.
    let mut server = crate::mcp::Server::start(&["--repo", lab.path(), "--as", AGENT], &[]);
    server.initialize();
    let call = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                      "params": {"name": "check_run", "arguments": {"workspace": "w1"}}});
    server.send(&call);
    let group = pid_in(marks.path(), "group");
    let pid = Pid::from_raw(i32::try_from(server.pid()).unwrap()).unwrap();
    rustix::process::kill_process(pid, Signal::TERM).unwrap();

    // 3. The answer, the group gone, the record ended, the server gone.
    let reply = server.reply();
    assert_eq!(reply["id"], 7, "{reply}");
    let envelope = &reply["result"]["structuredContent"];
    assert_eq!(envelope["error"]["code"], "E_CHECK_FAILED", "{reply}");
    let run = &envelope["error"]["details"]["run"];
    assert_eq!(run["cancelled"], true, "{run}");
    assert_eq!(check(run, "sleeper")["outcome"], "cancelled", "{run}");
    assert!(group_gone(group));
    let record = ws
        .join(".swarmws/check-runs")
        .join(run["run"].as_str().unwrap())
        .join("run.json");
    let record: Value = serde_json::from_str(&fs::read_to_string(record).unwrap()).unwrap();
    assert_eq!(record["state"], "ended");
    let (status, stderr) = server.finish();
    assert!(status.success(), "{status}: {stderr}");
    assert!(
        stderr.contains("a signal came while check_run ran"),
        "{stderr}"
    );

    // 4. Idle, SIGTERM ends the server as it ends any process.
    let mut idle = crate::mcp::Server::start(&["--repo", lab.path(), "--as", AGENT], &[]);
    idle.initialize();
    let pid = Pid::from_raw(i32::try_from(idle.pid()).unwrap()).unwrap();
    rustix::process::kill_process(pid, Signal::TERM).unwrap();
    // Its stdin is closed only once the signal has had time to end it: an end of stdin first
    // would end it with exit 0.
    std::thread::sleep(Duration::from_millis(500));
    let (status, _) = idle.finish();
    assert_eq!(
        swarmops_process::ExitStatusExt::signal(&status),
        Some(15),
        "{status}"
    );
}

/// `check log` of a workspace's run reads the newest run that ran the check, the `--tail` last
/// lines, and the MCP tool `check_log` answers as the command does; another check, or a run
/// that is not there, is refused.
#[test]
fn check_log_reads_a_workspace_s_run_as_its_tool_does() {
    let (lab, _ws) = checked_lab();
    let ran = lab.so(&["check", "run", "--ws", "w1"]).ok();
    let read = lab
        .so(&["check", "log", "--ws", "w1", "env", "--tail", "3"])
        .ok();
    assert_eq!(
        (&read["run"], &read["vouched"], &read["ended"]),
        (&ran["run"], &json!(false), &json!(true))
    );
    assert_eq!(read["lines"].as_array().unwrap().len(), 3);
    assert_eq!(read["outcome"], "passed");
    let total = read["total_lines"].as_u64().unwrap();
    assert_eq!(read["first_line"], total - 2);

    let mut server = crate::mcp::Server::start(&["--repo", lab.path(), "--as", AGENT], &[]);
    server.initialize();
    let tool = server.ok(
        "check_log",
        json!({"workspace": "w1", "check": "env", "tail": 3}),
    );
    assert_eq!(tool["result"], read);

    // The failed checks' logs: none in a green run; after a run with one, the tool answers as
    // the command does, for the newest run and for a run named.
    let none = lab
        .so(&["check", "log", "--ws", "w1", "--failed"])
        .err("E_INVALID_ARG", 2);
    assert_eq!(none["details"]["reason"], "none_failed", "{none}");
    let mut line = vec!["check", "run", "--ws", "w1", "--stage", "manual", "locked"];
    line.extend(&ISOLATED);
    let broke = failed_run(&lab.so(&line));
    let failed = lab
        .so(&["check", "log", "--ws", "w1", "--failed", "--tail", "5"])
        .ok();
    assert_eq!(
        (&failed["run"], &failed["failed"], &failed["check"]),
        (&broke["run"], &json!(["locked"]), &json!("locked"))
    );
    let tool = server.ok(
        "check_log",
        json!({"workspace": "w1", "failed": true, "tail": 5}),
    );
    assert_eq!(tool["result"], failed);
    let run = broke["run"].as_str().unwrap();
    let named = server.ok(
        "check_log",
        json!({"workspace": "w1", "failed": true, "run": run}),
    );
    assert_eq!(named["result"]["failed"], json!(["locked"]));
    let green = ran["run"].as_str().unwrap();
    let call = server.call(
        "check_log",
        json!({"workspace": "w1", "failed": true, "run": green}),
    );
    assert_eq!(call.envelope["error"]["details"]["reason"], "none_failed");
    for arguments in [
        json!({"workspace": "w1"}),
        json!({"workspace": "w1", "check": "env", "failed": true}),
    ] {
        let call = server.call("check_log", arguments);
        assert_eq!(call.envelope["error"]["details"]["reason"], "check");
    }

    let other = lab
        .so(&["check", "log", "--ws", "w1", "nope"])
        .err("E_INVALID_ARG", 2);
    assert_eq!(other["details"]["reason"], "run");
    let gone = [
        "check",
        "log",
        "--ws",
        "w1",
        "env",
        "--run",
        "0193f1e2-0000-7000-8000-000000000000",
    ];
    assert_eq!(
        lab.so(&gone).err("E_INVALID_ARG", 2)["details"]["reason"],
        "run"
    );
}

/// A check whose need failed is skipped and says which: its outcome `skipped`, the need named,
/// no log, the run `E_CHECK_FAILED` naming it, `check log` of it ended as `skipped`, and no line
/// of it among the run lines.
#[test]
fn a_skipped_check_is_named_with_its_need() {
    let tree = Tree::new(
        "[check.build]\nargv = [\"sh\", \"-c\", \"exit 3\"]\n\
         [check.test]\nargv = [\"true\"]\nneeds = [\"build\"]\n\
         [check.docs]\nargv = [\"true\"]\nalways = true\nneeds = [\"build\"]\n",
    );
    let out = tree.run(&[], &[]);
    let error = out.envelope();
    assert_eq!(
        error["error"]["message"],
        "2 of 3 checks did not pass: build failed (exit 3), test skipped (need build)"
    );
    let run = failed_run(&out);
    let outcomes: Vec<(&str, &str)> = (run["checks"].as_array().unwrap().iter())
        .map(|c| (c["name"].as_str().unwrap(), c["outcome"].as_str().unwrap()))
        .collect();
    assert_eq!(
        outcomes,
        [("build", "failed"), ("docs", "passed"), ("test", "skipped")]
    );
    assert_eq!(run["failed"], json!(["build", "test"]));
    assert_eq!(run["cancelled"], false);
    let test = check(&run, "test");
    assert_eq!(test["need"], "build");
    assert!(
        test.get("log").is_none() && test.get("exit_code").is_none(),
        "{test}"
    );

    // Its log ends at once, as skipped.
    let dir = tree.dir();
    let runs = tree.runs();
    let log = run_in(
        tree.tmp(),
        &[("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())],
        &["check", "log", "test", "--dir", dir.to_str().unwrap()],
        None,
    )
    .ok();
    assert_eq!(
        (&log["ended"], &log["ended_by"], &log["outcome"]),
        (&json!(true), &json!("end"), &json!("skipped"))
    );
    assert!(
        log.get("log").is_none() && log["lines"] == json!([]),
        "{log}"
    );
}

// Exclusive groups (M31-8).

/// A tree whose one check `a` runs `script` and names the group `heavy`, waiting at most 0 s.
fn heavy_tree(script: &str) -> Tree {
    Tree::new(&format!(
        "[check.a]\nargv = [\"sh\", \"-c\", {script:?}]\n\
         group = {{ name = \"heavy\", scope = \"host\", wait_s = 0 }}\n"
    ))
}

/// Whether the lock of `heavy.lock` in `locks` is held by a process: its `try_lock` would block.
fn heavy_is_held(locks: &Path) -> bool {
    let file = fs::File::open(locks.join("heavy.lock")).unwrap();
    matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
}

/// The directory for the locks of `tree`, made beside it.
fn locks_of(tree: &Tree) -> PathBuf {
    let locks = tree.tmp().join("locks");
    fs::create_dir_all(&locks).unwrap();
    locks
}

/// The directory of the locks is `--group-locks DIR`, else `SWARMOPS_CHECK_GROUP_LOCKS_DIR`, the
/// flag first; a variable that is not absolute, and a host with neither, are refused with
/// `details.reason` `group_locks_dir` and a hint naming both, before anything runs; a run of
/// checks that name no group asks for neither.
#[test]
fn group_locks_come_from_the_flag_then_the_variable() {
    let tree = heavy_tree("true");
    let locks = locks_of(&tree);
    let dir = locks.to_str().unwrap();
    let ran = |run: &Value| check(run, "a")["group"] == "heavy";

    // The flag alone, the variable alone, and both: the flag wins over a variable that is no
    // directory.
    let run = tree.run(&["--group-locks", dir], &[]).ok();
    assert!(ran(&run), "{run}");
    assert!(locks.join("heavy.lock").is_file());
    let run = tree
        .run(&[], &[("SWARMOPS_CHECK_GROUP_LOCKS_DIR", dir)])
        .ok();
    assert!(ran(&run), "{run}");
    let nowhere = [("SWARMOPS_CHECK_GROUP_LOCKS_DIR", "/nonexistent-swarmops")];
    let run = tree.run(&["--group-locks", dir], &nowhere).ok();
    assert!(ran(&run), "{run}");
    assert_eq!(check(&run, "a")["group_wait_ms"], 0);

    // The variable must be absolute; a host with neither is refused alike.
    for env in [
        &[("SWARMOPS_CHECK_GROUP_LOCKS_DIR", "locks")][..],
        &[("SWARMOPS_CHECK_GROUP_LOCKS_DIR", "")][..],
        &[][..],
    ] {
        let out = tree.run(&[], env);
        let error = out.err("E_INVALID_ARG", 2);
        assert_eq!(error["details"]["reason"], "group_locks_dir", "{error}");
        assert_eq!(error["details"]["group"], "heavy", "{error}");
        let hint = error["hint"].as_str().unwrap();
        assert!(
            hint.contains("--group-locks") && hint.contains("SWARMOPS_CHECK_GROUP_LOCKS_DIR"),
            "{hint}"
        );
    }

    // A check that names no group asks for neither.
    let plain = Tree::new("[check.ok]\nargv = [\"true\"]\n");
    let env = [("SWARMOPS_CHECK_GROUP_LOCKS_DIR", "relative")];
    let run = plain.run(&[], &env).ok();
    assert_eq!(check(&run, "ok")["outcome"], "passed");
}

/// A runner that is killed (SIGKILL) while its check runs leaves the group held for as long as
/// the check lives: the check holds the lock's descriptor too. Once the orphan ends, the lock is
/// free.
#[test]
fn a_killed_runner_leaves_the_group_held_while_its_check_lives() {
    // 1. The runner, its check waiting for a file.
    let tree = heavy_tree("touch started; while [ ! -e go ]; do sleep 0.05; done");
    let locks = locks_of(&tree);
    let dir = tree.dir();
    let runs = tree.runs();
    let line = [
        "check",
        "run",
        "--dir",
        dir.to_str().unwrap(),
        "--group-locks",
        locks.to_str().unwrap(),
    ];
    let env = [("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
    let mut command = support::swarmops(&line, &env);
    command.current_dir(tree.tmp());
    let mut child = Child::spawn(&mut command);

    // 2. Once the check runs, the runner is killed and reaped; the lock is still taken.
    let started = dir.join("started");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !started.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(started.exists(), "the check never started");
    let pid = Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    rustix::process::kill_process(pid, Signal::KILL).unwrap();
    let (_, killed) = child.finish(Instant::now() + Duration::from_secs(60));
    assert!(!killed, "the runner ended by itself");
    let held = heavy_is_held(&locks);
    let go = dir.join("go");
    fs::write(&go, "").unwrap();
    assert!(held, "the orphaned check holds the group");

    // 3. The orphan ends now that it is let go (it is no child of this test): the group is
    //    free, within a bound that only stops the wait for it.
    let deadline = Instant::now() + Duration::from_secs(10);
    while heavy_is_held(&locks) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !heavy_is_held(&locks),
        "the group is free once the check ended"
    );
}

/// A lock file the run makes is readable by every account whatever the runner's umask: started
/// with umask 077, the new `heavy.lock` has mode 0644.
#[test]
fn a_group_lock_made_under_umask_077_is_open_to_other_accounts() {
    use std::os::unix::fs::PermissionsExt as _;
    let tree = heavy_tree("true");
    let locks = locks_of(&tree);
    let dir = tree.dir();
    let runs = tree.runs();
    let line = [
        "check",
        "run",
        "--dir",
        dir.to_str().unwrap(),
        "--group-locks",
        locks.to_str().unwrap(),
    ];
    let env = [("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())];
    let inner = support::swarmops(&line, &env);
    let mut command = swarmops_process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("umask 077; exec \"$0\" \"$@\"")
        .arg(inner.get_program())
        .args(inner.get_args());
    for (name, value) in inner.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command.current_dir(tree.tmp());
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let mode = fs::metadata(locks.join("heavy.lock"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644, "{mode:o}");
}

// Shadow selection (M31-20).

/// Three checks and a change to `docs/x.md`: `a` reads `src/**` (not applicable), `b` reads
/// `docs/**`, `c` declares no input. Each writes `SWARMOPS_CHECK_CHANGED` and what it names into
/// its own files.
fn shadow_tree() -> Tree {
    let script = "echo \"$SWARMOPS_CHECK_NAME ${SWARMOPS_CHECK_CHANGED:-none}\" >> seen.out; \
                  if [ -n \"$SWARMOPS_CHECK_CHANGED\" ]; then cat \"$SWARMOPS_CHECK_CHANGED\" >> paths.out; fi";
    let table = |name: &str, inputs: &str| {
        format!("[check.{name}]\nargv = [\"sh\", \"-c\", {script:?}]\n{inputs}")
    };
    Tree::new(&format!(
        "{}{}{}",
        table("a", "inputs = [\"src/**\"]\n"),
        table("b", "inputs = [\"docs/**\"]\n"),
        table("c", "")
    ))
}

/// `check run --dir --shadow --changed PATH` end to end: every check ran, each has the plan's
/// state and reason, `would_skip` names the one the plan would have skipped, `misses` is empty,
/// the answer says `vouched`, the changed paths reached each check as a file, and the exit is 0.
#[test]
fn shadow_in_a_directory_takes_the_changed_paths() {
    let tree = shadow_tree();
    let out = tree.run(&["--shadow", "--changed", "docs/x.md"], &[]);
    let run = out.ok();
    assert_eq!(run["shadow"], true, "{run}");
    assert_eq!(run["vouched"], true);
    assert_eq!(run["would_skip"], json!(["a"]));
    assert!(
        run.get("misses").is_none() && run.get("plan_error").is_none(),
        "{run}"
    );
    let a = check(&run, "a");
    assert_eq!(
        (&a["plan"], &a["plan_reason"]),
        (&json!("not_applicable"), &json!("no_input_changed"))
    );
    assert_eq!(a["outcome"], "passed", "every check ran: {a}");
    let b = check(&run, "b");
    assert_eq!(
        (&b["plan"], &b["plan_reason"]),
        (&json!("run"), &json!("input_changed"))
    );

    // The changed paths: one file of the run, which every check names.
    let seen = fs::read_to_string(tree.dir().join("seen.out")).unwrap();
    let changed = format!("{}/changed", run["dir"].as_str().unwrap());
    for name in ["a", "b", "c"] {
        assert!(seen.contains(&format!("{name} {changed}")), "{seen}");
    }
    assert_eq!(fs::read_to_string(&changed).unwrap(), "docs/x.md\n");

    // The lines say the same, and `check runs --selection` counts them.
    let dir = tree.dir();
    let runs = tree.runs();
    let page = run_in(
        tree.tmp(),
        &[("SWARMOPS_CHECK_RUNS_DIR", runs.to_str().unwrap())],
        &[
            "check",
            "runs",
            "--dir",
            dir.to_str().unwrap(),
            "--selection",
        ],
        None,
    )
    .ok();
    let selection = &page["selection"];
    assert_eq!(
        (
            &selection["lines"],
            &selection["would_skip"],
            &selection["misses"]
        ),
        (&json!(3), &json!(1), &json!(0)),
        "{page}"
    );
    assert_eq!(page["runs"].as_array().unwrap().len(), 3);
}

/// A `--changed-from` file that is missing records the error and runs every check: each check
/// ran, `plan_error` holds the code and message, stderr has the warning, and the exit is the
/// checks' own (0 here).
#[test]
fn a_shadow_run_with_an_unreadable_changed_file_still_runs_every_check() {
    let tree = shadow_tree();
    let missing = tree.tmp().join("nope.txt");
    let out = tree.run(
        &["--shadow", "--changed-from", missing.to_str().unwrap()],
        &[],
    );
    assert_eq!(out.exit, 0, "{out}");
    let run = out.ok();
    for name in ["a", "b", "c"] {
        let c = check(&run, name);
        assert_eq!(c["outcome"], "passed", "{c}");
        assert_eq!(
            (&c["plan"], &c["plan_reason"]),
            (&json!("run"), &json!("widened"))
        );
    }
    assert_eq!(run["plan_error"]["code"], "E_INVALID_ARG", "{run}");
    assert!(
        run["plan_error"]["message"]
            .as_str()
            .unwrap()
            .contains("nope.txt")
    );
    assert!(run.get("would_skip").is_none(), "{run}");
    assert!(
        out.stderr.contains("warning: shadow plan: "),
        "{}",
        out.stderr
    );
    assert!(
        !Path::new(run["dir"].as_str().unwrap())
            .join("changed")
            .exists()
    );
}

/// `--changed`, `--changed-from` and `--nul` without `--shadow` are `E_INVALID_ARG` with
/// `reason: shadow`; nothing ran.
#[test]
fn changed_paths_without_shadow_are_refused() {
    let tree = shadow_tree();
    for args in [
        &["--changed", "docs/x.md"][..],
        &["--changed-from", "-"][..],
    ] {
        let out = tree.run(args, &[]);
        let error = out.err("E_INVALID_ARG", 2);
        assert_eq!(error["details"]["reason"], "shadow", "{error}");
        assert!(!tree.runs().exists(), "nothing ran");
        assert!(!tree.dir().join("seen.out").exists());
    }
    // A plain run still has no plan and no shadow key.
    let run = tree.run(&[], &[]).ok();
    assert!(
        run.get("shadow").is_none() && check(&run, "a").get("plan").is_none(),
        "{run}"
    );
}
