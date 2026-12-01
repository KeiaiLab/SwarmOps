//! `check status` (M32-3, M32-9, M32-13) through the binary: its envelope, a red roll-up that is
//! still an answer, a read that needs no identity, the caller's mistakes with their reasons, and
//! retention across invocations, each with a clock of its own (`SWARMOPS_TEST_NOW`).

use std::fs;
use std::path::Path;

use serde_json::json;
use swarmops_ops::NOW_ENV;
use swarmops_testkit::store::grant_checks;

use crate::ws::{AGENT, Lab, run_in};

/// `check status` through the binary: its envelope, `op` `check_status`; a red roll-up is still
/// `ok` with exit 0; no `target` without `--target`; the caller's mistakes, with their reasons;
/// and a read that needs no identity.
#[test]
fn check_status_envelope() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\ninputs = [\"src/**\"]\n\
         [check.docs]\nargv = [\"true\"]\nstages = [\"manual\"]\n",
    );
    grant_checks(lab.path(), AGENT);
    let record = |state: &str| {
        let line = [
            "check",
            "record",
            "main",
            "unit",
            "--state",
            state,
            "--summary",
            state,
        ];
        lab.so(&line).ok()
    };

    // 1. Nothing recorded: the check is missing, the verdict pending, and the answer is ok.
    let out = lab.so(&["check", "status"]);
    assert_eq!(out.envelope()["op"], "check_status", "{out}");
    let result = out.ok();
    assert_eq!(result["stage"], "before-land");
    assert_eq!(result["required_by"], "stage");
    assert_eq!(result["required_count"], 1);
    assert_eq!(result["verdict"], "pending");
    assert_eq!(result["checks"][0]["name"], "unit");
    assert_eq!(result["checks"][0]["state"], "missing");
    assert_eq!(result["checks"][0]["waits_on"], "record");
    assert_eq!(result["retention_days"], 90);
    assert!(result.get("target").is_none(), "{result}");
    assert_eq!(result["removed"], json!([]));
    for field in ["tree", "changeset"] {
        assert_eq!(result[field].as_str().map(str::len), Some(64), "{field}");
    }
    assert_eq!(result["checks"][0]["key"].as_str().map(str::len), Some(64));

    // 2. A pass, then a failure after it: each is the answer, green or red, exit 0.
    record("passed");
    let green = lab.so(&["check", "status", "main"]);
    assert_eq!(green.exit, 0, "{green}");
    let green = green.ok();
    assert_eq!(green["verdict"], "passed");
    let line = &green["checks"][0];
    assert_eq!(line["state"], "passed");
    assert_eq!(line["record"]["recorded_by"], AGENT);
    assert_eq!(line["record"]["origin"], "local");
    assert_eq!(line["reused"], false);
    record("failed");
    let red = lab.so(&["check", "status", "--check", "unit", "--target", "main"]);
    assert_eq!(red.exit, 0, "{red}");
    let red = red.ok();
    assert_eq!(red["verdict"], "failed");
    assert_eq!(red["target"], "main");
    assert_eq!(red["checks"][0]["state"], "failed");

    // 3. The manual stage, by the tree's id; no identity is needed to read.
    let tree = green["tree"].as_str().unwrap().to_owned();
    let anonymous = [
        "--repo",
        lab.path(),
        "check",
        "status",
        "--tree",
        &tree,
        "--stage",
        "manual",
    ];
    let manual = run_in(lab.store.tmp(), &[], &anonymous, None).ok();
    assert_eq!(manual["stage"], "manual");
    assert_eq!(manual["checks"][0]["name"], "docs");
    assert!(manual.get("changeset").is_none(), "{manual}");

    // 4. The caller's mistakes.
    let oid = "ab".repeat(20);
    let refused = |line: &[&str], reason: &str| {
        let mut full = vec!["check", "status"];
        full.extend(line);
        let err = lab.so(&full).err("E_INVALID_ARG", 2);
        assert_eq!(err["details"]["reason"], reason, "{err}");
    };
    refused(&["main", "--tree", &tree], "subject");
    refused(&["--tree", &tree, "--git-commit", &oid], "subject");
    refused(&["--tree", "abc"], "tree");
    refused(&["--git-commit", "abc"], "git_commit");
    refused(&["--check", "ghost"], "no_such_check");
    let unknown = lab.so(&["check", "status", "--git-commit", &oid]);
    let unknown = unknown.err("E_REV_NOT_FOUND", 6);
    assert_eq!(
        unknown["details"]["reason"], "git_commit_unknown",
        "{unknown}"
    );
    let stage = lab.so(&["check", "status", "--stage", "nightly"]);
    stage.err("E_INVALID_ARG", 2);
}

