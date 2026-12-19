//! `check lint`: the four faults and their order, the same answer from a store and a directory, the
//! error that carries the whole answer, and the bound on the faults returned.

use std::path::PathBuf;

use serde_json::{Value, json};
use swarmops_api::{
    ChangeInput, ChangeOp, CheckLintKind, CheckLintReq, CheckLintResp, CommitReq, ContentInput,
    Identity, ModeInput, StoreOps,
};
use swarmops_store::utf8_path;

use super::*;
use crate::LocalOps;
use crate::check::file::LINT_HINT;

/// Five checks: `api` runs in a directory the tree lacks; `build` is clean; `docs` needs a check
/// that is not there (`biuld`), one of the stage (`build`) and one that is not (`slow`), and
/// reads a path that matches nothing (`web/**`) beside one that matches; `site` is clean;
/// `slow` is of `manual` alone; `wide` is of two stages and needs `slow`, which is of one only.
const FILE: &str = r#"version = 1
[check.api]
argv = ["x"]
dir = "srv"
[check.build]
argv = ["x"]
[check.docs]
argv = ["x"]
inputs = ["docs/**", "web/**"]
needs = ["biuld", "build", "slow"]
[check.site]
argv = ["x"]
dir = "site"
inputs = ["site/*", "docs"]
[check.slow]
argv = ["x"]
stages = ["manual"]
[check.wide]
argv = ["x"]
stages = ["before-land", "manual"]
needs = ["slow"]
"#;

/// The files the tree holds: `docs/a.md` and `site/index.html`, and a `web` that is a link where
/// the host can make one.
const TREE: [(&str, &str); 3] = [
    ("README", "hi\n"),
    ("docs/a.md", "a\n"),
    ("site/index.html", "<p>\n"),
];

/// A store whose main holds `.swarmops/checks.toml` as `file` and `TREE`.
fn store_with(file: &str) -> (tempfile::TempDir, LocalOps) {
    let dir = tempfile::tempdir().unwrap();
    let root = utf8_path::from_path_buf(dir.path().join("store")).unwrap();
    let (ops, _) = LocalOps::init(&root, "test").unwrap();
    let who = Identity::parse("agent/test").unwrap();
    let changes: Vec<ChangeInput> = (TREE.iter())
        .chain([(".swarmops/checks.toml", file)].iter())
        .map(|(path, content)| {
            let mut change = ChangeInput::new((*path).to_owned(), ChangeOp::Put);
            change.content = Some(ContentInput::Inline((*content).to_owned()));
            change.mode = Some(ModeInput::File);
            change
        })
        .collect();
    let mut req = CommitReq::new(changes, "root".to_owned());
    req.advance = Some("main".to_owned());
    ops.commit(&who, req).unwrap();
    (dir, ops)
}

/// The same files in a directory, which the test keeps as long as it holds the guard.
fn dir_with(file: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = utf8_path::from_path_buf(dir.path().join("tree")).unwrap();
    for (path, content) in TREE.iter().chain([(".swarmops/checks.toml", file)].iter()) {
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, *content).unwrap();
    }
    (dir, root)
}

/// The answer an `E_CHECK_FILE` of `reason` `lint` carries in `details.lint`.
fn lint_of(error: &OpError) -> CheckLintResp {
    assert_eq!(error.code, "E_CHECK_FILE", "{error:?}");
    assert_eq!(error.details["reason"], "lint", "{error:?}");
    serde_json::from_value(error.details["lint"].clone()).unwrap()
}

/// `(check, kind, key, value, line)` of each fault.
fn shown(resp: &CheckLintResp) -> Vec<(&str, CheckLintKind, &str, &str, Option<u64>)> {
    (resp.faults.iter())
        .map(|f| {
            (
                f.check.as_str(),
                f.kind,
                f.key.as_str(),
                f.value.as_str(),
                f.line,
            )
        })
        .collect()
}

