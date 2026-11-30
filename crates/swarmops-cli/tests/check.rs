//! `check list` (M30-1, M30-2) through the binary: the same tree gives the same answer byte for
//! byte, a tree with no file lists nothing, the directory form says the caller vouched, the
//! one check `default` is the command `ws land --check` runs, and no link is followed.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use swarmops_store::MetaLock;
use swarmops_testkit::store::{grant_checks, layout_of};

use crate::ws::{AGENT, Lab, Out, inside, main_of, run_in, write};

/// The plan's fixture, and the same file with a key version 1 does not take on line 11.
const FIXTURE: &str = include_str!("fixtures/check/checks.toml");
const REFUSED: &str = include_str!("fixtures/check/refused.toml");

/// The `result` of `out`'s envelope as printed, byte for byte: what follows `"result":` up to
/// `,"meta":`, which the envelope writes after it.
fn result_text(out: &Out) -> String {
    assert_eq!(out.exit, 0, "{out}");
    let start = out.stdout.find(r#""result":"#).expect("a result") + r#""result":"#.len();
    let end = out.stdout.rfind(r#","meta":"#).expect("a meta");
    out.stdout[start..end].to_owned()
}

/// Commits `changes` (a JSON array) on main's head, as the lab's agent, and moves main there; the
/// changeset.
fn publish_changes(lab: &Lab, changes: &Value) -> String {
    let file = lab.beside("changes.json");
    fs::write(&file, changes.to_string()).unwrap();
    let before = main_of(lab);
    let line = ["commit", "-m", "c", "--changes", file.to_str().unwrap()];
    let committed = lab.so(&[&line[..], &["--parent", &before, "--advance", "main"]].concat());
    committed.ok()["changeset"].as_str().unwrap().to_owned()
}

/// `check list --dir dir`, run beside the store with no store named.
fn list_dir(lab: &Lab, dir: &Path) -> Out {
    run_in(
        lab.store.tmp(),
        &[],
        &["check", "list", "--dir", dir.to_str().unwrap()],
        None,
    )
}

/// Two changesets with the same root tree give the same `result`, byte for byte; so do two runs
/// of the directory form over the same files.
#[test]
fn the_same_tree_gives_the_same_answer() {
    let lab = Lab::new();
    lab.publish(".swarmops/checks.toml", FIXTURE);
    let first = main_of(&lab);
    lab.publish("README.md", "# changed\n");
    lab.publish("README.md", "# acme\n");
    let again = main_of(&lab);
    assert_ne!(first, again, "two changesets");

    let at_first = lab.so(&["check", "list", &first]);
    let at_again = lab.so(&["check", "list", &again]);
    assert_eq!(result_text(&at_first), result_text(&at_again));
    assert_eq!(at_first.ok()["checks"].as_array().unwrap().len(), 3);

    let dir = lab.beside("tree");
    write(&dir, ".swarmops/checks.toml", FIXTURE);
    let once = list_dir(&lab, &dir);
    let twice = list_dir(&lab, &dir);
    assert_eq!(result_text(&once), result_text(&twice));
    assert_eq!(once.ok()["checks"], at_first.ok()["checks"]);
}

/// A tree with no check file, in the store or in a directory, lists no check and exits 0.
#[test]
fn no_file_lists_nothing() {
    let lab = Lab::new();
    let stored = lab.so(&["check", "list"]).ok();
    assert_eq!(stored["checks"], json!([]));
    assert_eq!(stored["vouched"], false);
    assert!(stored.get("file").is_none(), "{stored}");

    let dir = lab.beside("empty");
    fs::create_dir_all(&dir).unwrap();
    let listed = list_dir(&lab, &dir).ok();
    assert_eq!(listed, json!({"vouched": true, "checks": []}));
}

/// `vouched` is true in every answer of the directory form, a refusal's details included, and
/// false in every answer of the store form.
#[test]
fn the_directory_form_says_the_caller_vouched() {
    let lab = Lab::new();
    let dir = lab.beside("tree");
    write(&dir, ".swarmops/checks.toml", FIXTURE);
    assert_eq!(list_dir(&lab, &dir).ok()["vouched"], true);
    write(&dir, ".swarmops/checks.toml", REFUSED);
    let refused = list_dir(&lab, &dir).err("E_CHECK_FILE", 1);
    assert_eq!(refused["details"]["vouched"], true, "{refused}");
    assert_eq!(refused["details"]["line"], 11, "{refused}");

    lab.publish(".swarmops/checks.toml", FIXTURE);
    assert_eq!(lab.so(&["check", "list"]).ok()["vouched"], false);
    lab.publish(".swarmops/checks.toml", REFUSED);
    let refused = lab.so(&["check", "list"]).err("E_CHECK_FILE", 1);
    assert_eq!(refused["details"]["vouched"], false, "{refused}");
}

/// The directory form opens no store: a store named that does not exist changes nothing, and
/// the envelope names none. Both forms at once is a usage error.
#[test]
fn the_directory_form_opens_no_store() {
    let lab = Lab::new();
    let dir = lab.beside("tree");
    write(&dir, ".swarmops/checks.toml", FIXTURE);
    let line = [
        "--repo",
        "/nonexistent/store",
        "--as",
        "x",
        "check",
        "list",
        "--dir",
    ];
    let named = run_in(
        lab.store.tmp(),
        &[("SWARMOPS_REPO", "/nonexistent/other")],
        &[&line[..], &[dir.to_str().unwrap()]].concat(),
        None,
    );
    assert_eq!(named.ok()["checks"].as_array().unwrap().len(), 3);
    assert!(named.envelope()["meta"].get("repo").is_none(), "{named}");

    let both = lab.so(&["check", "list", "main", "--dir", "."]);
    let error = both.err("E_INVALID_ARG", 2);
    assert!(
        error["message"].as_str().unwrap().contains("--dir"),
        "{error}"
    );
    let nowhere = list_dir(&lab, &lab.beside("missing"));
    assert_eq!(nowhere.err("E_INVALID_ARG", 2)["details"]["reason"], "dir");
}

/// A symbolic link at `.swarmops/checks.toml` is refused, `not_a_file`, in the tree and in a
/// directory: its target is never read.
#[test]
fn a_link_is_not_a_check_file() {
    let lab = Lab::new();
    publish_changes(
        &lab,
        &json!([
            {"path": "other.toml", "op": "put", "content": {"inline": FIXTURE}},
            {"path": ".swarmops/checks.toml", "op": "put", "mode": "symlink",
             "content": {"inline": "../other.toml"}},
        ]),
    );
    let stored = lab.so(&["check", "list"]).err("E_CHECK_FILE", 1);
    assert_eq!(stored["details"]["reason"], "not_a_file", "{stored}");

    let dir = lab.beside("tree");
    write(&dir, "other.toml", FIXTURE);
    fs::create_dir_all(dir.join(".swarmops")).unwrap();
    std::os::unix::fs::symlink("../other.toml", dir.join(".swarmops/checks.toml")).unwrap();
    let linked = list_dir(&lab, &dir).err("E_CHECK_FILE", 1);
    assert_eq!(linked["details"]["reason"], "not_a_file", "{linked}");
    assert_eq!(linked["details"]["vouched"], true, "{linked}");
}

/// A `workspaces.json` to publish, made from where its check is to leave its mark.
type Config = fn(&Path) -> String;

/// `check.argv` of `workspaces.json` still reads as the one check `default`, and `check list`
/// refuses every file `ws land --check` refuses: where it lists `default`, the land runs that
/// argv; where it lists none, the land has no command to run; where the land refuses the file, so
/// does `check list`. The one pinned disagreement: `check list` holds `check.timeout_s` (and
/// `check.argv`) to version 1's rules, which the land does not read, so a timeout past 86,400 s
/// is refused by `check list` and run by the land (known limitations, target M31-10). Each case
/// lands from a workspace made before the file was published.
#[test]
fn the_legacy_check_is_what_a_checked_land_runs() {
    let ran = |lab: &Lab| lab.beside("ran.txt");
    let cases: [(&str, Config); 6] = [
        ("valid", |ran| {
            let script = format!("echo checked > {}", ran.display());
            json!({"check": {"argv": ["sh", "-c", script]}}).to_string()
        }),
        ("empty", |_| r#"{"check": {"argv": []}}"#.to_owned()),
        ("no check", |_| r#"{"prefixes": []}"#.to_owned()),
        ("not json", |_| "{\"check\": ".to_owned()),
        ("argv a string", |_| {
            r#"{"check": {"argv": "make"}}"#.to_owned()
        }),
        ("timeout past version 1", |ran| {
            let script = format!("echo checked > {}", ran.display());
            json!({"check": {"argv": ["sh", "-c", script], "timeout_s": 100_000}}).to_string()
        }),
    ];
    for (case, config) in cases {
        // 1. A workspace with an edit, then the file at main.
        let lab = Lab::new();
        let dir = lab.workspace("w1");
        write(&dir, "src/new.rs", "pub fn g() {}\n");
        let config = config(&ran(&lab));
        lab.publish(".swarmops/workspaces.json", &config);

        // 2. What each says.
        let listed = lab.so(&["check", "list"]);
        let landed = inside(&dir, &["ws", "land", "-m", "land", "--check"]);
        match case {
            "valid" => {
                let checks = listed.ok()["checks"].clone();
                let argv = &checks[0]["argv"];
                assert_eq!(checks[0]["name"], "default", "{case}");
                let given: Value = serde_json::from_str(&config).unwrap();
                assert_eq!(argv, &given["check"]["argv"], "{case}");
                assert_eq!(landed.exit, 0, "{case}: {landed}");
                let said = fs::read_to_string(ran(&lab)).expect("the check ran");
                assert_eq!(said, "checked\n", "{case}");
            }
            "timeout past version 1" => {
                let refused = listed.err("E_CHECK_FILE", 1);
                assert_eq!(refused["details"]["key"], "check.timeout_s", "{refused}");
                assert_eq!(landed.exit, 0, "{case}: {landed}");
                let said = fs::read_to_string(ran(&lab)).expect("the check ran");
                assert_eq!(said, "checked\n", "{case}");
            }
            "empty" | "no check" => {
                assert_eq!(listed.ok()["checks"], json!([]), "{case}");
                let error = landed.err("E_INVALID_ARG", 2);
                assert_eq!(error["details"]["missing"], "check", "{case}: {error}");
            }
            _ => {
                let refused = listed.err("E_CHECK_FILE", 1);
                assert_eq!(refused["details"]["file"], ".swarmops/workspaces.json");
                let error = landed.err("E_INVALID_ARG", 2);
                assert!(
                    error["message"]
                        .as_str()
                        .unwrap()
                        .contains("workspaces.json"),
                    "{case}: {error}"
                );
            }
        }
        assert!(
            !ran(&lab).exists() || case == "valid" || case == "timeout past version 1",
            "{case}: nothing ran"
        );
    }
}

/// This repository's own `.swarmops/checks.toml` lints clean through the directory form, as the
/// gate's `check lint --dir .` reads it: every need names a check of the stage, every pattern
/// matches a path, every directory is there. Run here, a fault shows in the test run, not only in
/// the recipe's last lines.
#[test]
fn this_repository_s_check_file_lints_clean() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lab = Lab::new();
    let out = run_in(
        lab.store.tmp(),
        &[],
        &["check", "lint", "--dir", root.to_str().unwrap()],
        None,
    );
    let linted = out.ok();
    assert_eq!(linted["vouched"], true, "{linted}");
    assert_eq!(linted["file"], ".swarmops/checks.toml", "{linted}");
    assert_eq!(linted["faults"], json!([]), "{linted}");
    assert!(linted["checks"].as_u64().is_some_and(|n| n > 0), "{linted}");
}

/// This repository's own `.swarmops/checks.toml` lists through the directory form, as `just check`
/// lists it: the gate's seven checks, each a recipe of the justfile run by `just`, with no shell.
#[test]
fn this_repository_s_checks_are_its_recipes() {
    // 1. The file, listed from the repository's root.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lab = Lab::new();
    let listed = list_dir(&lab, &root).ok();
    assert_eq!(listed["vouched"], true, "{listed}");
    assert_eq!(listed["file"], ".swarmops/checks.toml", "{listed}");
    let checks = listed["checks"].as_array().unwrap();
    let names: Vec<&str> = checks.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "check",
            "check-compare",
            "dev-check",
            "lint-workflows",
            "server-acceptance",
            "server-entrances",
            "site-check",
        ]
    );

    // 2. Each one's stages: the gate's two before-land, the rest manual (M30-6).
    let stages: Vec<(&str, &Value)> = (checks.iter())
        .map(|c| (c["name"].as_str().unwrap(), &c["stages"]))
        .collect();
    let (gate, manual) = (json!(["before-land"]), json!(["manual"]));
    assert_eq!(
        stages,
        [
            ("check", &gate),
            ("check-compare", &gate),
            ("dev-check", &manual),
            ("lint-workflows", &manual),
            ("server-acceptance", &manual),
            ("server-entrances", &manual),
            ("site-check", &manual),
        ]
    );
    let text = fs::read_to_string(root.join(".swarmops/checks.toml")).unwrap();
    assert_eq!(
        text.matches("\nstages = ").count(),
        7,
        "every check writes its stages"
    );

    // 3. Each one `just <recipe>`, at the root, the recipe its name, and the justfile has it.
    let justfile = fs::read_to_string(root.join("justfile")).unwrap();
    let recipes: Vec<&str> = (justfile.lines())
        .filter(|line| !line.starts_with([' ', '\t', '#']) && !line.contains(":="))
        .filter_map(|line| line.split([' ', ':']).next())
        .filter(|name| !name.is_empty() && *name != "set")
        .collect();
    for check in checks {
        let name = check["name"].as_str().unwrap();
        assert_eq!(check["argv"], json!(["just", name]), "{name}");
        assert_eq!(check["dir"], ".", "{name}");
        assert!(recipes.contains(&name), "{name}: no recipe in {recipes:?}");
    }

    // 4. The gate's check alone declares a report: the JUnit file of nextest's `ci` profile
    //    (M31-5, step 3).
    let reports: Vec<(&str, &Value)> = (checks.iter())
        .filter_map(|c| Some((c["name"].as_str().unwrap(), c.get("reports")?)))
        .collect();
    let junit = json!([{"format": "junit", "path": "target/nextest/ci/junit.xml"}]);
    assert_eq!(reports, [("check", &junit)]);
}

/// The JUnit report the gate's check declares is where its test run leaves it: nextest's `ci`
/// profile writes `junit.xml` below `target/nextest/ci/`; ci.yml's `check` job runs the gate with
/// that profile and still uploads that file; the `check` recipe copies the report there from a
/// target directory elsewhere when it is newer, keeping its times, and exits with nextest's
/// status.
#[test]
fn this_repository_s_junit_report_is_where_its_check_reads_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();

    // 1. The profile's report.
    let nextest = read(".config/nextest.toml");
    let junit = nextest
        .split("[profile.ci.junit]")
        .nth(1)
        .expect("nextest.toml has [profile.ci.junit]");
    let path = (junit.lines())
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.trim().strip_prefix("path = "));
    assert_eq!(path, Some("\"junit.xml\""));
    let declared = "target/nextest/ci/junit.xml";
    let checks = read(".swarmops/checks.toml");
    assert!(
        checks.contains(&format!(
            "reports = [{{ format = \"junit\", path = \"{declared}\" }}]"
        )),
        "the check file declares {declared}"
    );

    // 2. CI's check job: the profile, and the upload of the same file, which stays.
    let ci = read(".github/workflows/ci.yml");
    let job = job_text(&ci, "check");
    assert!(
        job.contains("NEXTEST_PROFILE: ci"),
        "the check job sets the ci profile"
    );
    assert!(
        job.contains(&format!("path: {declared}")),
        "the check job uploads {declared}"
    );

    // 3. The recipe's copy into the tree.
    let justfile = read("justfile");
    let (_, commands) = recipe_commands(&justfile, "check");
    let run = (commands.iter())
        .find(|command| command.contains("cargo nextest run --locked --workspace"))
        .expect("the check recipe runs the workspace's tests");
    for part in [
        "|| status=$?",
        "profile=\"${NEXTEST_PROFILE:-default}\"",
        "made=\"${CARGO_TARGET_DIR:-target}/nextest/$profile/junit.xml\"",
        "kept=\"target/nextest/$profile/junit.xml\"",
        "[ \"$made\" -nt \"$kept\" ]",
        "cp -p \"$made\" \"$kept\"",
        "exit \"$status\"",
    ] {
        assert!(run.contains(part), "{part} in {run}");
    }
}