/// `check wait` through the binary (M32-4): its envelope, `op` `check_wait`; a result that
/// passed is the roll-up with exit 0, one that failed is `E_CHECK_FAILED` with exit 1, none
/// recorded is `E_CHECK_PENDING` (`timeout`) with exit 4, retryable; a bound over a day is
/// refused. It looks once (`--timeout 0`): no test waits on the clock. Every invocation has the
/// same `SWARMOPS_TEST_NOW`, and each record states the time it completed.
#[test]
fn check_wait_envelope() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\n",
    );
    grant_checks(lab.path(), AGENT);
    let at = 1_760_000_000_i64;
    let run = |now: i64, args: &[&str]| {
        let now = now.to_string();
        let mut line = vec!["--repo", lab.path(), "--as", AGENT];
        line.extend(args);
        run_in(lab.store.tmp(), &[(NOW_ENV, &now)], &line, None)
    };
    let record = |now: i64, state: &str| {
        let done = now.to_string();
        let line = [
            "check",
            "record",
            "main",
            "unit",
            "--state",
            state,
            "--summary",
            state,
            "--completed-at",
            &done,
        ];
        run(now, &line).ok();
    };
    let tree = run(at, &["check", "status"]).ok()["tree"]
        .as_str()
        .unwrap()
        .to_owned();
    let wait = |now: i64| run(now, &["check", "wait", "--tree", &tree, "--timeout", "0"]);

    // 1. Nothing recorded: pending at once, E_CHECK_PENDING, exit 4, retryable, naming the
    //    check it waits on and the line to run again.
    let out = wait(at);
    assert_eq!(out.envelope()["op"], "check_wait", "{out}");
    let pending = out.err("E_CHECK_PENDING", 4);
    assert_eq!(pending["retryable"], true, "{pending}");
    assert_eq!(pending["details"]["reason"], "timeout", "{pending}");
    assert_eq!(pending["details"]["tree"], tree.as_str());
    assert_eq!(pending["details"]["timeout_s"], 0);
    assert_eq!(pending["details"]["stall_s"], 600);
    assert_eq!(
        pending["details"]["waiting"],
        json!([{"name": "unit", "state": "missing"}]),
        "{pending}"
    );
    let hint = pending["hint"].as_str().unwrap();
    assert!(hint.starts_with("swarmops check wait --tree "), "{hint}");

    // 2. A pass: the roll-up, as `check status` gives it, exit 0.
    record(at, "passed");
    let out = wait(at);
    assert_eq!(out.exit, 0, "{out}");
    let waited = out.ok();
    assert_eq!(waited["verdict"], "passed");
    assert_eq!(waited["checks"][0]["state"], "passed");
    let status = run(at, &["check", "status", "--tree", &tree]).ok();
    assert_eq!(waited, status);

    // 3. A failure after it: E_CHECK_FAILED, exit 1, not retryable, naming the check and the
    //    record that failed it.
    record(at + 10, "failed");
    let failed = wait(at + 10).err("E_CHECK_FAILED", 1);
    assert_eq!(failed["retryable"], false, "{failed}");
    assert_eq!(failed["details"]["reason"], "checks_failed", "{failed}");
    assert_eq!(failed["details"]["failed"][0]["name"], "unit");
    assert_eq!(failed["details"]["failed"][0]["state"], "failed");
    assert_eq!(
        failed["details"]["failed"][0]["record"]
            .as_str()
            .map(str::len),
        Some(64)
    );

    // 4. The bounds: a day at most, for the timeout and the stall.
    for (flag, reason) in [("--timeout", "timeout_s"), ("--stall", "stall_s")] {
        let line = ["check", "wait", "--tree", &tree, flag, "86401"];
        let refused = run(at, &line).err("E_INVALID_ARG", 2);
        assert_eq!(refused["details"]["reason"], reason, "{refused}");
        assert_eq!(refused["details"]["max"], 86_400, "{refused}");
    }
}

/// Retention across invocations (M32-13): a result recorded at one time, read two days later
/// with `retention_days = 1`, has left the roll-up (`missing`, nothing uncounted), and an hour
/// after it is still there. Each is a binary of its own, its clock `SWARMOPS_TEST_NOW`.
#[test]
fn check_status_retention_across_invocations() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\n",
    );
    let access = format!(
        "version = 1\n[[grant]]\nwho = [{AGENT:?}]\ncheck = [\"*\"]\n[checks]\nretention_days = 1\n"
    );
    fs::write(Path::new(lab.path()).join("access.toml"), access).unwrap();
    let at = 1_760_000_000_i64;
    let run = |now: i64, args: &[&str]| {
        let now = now.to_string();
        let mut line = vec!["--repo", lab.path(), "--as", AGENT];
        line.extend(args);
        run_in(lab.store.tmp(), &[(NOW_ENV, &now)], &line, None)
    };

    // 1. Recorded at `at`.
    let line = [
        "check",
        "record",
        "main",
        "unit",
        "--state",
        "passed",
        "--summary",
        "ok",
    ];
    run(at, &line).ok();

    // 2. An hour later: counted, an hour old. Two days later: gone, and not even uncounted.
    let soon = run(at + 3_600, &["check", "status"]).ok();
    assert_eq!(soon["retention_days"], 1);
    assert_eq!(soon["checks"][0]["state"], "passed");
    assert_eq!(soon["checks"][0]["record"]["age_s"], 3_600);
    assert_eq!(soon["verdict"], "passed");
    let late = run(at + 2 * 86_400, &["check", "status"]).ok();
    assert_eq!(late["checks"][0]["state"], "missing");
    assert_eq!(late["checks"][0]["uncounted"], 0);
    assert!(late["checks"][0].get("record").is_none(), "{late}");
    assert_eq!(late["verdict"], "pending");
}