/// Each of the four kinds, by check name, then by kind in the order `need_undefined`,
/// `need_off_stage`, `input_matches_nothing`, `dir_missing`, then by value; each with its key
/// and the line of its check's table. A pattern that names a directory exactly matches nothing.
#[test]
fn lint_names_each_fault_in_order() {
    use CheckLintKind::{DirMissing, InputMatchesNothing, NeedOffStage, NeedUndefined};
    let (_dir, ops) = store_with(FILE);
    let error = lint(&ops, CheckLintReq::default()).unwrap_err();
    let resp = lint_of(&error);
    assert_eq!(resp.checks, 6);
    assert_eq!(
        shown(&resp),
        [
            ("api", DirMissing, "check.api.dir", "srv", Some(2)),
            ("docs", NeedUndefined, "check.docs.needs", "biuld", Some(7)),
            ("docs", NeedOffStage, "check.docs.needs", "slow", Some(7)),
            (
                "docs",
                InputMatchesNothing,
                "check.docs.inputs",
                "web/**",
                Some(7)
            ),
            (
                "site",
                InputMatchesNothing,
                "check.site.inputs",
                "docs",
                Some(11)
            ),
            ("wide", NeedOffStage, "check.wide.needs", "slow", Some(18)),
        ]
    );
    assert_eq!(resp.faults_omitted, 0);

    // The order inside a check is the kind's before the value's, whatever the file's order.
    let text = "version = 1\n[check.a]\nargv = [\"x\"]\ndir = \"gone\"\ninputs = [\"y/*\", \"x/*\"]\n\
                needs = [\"z\", \"b\"]\n[check.z]\nargv = [\"x\"]\nstages = [\"manual\"]\n";
    let (_dir, ops) = store_with(text);
    let resp = lint_of(&lint(&ops, CheckLintReq::default()).unwrap_err());
    let order: Vec<(CheckLintKind, &str)> = resp
        .faults
        .iter()
        .map(|f| (f.kind, f.value.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (NeedUndefined, "b"),
            (NeedOffStage, "z"),
            (InputMatchesNothing, "x/*"),
            (InputMatchesNothing, "y/*"),
            (DirMissing, "gone"),
        ]
    );
}

/// A file whose needs, patterns and directories all work lints clean: the answer holds no fault
/// and says how many checks, the file, its version and the tree.
#[test]
fn a_clean_file_lints_clean() {
    let text = "version = 1\n[check.build]\nargv = [\"x\"]\ninputs = [\"docs/**\", \"README\"]\n\
                [check.docs]\nargv = [\"x\"]\ndir = \"docs\"\nneeds = [\"build\"]\n\
                [check.site]\nargv = [\"x\"]\ndir = \"site\"\ninputs = [\"site/*\"]\n";
    let (_dir, ops) = store_with(text);
    let resp = lint(&ops, CheckLintReq::default()).unwrap();
    assert_eq!(
        (
            resp.vouched,
            resp.checks,
            resp.file.as_deref(),
            resp.version
        ),
        (false, 3, Some(".swarmops/checks.toml"), Some(1))
    );
    assert!(
        resp.faults.is_empty() && resp.faults_omitted == 0,
        "{resp:?}"
    );
    assert_eq!(resp.tree.as_ref().map(String::len), Some(64));
    let written = serde_json::to_value(&resp).unwrap();
    assert_eq!(written["faults"], json!([]));
    assert!(written.get("faults_omitted").is_none(), "{written}");

    // The directory form of the same files: the same, vouched for, with no tree.
    let (_keep, root) = dir_with(text);
    let again = lint_dir(&root).unwrap();
    assert_eq!((again.vouched, again.checks, again.tree), (true, 3, None));
    assert_eq!(again.faults, []);
}

/// The store and a directory of the same files lint alike: the same faults in the same order,
/// the directory's `vouched` and with no tree; a directory that is none is `E_INVALID_ARG`.
#[test]
fn the_store_and_a_directory_lint_alike() {
    let (_dir, ops) = store_with(FILE);
    let (_keep, root) = dir_with(FILE);
    let stored = lint(&ops, CheckLintReq::default()).unwrap_err();
    let hosted = lint_dir(&root).unwrap_err();
    let (stored, hosted) = (lint_of(&stored), lint_of(&hosted));
    assert_eq!(stored.faults, hosted.faults);
    assert_eq!((stored.checks, hosted.checks), (6, 6));
    assert_eq!((stored.vouched, hosted.vouched), (false, true));
    assert!(stored.tree.is_some() && hosted.tree.is_none());

    // A file that does not read is refused as `check list` refuses it, in both forms; so is
    // a cycle.
    for text in [
        "version = 2\n",
        "version = 1\n[check.a]\nargv = [\"x\"]\nneeds = [\"a\"]\n",
    ] {
        let (_dir, ops) = store_with(text);
        let error = lint(&ops, CheckLintReq::default()).unwrap_err();
        assert_eq!(error.code, "E_CHECK_FILE");
        assert_ne!(error.details["reason"], "lint", "{error:?}");
    }
    let missing = lint_dir(&root.join("nowhere")).unwrap_err();
    assert_eq!(missing.code, "E_INVALID_ARG");
    assert_eq!(missing.details["reason"], "dir");

    // A directory that holds a link where the pattern's directory is does not follow it.
    let linked = root.join("web");
    if std::os::unix::fs::symlink("docs", &linked).is_ok() {
        let text = "version = 1\n[check.a]\nargv = [\"x\"]\ninputs = [\"web/*\"]\ndir = \"web\"\n";
        std::fs::write(root.join(".swarmops/checks.toml"), text).unwrap();
        let faults = lint_of(&lint_dir(&root).unwrap_err()).faults;
        let found: Vec<(CheckLintKind, &str)> =
            faults.iter().map(|f| (f.kind, f.value.as_str())).collect();
        assert_eq!(
            found,
            [
                (CheckLintKind::InputMatchesNothing, "web/*"),
                (CheckLintKind::DirMissing, "web")
            ]
        );
    }
}