/// The gate's checks, the `before-land` ones, run one after the other inside ci.yml's `check` job:
/// their timeouts, with the runner's grace and drain after each one's kill, leave the job
/// [`SETUP_S`] of its `timeout-minutes` for its checkout and tool steps, so that a hung check
/// ends with its own timeout, not with the job's kill.
#[test]
fn this_repository_s_gate_fits_its_job() {
    // 1. The job's limit.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    let job = job_text(&ci, "check");
    let minutes: Vec<u64> = (job.lines())
        .filter_map(|line| line.trim().strip_prefix("timeout-minutes:"))
        .map(|value| value.trim().parse().unwrap())
        .collect();
    assert_eq!(
        minutes.len(),
        1,
        "one timeout-minutes in the check job: {minutes:?}"
    );
    let job_s = minutes[0] * 60;

    // 2. The before-land checks' timeouts, together, a minute under it.
    let lab = Lab::new();
    let listed = list_dir(&lab, &root).ok();
    let gate: Vec<(&str, u64)> = (listed["checks"].as_array().unwrap().iter())
        .filter(|c| {
            c["stages"]
                .as_array()
                .unwrap()
                .contains(&json!("before-land"))
        })
        .map(|c| {
            (
                c["name"].as_str().unwrap(),
                c["timeout_s"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(gate, [("check", 1420), ("check-compare", 300)]);

    // 3. Each check's timeout, and past it the kill's grace and drain, plus the steps' allowance.
    let after_kill = (swarmops_ws::run::GRACE + swarmops_ws::run::DRAIN).as_secs();
    let total: u64 = gate.iter().map(|(_, s)| s + after_kill).sum();
    assert!(
        total + SETUP_S <= job_s,
        "the gate's checks take up to {total} s with grace and drain, the job {job_s} s, less \
         {SETUP_S} for its steps"
    );
}

/// What the `check` job's steps before the gate (checkout, the toolchain, install-action, the
/// cache, and after the switch the pinned build's download) are allowed: a minute. Stated, not
/// measured: it is to be read from the runners' recent runs before ci.yml switches to
/// `check run`, and this and the check's timeout set from it.
const SETUP_S: u64 = 60;

/// The four recipes that stand for a workflow job of several steps run the job's own commands, so
/// that `.swarmops/checks.toml` names what GitHub runs: a change to one side alone fails here.
/// The differences are the ones the justfile's comment names, and nothing else: a temporary
/// directory in place of `RUNNER_TEMP`, the actionlint pins as shell variables in place of the
/// step's `env`, and the site job's branch for the build and its stamp check against the commit
/// built, which only the job knows.
#[test]
fn the_check_recipes_run_their_jobs_steps() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let justfile = read("justfile");
    let without = |commands: Vec<String>, dropped: &[&str]| -> Vec<String> {
        (commands.into_iter())
            .filter(|command| !dropped.contains(&command.as_str()))
            .collect()
    };

    // 1. server.yml's two jobs, line for line after the toolchain's install.
    let server = read(".github/workflows/server.yml");
    for (recipe, job) in [
        ("server-entrances", "entrances"),
        ("server-acceptance", "acceptance"),
    ] {
        let (deps, commands) = recipe_commands(&justfile, recipe);
        assert!(deps.is_empty(), "{recipe}: {deps:?}");
        let steps = without(
            job_commands(&server, job),
            &["rustup toolchain install --no-self-update"],
        );
        assert_eq!(commands, steps, "{recipe} and server.yml's {job}");
    }

    // 2. site.yml's `site` job: the recipe's dependencies run as `just <dep>`, the build's branch
    //    and the stamp check against the commit built aside.
    let site = read(".github/workflows/site.yml");
    let (deps, commands) = recipe_commands(&justfile, "site-check");
    let mut recipe: Vec<String> = deps.iter().map(|dep| format!("just {dep}")).collect();
    recipe.extend(commands);
    let steps: Vec<String> = (job_commands(&site, "site").into_iter())
        .filter(|command| !command.starts_with("node web/scripts/check-stamp.mjs --sha "))
        .map(|command| command.replace("GITHUB_REF_NAME=\"$SCOPE_BRANCH\" ", ""))
        .collect();
    assert_eq!(recipe, steps, "site-check and site.yml's site");

    // 3. ci.yml's `zizmor` job after its zizmor audit, the pins and the directory aside.
    let ci = read(".github/workflows/ci.yml");
    let (deps, commands) = recipe_commands(&justfile, "lint-workflows");
    assert!(deps.is_empty(), "lint-workflows: {deps:?}");
    let job = job_text(&ci, "zizmor");
    let pin = |key: &str| {
        let line = (job.lines())
            .find_map(|line| line.trim().strip_prefix(&format!("{key}: ")))
            .unwrap_or_else(|| panic!("ci.yml's zizmor job sets no {key}"));
        line.trim().to_owned()
    };
    let version = format!("version={}", pin("ACTIONLINT_VERSION"));
    let sha256 = format!("sha256={}", pin("ACTIONLINT_SHA256"));
    assert!(commands.contains(&version), "{version}: {commands:#?}");
    assert!(commands.contains(&sha256), "{sha256}: {commands:#?}");
    let recipe = without(
        commands,
        &[
            "#!/usr/bin/env bash",
            "set -euo pipefail",
            &version,
            &sha256,
            "dir=\"$(mktemp -d)\"",
            "trap 'rm -rf \"$dir\"' EXIT",
        ],
    );
    let steps: Vec<String> = without(
        job_commands(&ci, "zizmor"),
        &["dir=\"$RUNNER_TEMP/actionlint\"", "mkdir -p \"$dir\""],
    )
    .into_iter()
    .map(|command| {
        (command.replace("ACTIONLINT_VERSION", "version")).replace("ACTIONLINT_SHA256", "sha256")
    })
    .collect();
    assert_eq!(recipe, steps, "lint-workflows and ci.yml's zizmor");
}

/// The text of `job` in the workflow `text`: its lines, from `  <job>:` to the next job.
fn job_text(text: &str, job: &str) -> String {
    let head = format!("  {job}:");
    let mut lines = text.lines().skip_while(|line| *line != head);
    assert!(lines.next().is_some(), "no job {job}");
    lines
        .take_while(|line| line.is_empty() || line.starts_with("   ") || line.starts_with("  #"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The commands `job`'s `run:` steps hold, in order: a block's lines, comments and blank lines
/// left out, a line ending in `\` joined to the next.
fn job_commands(text: &str, job: &str) -> Vec<String> {
    let job = job_text(text, job);
    let lines: Vec<&str> = job.lines().collect();
    let mut script = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        let trimmed = line.trim_start();
        let key = trimmed.strip_prefix("- ").unwrap_or(trimmed);
        at += 1;
        let Some(value) = key.strip_prefix("run:") else {
            continue;
        };
        let value = value.trim();
        if value != "|" {
            script.push(value.to_owned());
            continue;
        }
        let indent = line.len() - trimmed.len();
        while at < lines.len() {
            let next = lines[at];
            let deeper = next.len() - next.trim_start().len() > indent;
            if !next.trim().is_empty() && !deeper {
                break;
            }
            script.push(next.trim().to_owned());
            at += 1;
        }
    }
    joined(script)
}

/// The dependencies of `recipe` and the commands of its body: its lines, comments and blank lines
/// left out, a line ending in `\` joined to the next.
fn recipe_commands(justfile: &str, recipe: &str) -> (Vec<String>, Vec<String>) {
    let mut lines = justfile
        .lines()
        .skip_while(|line| line.split(':').next() != Some(recipe) || line.contains(":="));
    let head = lines.next().unwrap_or_else(|| panic!("no recipe {recipe}"));
    let deps = head[recipe.len() + 1..]
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let body = lines
        .take_while(|line| line.starts_with("    "))
        .map(|line| line.trim().to_owned())
        .collect();
    (deps, joined(body))
}

/// `lines` as commands: comments and blank lines left out, a line ending in `\` joined to the
/// next, each trimmed.
fn joined(lines: Vec<String>) -> Vec<String> {
    let mut commands: Vec<String> = Vec::new();
    let mut open = false;
    for line in lines {
        if !open && (line.is_empty() || (line.starts_with('#') && !line.starts_with("#!"))) {
            continue;
        }
        let (text, continued) = match line.strip_suffix('\\') {
            Some(text) => (text.trim_end().to_owned(), true),
            None => (line, false),
        };
        match commands.last_mut() {
            Some(last) if open => {
                last.push(' ');
                last.push_str(&text);
            }
            _ => commands.push(text),
        }
        open = continued;
    }
    commands
}

/// Three checks for the plan's tests: `all` declares no input, `docs` reads the files below
/// `docs`, `rust` those below `src` and the manifest.
const PLAN_CHECKS: &str = "version = 1\n[check.all]\nargv = [\"true\"]\n\
    [check.docs]\nargv = [\"true\"]\ninputs = [\"docs/**\"]\n\
    [check.rust]\nargv = [\"true\"]\ninputs = [\"src/**\", \"Cargo.toml\"]\n";

/// The `checks` of a plan as `name state reason`.
fn plan_marks(plan: &Value) -> Vec<String> {
    (plan["checks"].as_array().unwrap().iter())
        .map(|c| {
            let field = |key: &str| c[key].as_str().unwrap().to_owned();
            format!("{} {} {}", field("name"), field("state"), field("reason"))
        })
        .collect()
}

/// A change of a source file, planned in the store, in a workspace holding the same edit and in
/// a directory given the same path, gives the same checks the same states for the same reasons.
#[test]
fn the_three_forms_agree_on_one_change() {
    // 1. The check file on main, a workspace of it, and a change off main that edits a source.
    let lab = Lab::new();
    lab.publish(".swarmops/checks.toml", PLAN_CHECKS);
    let dir = lab.workspace("w");
    let base = main_of(&lab);
    let head = lab
        .store
        .commit(AGENT, "src/lib.rs", "pub fn f() { 2 }\n", Some(&base));

    // 2. The store form: the change's head named.
    let stored = lab.so(&["check", "plan", &head]).ok();
    assert_eq!(stored["vouched"], false, "{stored}");
    assert_eq!(stored["outcome"], "clean", "{stored}");
    assert_eq!(stored["changed"], 1, "{stored}");
    let expected = [
        "all run whole_tree",
        "docs not_applicable no_input_changed",
        "rust run input_changed",
    ];
    assert_eq!(plan_marks(&stored), expected);

    // 3. The workspace form: the edit on disk; vouched for, no tree, the workspace named.
    write(&dir, "src/lib.rs", "pub fn f() { 2 }\n");
    let edited = inside(&dir, &["check", "plan"]).ok();
    assert_eq!(plan_marks(&edited), expected);
    assert_eq!(edited["vouched"], true, "{edited}");
    assert_eq!(edited["workspace"], "w", "{edited}");
    assert!(edited.get("tree").is_none(), "{edited}");
    assert_eq!(edited["checks"], stored["checks"]);

    // 4. The directory form: the same file and the path given.
    let tree = lab.beside("tree");
    write(&tree, ".swarmops/checks.toml", PLAN_CHECKS);
    let dir_arg = tree.to_str().unwrap();
    let line = ["check", "plan", "--dir", dir_arg, "--changed", "src/lib.rs"];
    let given = run_in(lab.store.tmp(), &[], &line, None).ok();
    assert_eq!(given["vouched"], true, "{given}");
    assert_eq!(given["checks"], stored["checks"]);
}

/// The directory form opens no store: a store named that is not there changes nothing, and the
/// envelope names none; the changed paths come from a file or from standard input, by line or by
/// NUL; and a head with `--dir`, or paths with no `--dir`, is a usage error.
#[test]
fn the_directory_form_of_plan_opens_no_store() {
    let lab = Lab::new();
    let tree = lab.beside("tree");
    write(&tree, ".swarmops/checks.toml", PLAN_CHECKS);
    let dir_arg = tree.to_str().unwrap();
    let elsewhere = [("SWARMOPS_REPO", "/nonexistent/other")];
    let plan = |args: &[&str], stdin: Option<&str>| {
        let line = [&["check", "plan", "--dir", dir_arg][..], args].concat();
        run_in(lab.store.tmp(), &elsewhere, &line, stdin)
    };

    // 1. A file of lines, then standard input, then NUL entries.
    let lines = lab.beside("lines");
    write(&lines, "changed.txt", "docs/a.md\nREADME.md\n");
    let file = lines.join("changed.txt");
    let by_file = plan(&["--changed-from", file.to_str().unwrap()], None);
    assert!(
        by_file.envelope()["meta"].get("repo").is_none(),
        "{by_file}"
    );
    let by_file = by_file.ok();
    assert_eq!(by_file["changed"], 2, "{by_file}");
    assert_eq!(
        plan_marks(&by_file),
        [
            "all run whole_tree",
            "docs run input_changed",
            "rust not_applicable no_input_changed"
        ]
    );
    let by_stdin = plan(&["--changed-from", "-"], Some("docs/a.md\nREADME.md\n")).ok();
    assert_eq!(by_stdin["checks"], by_file["checks"]);
    let by_nul = plan(
        &["--changed-from", "-", "--nul"],
        Some("docs/a.md\0README.md\0"),
    )
    .ok();
    assert_eq!(by_nul["checks"], by_file["checks"]);

    // 2. Both forms at once is a usage error; so are paths with no directory.
    lab.so(&["check", "plan", "main", "--dir", dir_arg])
        .err("E_INVALID_ARG", 2);
    lab.so(&["check", "plan", "main", "--changed", "a"])
        .err("E_INVALID_ARG", 2);
    lab.so(&["check", "plan", "--changed", "a"])
        .err("E_INVALID_ARG", 2);
    lab.so(&["check", "plan", "--base", "main"])
        .err("E_INVALID_ARG", 2);
    lab.so(&["check", "plan", "--dir", dir_arg, "--key", "k"])
        .err("E_INVALID_ARG", 2);
}

/// A plan reads the store and the workspace while another process holds the store's writer
/// lock: it answers, and does not wait for it.
#[test]
fn a_plan_answers_while_the_writer_lock_is_held() {
    let lab = Lab::new();
    lab.publish(".swarmops/checks.toml", PLAN_CHECKS);
    let dir = lab.workspace("w");
    write(&dir, "src/lib.rs", "pub fn f() { 3 }\n");
    let base = main_of(&lab);
    let head = lab.store.commit(AGENT, "docs/new.md", "new\n", Some(&base));

    let root = camino::Utf8PathBuf::from(lab.path());
    let layout = layout_of(root);
    let writer = MetaLock::acquire(&layout, Duration::from_secs(1)).expect("take meta/lock");
    let stored = lab.so(&["check", "plan", &head]);
    let edited = inside(&dir, &["check", "plan"]);
    drop(writer);

    assert_eq!(stored.ok()["changed"], 1, "{stored}");
    assert_eq!(edited.ok()["vouched"], true, "{edited}");
}

/// A `--changed-from` that names no file is `E_INVALID_ARG`, reason `changed_from`, exit 2; so
/// is one that names a directory.
#[test]
fn a_changed_from_file_that_is_missing_is_refused() {
    let lab = Lab::new();
    let tree = lab.beside("tree");
    write(&tree, ".swarmops/checks.toml", PLAN_CHECKS);
    let dir_arg = tree.to_str().unwrap();
    let missing = lab.beside("missing.txt");
    for from in [missing.to_str().unwrap(), dir_arg] {
        let line = ["check", "plan", "--dir", dir_arg, "--changed-from", from];
        let refused = run_in(lab.store.tmp(), &[], &line, None).err("E_INVALID_ARG", 2);
        assert_eq!(refused["details"]["reason"], "changed_from", "{refused}");
    }
}

/// `check record` (M32-2) through the binary: its envelope, `op` `check_record`, the record
/// and key as 64 hex digits; the same record again replayed; a report file read and stored; the
/// caller's mistakes `E_INVALID_ARG` with their reasons; no identity refused before anything.
#[test]
fn check_record_envelope() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\ninputs = [\"src/**\"]\n",
    );
    grant_checks(lab.path(), AGENT);
    let line = |extra: &[&str]| {
        let mut line = vec![
            "check",
            "record",
            "main",
            "unit",
            "--summary",
            "12 tests passed",
        ];
        // A stated completion time: without one a repeat is a replay only within the second.
        if !extra.contains(&"--completed-at") {
            line.extend(["--completed-at", "1700000000"]);
        }
        if !extra.contains(&"--state") {
            line.extend(["--state", "passed"]);
        }
        line.extend(extra);
        lab.so(&line)
    };

    // 1. The envelope of a new record, then the same record replayed.
    let out = line(&[]);
    assert_eq!(out.envelope()["op"], "check_record", "{out}");
    let result = out.ok();
    assert_eq!(result["check"], "unit");
    assert_eq!(result["state"], "passed");
    assert_eq!(result["stage"], "before-land");
    assert_eq!(result["replayed"], false);
    assert_eq!(result["counted"], true);
    for field in ["record", "key", "tree"] {
        assert_eq!(result[field].as_str().map(str::len), Some(64), "{field}");
    }
    let again = line(&[]).ok();
    assert_eq!(again["replayed"], true);
    assert_eq!(again["record"], result["record"]);

    // 2. A report file, and the tree named by its id.
    let report = lab.beside("report.json");
    let body = json!({"version": 1, "findings": [], "findings_total": 0,
                      "counts": {"error": 0, "warning": 0, "note": 0}});
    fs::write(&report, body.to_string()).unwrap();
    let tree = result["tree"].as_str().unwrap().to_owned();
    let path = report.to_str().unwrap();
    let reported = lab.so(&[
        "check",
        "record",
        "--tree",
        &tree,
        "unit",
        "--state",
        "failed",
        "--summary",
        "1 failed",
        "--report",
        path,
    ]);
    let reported = reported.ok();
    assert_eq!(reported["key"], result["key"]);
    assert_eq!(reported["replayed"], false);

    // 3. The caller's mistakes.
    let refused = |extra: &[&str], reason: &str| {
        let err = line(extra).err("E_INVALID_ARG", 2);
        assert_eq!(err["details"]["reason"], reason, "{err}");
        err
    };
    refused(&["--state", "green"], "state");
    refused(&["--stage", "manual"], "stage");
    refused(&["--completed-at", "99999999999"], "completed_at");
    let zero = "0".repeat(64);
    let mismatch = refused(&["--expect-key", &zero], "key_mismatch");
    assert_eq!(mismatch["details"]["key"], result["key"]);
    fs::write(&report, r#"{"version":1,"later":true}"#).unwrap();
    refused(&["--report", path], "report");
    let ghost = [
        "check",
        "record",
        "main",
        "ghost",
        "--state",
        "passed",
        "--summary",
        "s",
    ];
    let ghost = lab.so(&ghost).err("E_INVALID_ARG", 2);
    assert_eq!(ghost["details"]["reason"], "no_such_check");

    // 4. No identity: refused before the store is read.
    let anonymous = [
        "--repo",
        lab.path(),
        "check",
        "record",
        "main",
        "unit",
        "--state",
        "passed",
        "--summary",
        "s",
    ];
    run_in(lab.store.tmp(), &[], &anonymous, None).err("E_IDENTITY_REQUIRED", 5);
}

/// `check record` in a store with no access file, or by an identity its grants do not cover for
/// that check, is refused before anything is written: `E_AUTH` `no_access_file`, then
/// `E_POLICY_DENIED` `not_granted`, each with exit 5; the journal is as it was and the store's
/// features do not list `check`.
#[test]
fn check_record_is_refused_without_a_grant_writing_nothing() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\n[check.docs]\nargv = [\"true\"]\n",
    );
    let layout = layout_of(camino::Utf8PathBuf::from(lab.path()));
    let journal = || fs::read(layout.journal_log()).unwrap();
    let before = journal();
    let nothing_written = || {
        assert!(journal() == before, "the journal is unchanged");
        let features = fs::read_to_string(layout.features_file()).unwrap_or_default();
        assert!(
            !features.lines().any(|line| line == "check"),
            "{features:?}"
        );
    };
    let line = |check: &str| {
        lab.so(&[
            "check",
            "record",
            "main",
            check,
            "--state",
            "passed",
            "--summary",
            "ok",
        ])
    };

    // 1. No access file.
    let refused = line("unit").err("E_AUTH", 5);
    assert_eq!(refused["details"]["reason"], "no_access_file", "{refused}");
    nothing_written();

    // 2. A file that grants the lab's agent `unit` only.
    fs::write(
        Path::new(lab.path()).join("access.toml"),
        format!("version = 1\n[[grant]]\nwho = [{AGENT:?}]\ncheck = [\"unit\"]\n"),
    )
    .unwrap();
    let refused = line("docs").err("E_POLICY_DENIED", 5);
    assert_eq!(refused["details"]["reason"], "not_granted", "{refused}");
    assert_eq!(refused["details"]["check"], "docs", "{refused}");
    assert_eq!(refused["details"]["action"], "check", "{refused}");
    nothing_written();

    // 3. The granted check is recorded, and counts.
    assert_eq!(line("unit").ok()["counted"], true);
}

/// No identity: `check record` is refused before the store is touched. In a store with no record
/// yet, the journal is as it was and the store's features do not list `check`.
#[test]
fn check_record_without_identity_writes_nothing() {
    let lab = Lab::new();
    lab.publish(
        ".swarmops/checks.toml",
        "version = 1\n[check.unit]\nargv = [\"true\"]\ninputs = [\"src/**\"]\n",
    );
    let layout = layout_of(camino::Utf8PathBuf::from(lab.path()));
    let journal = || fs::read(layout.journal_log()).unwrap();
    let before = journal();
    let anonymous = [
        "--repo",
        lab.path(),
        "check",
        "record",
        "main",
        "unit",
        "--state",
        "passed",
        "--summary",
        "s",
    ];
    run_in(lab.store.tmp(), &[], &anonymous, None).err("E_IDENTITY_REQUIRED", 5);
    assert!(journal() == before, "the journal is unchanged");
    let features = fs::read_to_string(layout.features_file()).unwrap_or_default();
    assert!(
        !features.lines().any(|line| line == "check"),
        "{features:?}"
    );
}