/// `check status --target` with a `rules.toml` (M32-15) through the binary: the required list
/// rolls up by the rules (`required_by` `rules`), the stage's other check is listed and not
/// required, a required name no file defines is an outside result, `check wait --target`
/// follows, and a file that does not read refuses with its line. Every invocation has the same
/// `SWARMOPS_TEST_NOW`, and the record states the time it completed.
#[test]
fn check_status_with_rules_envelope() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\n[check.lint]\nargv = [\"true\"]\n",
    );
    grant_checks(lab.path(), AGENT);
    let at = 1_760_000_000_i64;
    let now = at.to_string();
    let run = |args: &[&str]| {
        let mut line = vec!["--repo", lab.path(), "--as", AGENT];
        line.extend(args);
        run_in(lab.store.tmp(), &[(NOW_ENV, &now)], &line, None)
    };
    let rules = |text: &str| fs::write(Path::new(lab.path()).join("rules.toml"), text).unwrap();
    let record = [
        "check",
        "record",
        "main",
        "unit",
        "--state",
        "passed",
        "--summary",
        "ok",
        "--completed-at",
        &now,
    ];
    run(&record).ok();

    // 1. `unit` is required and passed; `lint` is listed, missing and not required.
    rules("version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\"]\n");
    let out = run(&["check", "status", "--target", "main"]);
    assert_eq!(out.envelope()["op"], "check_status", "{out}");
    let result = out.ok();
    assert_eq!(result["required_by"], "rules");
    assert_eq!(result["required_count"], 1);
    assert_eq!(result["verdict"], "passed");
    assert_eq!(result["checks"][0]["name"], "lint");
    assert_eq!(result["checks"][0]["required"], false);
    assert_eq!(result["checks"][0]["state"], "missing");
    assert_eq!(result["checks"][1]["name"], "unit");
    assert_eq!(result["checks"][1]["required"], true);
    assert!(result["checks"][1].get("outside").is_none(), "{result}");

    // 2. Without `--target` nothing reads the file.
    let plain = run(&["check", "status"]).ok();
    assert_eq!(plain["required_by"], "stage");
    assert_eq!(plain["required_count"], 2);

    // 3. A required name no file defines: an outside result, missing, so the verdict is pending
    //    and `check wait --target` waits on it alone.
    rules("version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"unit\", \"ci-ext\"]\n");
    let result = run(&["check", "status", "--target", "main"]).ok();
    assert_eq!(result["required_count"], 2);
    assert_eq!(result["verdict"], "pending");
    assert_eq!(result["checks"][0]["name"], "ci-ext");
    assert_eq!(result["checks"][0]["outside"], true);
    assert_eq!(result["checks"][0]["definition_digest"], "");
    assert_eq!(result["checks"][0]["state"], "missing");
    let wait = run(&["check", "wait", "--target", "main", "--timeout", "0"]);
    let pending = wait.err("E_CHECK_PENDING", 4);
    assert_eq!(
        pending["details"]["waiting"],
        json!([{
            "name": "ci-ext",
            "state": "missing",
            "note": "ci-ext is defined in no check file; results for it cannot be recorded yet"
        }]),
        "{pending}"
    );
    let hint = pending["hint"].as_str().unwrap();
    assert!(
        hint.contains("ci-ext is defined in no check file"),
        "{hint}"
    );

    // 3b. With a rules file, a target that is no ref's name is refused.
    let refused = run(&["check", "status", "--target", "main~0"]).err("E_INVALID_ARG", 2);
    assert_eq!(
        refused["details"]["reason"], "target_not_a_ref",
        "{refused}"
    );

    // 4. A file that does not read refuses `--target`, with its line, and nothing else.
    rules("version = 1\n[[target]]\nref = [\"main\"]\nrequire = []\n");
    let refused = run(&["check", "status", "--target", "main"]).err("E_POLICY_DENIED", 5);
    assert_eq!(
        refused["details"]["reason"], "rules_file_invalid",
        "{refused}"
    );
    assert_eq!(refused["details"]["line"], 4, "{refused}");
    run(&["check", "status"]).ok();
}