/// A fault is `E_CHECK_FILE`, `reason` `lint`, with the first fault's line and key, the whole
/// answer in `details.lint`, the lint hint, and a message that counts the faults and names the
/// first three.
#[test]
fn a_fault_fails_with_the_whole_result() {
    let (_dir, ops) = store_with(FILE);
    let error = lint(&ops, CheckLintReq::default()).unwrap_err();
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has 6 definitions that cannot work: check.api.dir \"srv\" is no \
         directory; check.docs.needs names no check \"biuld\"; check.docs.needs \"slow\" is not \
         of every stage of docs; and 3 more (line 2)"
    );
    assert_eq!(error.hint.as_deref(), Some(LINT_HINT));
    assert_eq!((error.exit, error.retryable), (1, false));
    let mut details = error.details.clone();
    let whole = details.remove("lint").unwrap();
    assert_eq!(
        Value::Object(details),
        json!({"file": ".swarmops/checks.toml", "reason": "lint", "vouched": false,
               "line": 2, "key": "check.api.dir"})
    );
    assert_eq!(whole["faults"].as_array().map(Vec::len), Some(6));
    assert_eq!(whole["checks"], 6);
    assert_eq!(whole["faults"][0]["kind"], "dir_missing");
    assert_eq!(whole["faults"][0]["line"], 2);

    // One fault is counted as one definition.
    let text = "version = 1\n[check.a]\nargv = [\"x\"]\nneeds = [\"b\"]\n";
    let (_dir, ops) = store_with(text);
    let one = lint(&ops, CheckLintReq::default()).unwrap_err();
    assert_eq!(
        one.message,
        ".swarmops/checks.toml has 1 definition that cannot work: check.a.needs names no \
         check \"b\" (line 2)"
    );
}

/// The 1,001st fault is counted, not returned: 1,000 are, in order, and `faults_omitted` is 1;
/// the message counts all of them.
#[test]
fn the_1001st_fault_is_counted_not_returned() {
    let mut text = String::from("version = 1\n");
    for i in 0..999 {
        let _ = write!(text, "[check.c{i:03}]\nargv = [\"x\"]\ndir = \"d{i}\"\n");
    }
    text.push_str("[check.z]\nargv = [\"x\"]\ndir = \"gone\"\nneeds = [\"ghost\"]\n");
    let (_dir, ops) = store_with(&text);
    let error = lint(&ops, CheckLintReq::default()).unwrap_err();
    let resp = lint_of(&error);
    assert_eq!(resp.faults.len(), MAX_LINT_FAULTS);
    assert_eq!(resp.faults_omitted, 1);
    assert_eq!(resp.checks, 1_000);
    let last = resp.faults.last().unwrap();
    assert_eq!(
        (last.check.as_str(), last.kind),
        ("z", CheckLintKind::NeedUndefined)
    );
    assert!(
        error
            .message
            .contains("has 1001 definitions that cannot work"),
        "{}",
        error.message
    );
    assert!(
        error.message.ends_with("; and 998 more (line 2)"),
        "{}",
        error.message
    );
    assert_eq!(error.details["lint"]["faults_omitted"], 1);
}

/// The one check `default` of `.swarmops/workspaces.json` has no need, no pattern and runs at the
/// root: it lints clean; so does a tree with no check file.
#[test]
fn the_legacy_check_lints_clean() {
    let dir = tempfile::tempdir().unwrap();
    let root = utf8_path::from_path_buf(dir.path().join("tree")).unwrap();
    std::fs::create_dir_all(root.join(".swarmops")).unwrap();
    std::fs::write(
        root.join(".swarmops/workspaces.json"),
        r#"{"check": {"argv": ["make"]}}"#,
    )
    .unwrap();
    let resp = lint_dir(&root).unwrap();
    assert_eq!(
        (resp.checks, resp.file.as_deref(), resp.version),
        (1, Some(".swarmops/workspaces.json"), None)
    );
    assert_eq!(resp.faults, []);

    std::fs::remove_file(root.join(".swarmops/workspaces.json")).unwrap();
    let none = lint_dir(&root).unwrap();
    assert_eq!((none.checks, none.file), (0, None));
}
