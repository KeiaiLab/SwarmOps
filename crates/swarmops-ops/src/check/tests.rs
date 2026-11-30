//! The check file's reader, its digest, and `check list` in both forms.

use std::fmt::Write as _;

use camino::Utf8PathBuf;
use proptest::prelude::*;
use serde_json::{Value, json};
use swarmops_api::{
    ChangeInput, ChangeOp, CheckGroupScope, CheckListReq, CheckReportFormat, CheckStage, CommitReq,
    ContentInput, ErrorCode, Identity, ModeInput, OpError, StoreOps,
};

use super::*;
use crate::LocalOps;

/// The fixture: three checks, every key, a default written out.
const FIXTURE: &str = include_str!("../../../swarmops-cli/tests/fixtures/check/checks.toml");

/// The fixture with a key no version 1 takes, `stage`, on line 11.
const REFUSED: &str = include_str!("../../../swarmops-cli/tests/fixtures/check/refused.toml");

/// A check file whose one check names a stage no build knows, `nightly`, on line 8.
const REFUSED_STAGE: &str =
    include_str!("../../../swarmops-cli/tests/fixtures/check/refused-stage.toml");

/// A check file whose one check declares a report of a format no build reads, `xunit`, on
/// line 8.
const REFUSED_REPORTS: &str =
    include_str!("../../../swarmops-cli/tests/fixtures/check/refused-reports.toml");

/// The checks of `text`, or the test fails.
#[track_caller]
fn checks(text: &str) -> Vec<Check> {
    match parse(text.as_bytes()) {
        Ok(file) => file.checks,
        Err(refusal) => panic!("{text:?}: {refusal:?}"),
    }
}

/// The refusal of `bytes`, or the test fails.
#[track_caller]
fn refused(bytes: &[u8]) -> Refusal {
    match parse(bytes) {
        Ok(file) => panic!("{:?} read: {file:?}", String::from_utf8_lossy(bytes)),
        Err(refusal) => refusal,
    }
}

/// `text` is refused for `reason`, at `line`, naming `key`.
#[track_caller]
fn refuses(text: &str, reason: Reason, line: Option<u64>, key: Option<&str>) {
    let refusal = refused(text.as_bytes());
    assert_eq!(
        (refusal.reason, refusal.line, refusal.key.as_deref()),
        (reason, line, key),
        "{text:?}: {refusal:?}"
    );
}

/// `version = 1` and one check `name` whose table holds `body`.
fn one(name: &str, body: &str) -> String {
    format!("version = 1\n[check.{name}]\n{body}\n")
}

/// A check of `argv`, `dir` and `timeout_s`, named `name`.
fn check(name: &str, argv: &[&str], dir: &str, timeout_s: u64) -> Check {
    Check {
        name: name.to_owned(),
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        dir: dir.to_owned(),
        timeout_s,
        stages: vec![CheckStage::BeforeLand],
        reports: Vec::new(),
        inputs: Vec::new(),
        needs: Vec::new(),
        always: false,
        group: None,
        max_age_s: None,
        line: None,
    }
}

/// `max_age_s` (M32-9) is a whole number of seconds from 1 to 31,536,000 and is read as written;
/// outside the definition: the digest of a check that sets it is the digest of one that does not
/// (so the pinned digests stay), and `check list` shows it. Any other value is `value` at its
/// line, naming `check.<name>.max_age_s`.
#[test]
fn max_age_parses_bounds_and_changes_no_digest() {
    let file = |line: &str| format!("version = 1\n[check.a]\nargv = [\"x\"]\n{line}\n");
    let read = |line: &str| checks(&file(line)).remove(0);

    // 1. Read as written, with the bounds in.
    assert_eq!(read("").max_age_s, None);
    assert_eq!(read("max_age_s = 1").max_age_s, Some(1));
    assert_eq!(read("max_age_s = 3_600").max_age_s, Some(3_600));
    assert_eq!(
        read("max_age_s = 31_536_000").max_age_s,
        Some(MAX_CHECK_MAX_AGE_S)
    );
    assert_eq!(MAX_CHECK_MAX_AGE_S, 31_536_000);

    // 2. No digest moves: the same as the check without it, and as the check built by hand.
    let none = read("").definition_digest();
    assert_eq!(read("max_age_s = 60").definition_digest(), none);
    assert_eq!(none, check("a", &["x"], ".", 900).definition_digest());

    // 3. `check list` shows it, and omits it when there is none.
    assert_eq!(read("max_age_s = 60").out().max_age_s, Some(60));
    assert_eq!(read("").out().max_age_s, None);
    let shown = serde_json::to_value(read("").out()).unwrap();
    assert!(shown.get("max_age_s").is_none(), "{shown}");

    // 4. Out of range or not a whole number: `value`, at the line of the key.
    for bad in ["0", "31_536_001", "-5", "1.5", "\"60\"", "true", "[60]"] {
        refuses(
            &file(&format!("max_age_s = {bad}")),
            Reason::Value,
            Some(4),
            Some("check.a.max_age_s"),
        );
    }
}

#[test]
fn a_version_alone_lists_nothing() {
    assert_eq!(checks("version = 1\n"), []);
    assert_eq!(checks("version = 1\n[check]\n"), []);
    assert_eq!(checks("# comments only\nversion = 1 # one\n"), []);
}

/// The fixture reads as three checks sorted by name, the defaults filled in, each with the line
/// of its table.
#[test]
fn the_fixture_reads_sorted_with_its_lines() {
    let read = parse(FIXTURE.as_bytes()).unwrap();
    assert_eq!(read.version, 1);
    let shown: Vec<(&str, &str, u64, Option<u64>)> = (read.checks.iter())
        .map(|c| (c.name.as_str(), c.dir.as_str(), c.timeout_s, c.line))
        .collect();
    assert_eq!(
        shown,
        [
            ("docs", ".", 900, Some(13)),
            ("lint", "crates/app", 600, Some(8)),
            ("unit", ".", 900, Some(4)),
        ]
    );
    assert_eq!(read.checks[2].argv, ["cargo", "test", "--locked"]);
    let stages: Vec<&[CheckStage]> = read.checks.iter().map(|c| c.stages.as_slice()).collect();
    assert_eq!(
        stages,
        [
            &[CheckStage::BeforeLand, CheckStage::AfterLand][..],
            &[CheckStage::BeforeLand],
            &[CheckStage::BeforeLand],
        ]
    );
}

// Stages (M30-6).

/// A check without `stages` is `before-land`; one may name several, and any order of the six
/// reads as their own order.
#[test]
fn stages_default_to_before_land_and_read_in_their_own_order() {
    assert_eq!(
        checks(&one("a", "argv = [\"x\"]"))[0].stages,
        [CheckStage::BeforeLand]
    );
    let two = one("a", "argv = [\"x\"]\nstages = [\"manual\", \"after-land\"]");
    assert_eq!(
        checks(&two)[0].stages,
        [CheckStage::AfterLand, CheckStage::Manual]
    );
    let all = "stages = [\"deploy\", \"manual\", \"release\", \"scheduled\", \"after-land\", \
               \"before-land\"]";
    assert_eq!(
        checks(&one("a", &format!("argv = [\"x\"]\n{all}")))[0].stages,
        CheckStage::ALL
    );
    let legacy = parse_legacy(br#"{"check": {"argv": ["make"]}}"#)
        .unwrap()
        .unwrap();
    assert_eq!(legacy.stages, [CheckStage::BeforeLand]);
    assert_eq!(legacy.out().stages, [CheckStage::BeforeLand]);
}

/// Each fault of `stages` is `value`, naming the key and the line of what is at fault: the
/// value, the item, or the second of a stage given twice.
#[test]
fn stages_refuse_each_fault_at_its_line() {
    let key = Some("check.a.stages");
    let at = |body: &str| one("a", &format!("argv = [\"x\"]\n{body}"));
    refuses(&at("stages = \"manual\""), Reason::Value, Some(4), key);
    refuses(&at("stages = []"), Reason::Value, Some(4), key);
    refuses(
        &at("stages = [\n  \"manual\",\n  1,\n]"),
        Reason::Value,
        Some(6),
        key,
    );
    refuses(
        &at("stages = [\n  \"manual\",\n  \"nightly\",\n]"),
        Reason::Value,
        Some(6),
        key,
    );
    refuses(
        &at("stages = [\n  \"manual\",\n  \"manual\",\n]"),
        Reason::Value,
        Some(6),
        key,
    );

    // The unknown stage is named, quoted and cut, and the six are listed.
    let error = refused(REFUSED_STAGE.as_bytes()).into_error(false);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.unit.stages holds \"nightly\", not a stage: one of \
         before-land, after-land, scheduled, release, manual, deploy (line 8)"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "value", "vouched": false,
               "line": 8, "key": "check.unit.stages"})
    );
    let long = "n".repeat(500);
    let refusal = refused(at(&format!("stages = [\"{long}\"]")).as_bytes());
    assert!(refusal.what.len() < 200, "{refusal:?}");
    assert!(refusal.what.contains('…'), "{refusal:?}");
}

/// Stages are not part of the definition: the digest of a check is the same with no `stages`,
/// the default written out, or other stages.
#[test]
fn stages_leave_the_definition_digest_alone() {
    let digest = |stages: &str| {
        checks(&one("a", &format!("argv = [\"make\"]\n{stages}")))[0].definition_digest()
    };
    let none = digest("");
    assert_eq!(none, check("a", &["make"], ".", 900).definition_digest());
    assert_eq!(digest("stages = [\"before-land\"]"), none);
    assert_eq!(digest("stages = [\"manual\", \"deploy\"]"), none);
}

/// `check list` with a stage lists the checks of it, still sorted by name, and echoes it; the
/// same in both forms.
#[test]
fn both_forms_list_one_stage() {
    // 1. The store form.
    let (_dir, ops) = store_with(&[(CHECK_FILE, FIXTURE, ModeInput::File)]);
    let mut req = CheckListReq::default();
    req.stage = Some(CheckStage::AfterLand);
    let after = list(&ops, req).unwrap();
    let names: Vec<&str> = after.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        (names, after.stage),
        (vec!["docs"], Some(CheckStage::AfterLand))
    );
    let mut req = CheckListReq::default();
    req.stage = Some(CheckStage::BeforeLand);
    let before = list(&ops, req).unwrap();
    let names: Vec<&str> = before.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["docs", "lint", "unit"]);
    let mut req = CheckListReq::default();
    req.stage = Some(CheckStage::Deploy);
    assert_eq!(list(&ops, req).unwrap().checks, []);
    assert_eq!(list(&ops, CheckListReq::default()).unwrap().stage, None);

    // 2. The directory form.
    let (_tmp, root) = dir_with(&[(CHECK_FILE, FIXTURE.as_bytes())]);
    let dir_after = list_dir(&root, Some(CheckStage::AfterLand)).unwrap();
    assert_eq!(dir_after.checks, after.checks);
    assert_eq!(dir_after.stage, Some(CheckStage::AfterLand));
}

/// Any table syntax is the same document: dotted keys and inline tables, a check's line the line
/// of its key then.
#[test]
fn every_table_syntax_reads_alike() {
    let dotted = "version = 1\ncheck.a.argv = [\"x\"]\n\ncheck.b = { argv = [\"y\"] }\n";
    let read = checks(dotted);
    assert_eq!(read.len(), 2);
    assert_eq!((read[0].line, read[1].line), (Some(2), Some(4)));
    let headed = "version = 1\n[check]\na = { argv = [\"x\"] }\n[check.b]\nargv = [\"y\"]\n";
    let other = checks(headed);
    assert_eq!(
        other
            .iter()
            .map(Check::definition_digest)
            .collect::<Vec<_>>(),
        read.iter()
            .map(Check::definition_digest)
            .collect::<Vec<_>>()
    );
}

/// The file is TOML 1.1, as the locked `toml` crate reads it: the escapes `\e` and `\xHH`, and an
/// inline table over several lines with a trailing comma, read. A change of the crate that reads
/// another TOML shows here.
#[test]
fn the_file_is_toml_1_1() {
    let text = "version = 1\ncheck = {\n  a = { argv = [\"x\\e[1m\", \"\\xff\"] },\n}\n";
    let read = checks(text);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].argv, ["x\u{1b}[1m", "\u{ff}"]);
    assert_eq!(read[0].line, Some(3));
}

/// Moving a table changes nothing but the lines.
#[test]
fn file_order_does_not_matter() {
    let first = "version = 1\n[check.b]\nargv = [\"b\"]\n[check.a]\nargv = [\"a\"]\n";
    let second = "version = 1\n\n[check.a]\nargv = [\"a\"]\n\n[check.b]\nargv = [\"b\"]\n";
    let unlined = |text: &str| {
        let mut read = checks(text);
        for check in &mut read {
            check.line = None;
        }
        read
    };
    assert_eq!(unlined(first), unlined(second));
    let names: Vec<String> = checks(first).into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["a", "b"]);
}

/// The refused fixture: `stage` is no key of version 1, at its line.
#[test]
fn the_refused_fixture_names_its_key_and_line() {
    refuses(
        REFUSED,
        Reason::UnknownKey,
        Some(11),
        Some("check.lint.stage"),
    );
    let error = refused(REFUSED.as_bytes()).into_error(true);
    assert_eq!(error.code, "E_CHECK_FILE");
    assert_eq!((error.exit, error.retryable), (1, false));
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has an unknown key check.lint.stage (line 11)"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "unknown_key", "vouched": true,
               "line": 11, "key": "check.lint.stage"})
    );
    assert!(error.hint.unwrap().contains("a newer swarmops may read"));
}

/// The words the later units of M30 add to a check, and keys at the top, are refused as
/// unknown, so that a build that does not read them never lists a file without them.
#[test]
fn a_key_version_1_does_not_take_is_refused() {
    for key in ["stage", "variants", "labels", "parameters"] {
        let text = one("a", &format!("argv = [\"x\"]\n{key} = []"));
        let path = format!("check.a.{key}");
        refuses(&text, Reason::UnknownKey, Some(4), Some(&path));
    }
    refuses(
        "version = 1\ninclude = [\"other.toml\"]\n",
        Reason::UnknownKey,
        Some(2),
        Some("include"),
    );
    refuses(
        "version = 1\n[check.a.variants]\nos = []\n",
        Reason::UnknownKey,
        Some(2),
        Some("check.a.variants"),
    );
    refuses(
        "version = 1\n\"a.b\" = 1\n",
        Reason::UnknownKey,
        Some(2),
        Some("\"a.b\""),
    );
}

#[test]
fn the_version_is_the_integer_1() {
    refuses("[check.a]\nargv = [\"x\"]\n", Reason::Version, None, None);
    for (text, line) in [
        ("version = 2\n", 1),
        ("\nversion = \"1\"\n", 2),
        ("version = 1.0\n", 1),
        ("version = true\n", 1),
        ("version = -1\n", 1),
    ] {
        refuses(text, Reason::Version, Some(line), Some("version"));
    }
    // The version first: a version 2 file's new keys are not this build's to judge.
    refuses(
        "version = 2\nnew = 1\n",
        Reason::Version,
        Some(1),
        Some("version"),
    );
    assert_eq!(checks("version = 0x1\n"), []);
}

#[test]
fn a_check_name_keeps_its_grammar() {
    let long = "a".repeat(65);
    for name in [
        "Build",
        "\"-x\"",
        "\"a b\"",
        "\"\"",
        "\"_x\"",
        "\"a.b\"",
        long.as_str(),
    ] {
        let text = one(name, "argv = [\"x\"]");
        let refusal = refused(text.as_bytes());
        assert_eq!(
            (refusal.reason, refusal.line),
            (Reason::Name, Some(2)),
            "{name}"
        );
    }
    let longest = "a".repeat(64);
    for name in ["a", "0", "a-b_c", "9-lives", longest.as_str()] {
        assert_eq!(checks(&one(name, "argv = [\"x\"]")).len(), 1, "{name}");
    }
    refuses(
        "version = 1\n[check]\nx = 1\n",
        Reason::Value,
        Some(3),
        Some("check.x"),
    );
    refuses(
        "version = 1\ncheck = 1\n",
        Reason::Value,
        Some(2),
        Some("check"),
    );
    refuses(
        "version = 1\n[[check]]\nargv = [\"x\"]\n",
        Reason::Value,
        Some(2),
        Some("check"),
    );
}

#[test]
fn argv_is_one_to_1024_strings() {
    let argv = |body: &str, line: u64| {
        refuses(
            &one("a", body),
            Reason::Value,
            Some(line),
            Some("check.a.argv"),
        );
    };
    argv("argv = []", 3);
    argv("argv = \"make\"", 3);
    argv("argv = [1]", 3);
    argv("argv = [\"make\",\n  2]", 4);
    argv("argv = [\"a\\u0000\"]", 3);
    argv("argv = [\"\"]", 3);
    let many = vec!["\"x\""; MAX_ARGV_ITEMS + 1].join(", ");
    argv(&format!("argv = [{many}]"), 3);
    let fits = vec!["\"x\""; MAX_ARGV_ITEMS].join(", ");
    assert_eq!(
        checks(&one("a", &format!("argv = [{fits}]")))[0].argv.len(),
        1024
    );
    let half = usize::try_from(MAX_ARGV_BYTES / 2).unwrap();
    let big = format!(
        "argv = [\"{}\", \"{}\"]",
        "x".repeat(half),
        "y".repeat(half + 1)
    );
    argv(&big, 3);
    let exact = format!(
        "argv = [\"{}\", \"{}\"]",
        "x".repeat(half),
        "y".repeat(half)
    );
    assert_eq!(checks(&one("a", &exact)).len(), 1);
    refuses(
        &one("a", "dir = \"src\""),
        Reason::Value,
        Some(2),
        Some("check.a.argv"),
    );
    // An empty argument after the program is an argument.
    assert_eq!(
        checks(&one("a", "argv = [\"echo\", \"\"]"))[0].argv,
        ["echo", ""]
    );
}

#[test]
fn dir_is_the_root_or_a_repository_path() {
    for dir in ["/abs", "a/../b", "a/", "", "a//b", "./a", "..", "a\\u0000"] {
        let body = format!("argv = [\"x\"]\ndir = \"{dir}\"");
        refuses(
            &one("a", &body),
            Reason::Value,
            Some(4),
            Some("check.a.dir"),
        );
    }
    refuses(
        &one("a", "argv = [\"x\"]\ndir = 1"),
        Reason::Value,
        Some(4),
        Some("check.a.dir"),
    );
    for (dir, read) in [(".", "."), ("a", "a"), ("crates/app", "crates/app")] {
        let body = format!("argv = [\"x\"]\ndir = \"{dir}\"");
        assert_eq!(checks(&one("a", &body))[0].dir, read, "{dir}");
    }
}

#[test]
fn timeout_is_1_to_86400_seconds() {
    for value in [
        "0",
        "86401",
        "-1",
        "1.5",
        "\"10\"",
        "true",
        "99999999999999999999",
    ] {
        let body = format!("argv = [\"x\"]\ntimeout_s = {value}");
        refuses(
            &one("a", &body),
            Reason::Value,
            Some(4),
            Some("check.a.timeout_s"),
        );
    }
    for (value, seconds) in [("1", 1), ("86400", 86_400), ("0x10", 16), ("1_000", 1_000)] {
        let body = format!("argv = [\"x\"]\ntimeout_s = {value}");
        assert_eq!(checks(&one("a", &body))[0].timeout_s, seconds, "{value}");
    }
}

#[test]
fn at_most_1000_checks() {
    let file = |count: usize| {
        let mut text = String::from("version = 1\n");
        for i in 0..count {
            let _ = write!(text, "[check.c{i:04}]\nargv = [\"x\"]\n");
        }
        text
    };
    assert_eq!(checks(&file(MAX_CHECKS)).len(), MAX_CHECKS);
    refuses(
        &file(MAX_CHECKS + 1),
        Reason::TooMany,
        Some(2002),
        Some("check.c1000"),
    );
}

#[test]
fn a_file_over_1_mib_is_too_large() {
    let limit = usize::try_from(MAX_CHECK_FILE_BYTES).unwrap();
    let mut fits = String::from("version = 1\n");
    fits.push_str(&"#".repeat(limit - fits.len()));
    assert_eq!(checks(&fits), []);
    fits.push('#');
    let refusal = refused(fits.as_bytes());
    assert_eq!(
        (refusal.reason, refusal.line, refusal.size),
        (
            Reason::TooLarge,
            None,
            Some((MAX_CHECK_FILE_BYTES + 1, MAX_CHECK_FILE_BYTES))
        )
    );
    let error = refusal.into_error(false);
    assert_eq!(error.details["bytes"], MAX_CHECK_FILE_BYTES + 1);
    assert_eq!(error.details["limit"], MAX_CHECK_FILE_BYTES);
    assert_eq!(error.details["vouched"], false);
}

#[test]
fn bad_text_and_bad_toml_name_their_line() {
    let bytes = b"version = 1\n# fine\n# \xff not UTF-8\n";
    let refusal = refused(bytes);
    assert_eq!((refusal.reason, refusal.line), (Reason::NotText, Some(3)));
    refuses(
        "version = 1\n[check.a]\nargv = [\"x\"]\n[check.a]\nargv = [\"y\"]\n",
        Reason::Syntax,
        Some(4),
        None,
    );
    refuses(
        "version = 1\n[check.a]\nargv = [\"x]\n",
        Reason::Syntax,
        Some(3),
        None,
    );
    refuses("version = 1\nversion = 1\n", Reason::Syntax, Some(2), None);
    refuses("version 1\n", Reason::Syntax, Some(1), None);
}

/// A refusal's message is one line, whatever the file holds.
#[test]
fn a_refusal_is_one_line() {
    let text = "version = 1\n[check.\"a\\nb\"]\nargv = [\"x\"]\n";
    let error = refused(text.as_bytes()).into_error(false);
    assert!(!error.message.contains('\n'), "{}", error.message);
    assert_eq!(error.details["key"], "check.\"a\\nb\"");
}

/// A refusal repeats at most the first 64 characters of a number, a string or a key, however
/// long the file writes it: the message stays short whatever the 1 MiB holds.
#[test]
fn a_refusal_cuts_what_it_repeats() {
    let long = |c: &str| c.repeat(1 << 19);
    let texts = [
        format!("version = 1{}\n", long("0")),
        format!("version = 1.{}\n", long("0")),
        format!("version = 1\ncheck.a.timeout_s = 1{}\n", long("0")),
        format!("version = 1\ncheck.a.argv = 1.{}\n", long("5")),
        format!("version = 1\ncheck.a.dir = \"{}\"\n", long("\\u001b")),
        format!("version = 1\n{} = 1\n", long("k")),
        format!("version = 1\ncheck.a.{} = 1\n", long("k")),
        format!("version = 1\ncheck.{} = {{ argv = [\"x\"] }}\n", long("a")),
        format!(
            "version = 1\ncheck.\"{}\".argv = [\"x\"]\n",
            long("\\u0007")
        ),
        format!("version = 1\n{k} = 1\n{k} = 2\n", k = long("k")),
        format!("version = 1\nx = \"{}\n", long("y")),
    ];
    for text in texts {
        let error = refused(text.as_bytes()).into_error(true);
        assert!(
            error.message.len() < 300,
            "{} bytes: {}",
            error.message.len(),
            error.message
        );
        let details = serde_json::to_string(&error.details).unwrap();
        assert!(details.len() < 400, "{} bytes", details.len());
    }
    let error = refused(format!("version = 1{}\n", long("0")).as_bytes()).into_error(true);
    assert_eq!(
        error.message,
        format!(
            ".swarmops/checks.toml has version 1{}…, not 1 (line 1)",
            "0".repeat(63)
        )
    );
}

// The legacy file.

/// `check.argv` of `workspaces.json` is the one check `default`, at the root.
#[test]
fn the_legacy_argv_is_the_check_default() {
    let read = |text: &str| parse_legacy(text.as_bytes()).unwrap();
    let default = read(r#"{"check": {"argv": ["./check.sh", "--all"]}}"#).unwrap();
    assert_eq!(
        default,
        check(LEGACY_CHECK, &["./check.sh", "--all"], ".", 900)
    );
    let timed = read(r#"{"check": {"argv": ["x"], "timeout_s": 60}, "other": 1}"#).unwrap();
    assert_eq!(timed.timeout_s, 60);
    assert_eq!(read(r#"{"check": {"argv": []}}"#), None);
    assert_eq!(read(r#"{"prefixes": ["src"]}"#), None);
    assert_eq!(
        read(r#"{"check": null, "bootstrap": {"argv": ["b"]}}"#),
        None
    );
    assert_eq!(read("{}"), None);
}

#[test]
fn a_legacy_file_that_does_not_read_is_refused() {
    let refuses = |text: &str, reason: Reason, line: Option<u64>| {
        let refusal = parse_legacy(text.as_bytes()).unwrap_err();
        assert_eq!(refusal.file, LEGACY_FILE, "{text}");
        assert_eq!((refusal.reason, refusal.line), (reason, line), "{text}");
    };
    refuses("{\n\"check\": ", Reason::Syntax, Some(2));
    refuses("not json", Reason::Syntax, Some(1));
    refuses("{\n\"check\": {\"argv\": \"x\"}}", Reason::Value, Some(2));
    refuses("{\"check\": {}}", Reason::Value, Some(1));
    refuses(
        "{\"check\": {\"argv\": [\"x\"], \"timeout_s\": -1}}",
        Reason::Value,
        Some(1),
    );
    refuses("{\"prefixes\": \"src\"}", Reason::Value, Some(1));
    refuses(
        "{\"check\": {\"argv\": [\"x\"], \"timeout_s\": 0}}",
        Reason::Value,
        None,
    );
    refuses("{\"check\": {\"argv\": [\"\"]}}", Reason::Value, None);
    refuses("\u{0}", Reason::Syntax, Some(1));
    let big = format!("{{\"x\": \"{}\"}}", "y".repeat(64 * 1024));
    refuses(&big, Reason::TooLarge, None);
    let big = format!(
        "{{\"check\": {{\"argv\": \"{}\"}}}}",
        "\\u001b".repeat(9_000)
    );
    refuses(&big, Reason::Value, Some(1));
    let refusal = parse_legacy(b"{\"x\": \"\xff\"}").unwrap_err();
    assert_eq!(refusal.reason, Reason::NotText);
    let error = refusal.into_error(false);
    assert_eq!(error.details["file"], ".swarmops/workspaces.json");
    assert!(error.hint.unwrap().contains("check.argv"));
}

/// A legacy file that does not read is named by where it fails, never by repeating what it
/// holds: serde's wording quotes the string at fault whole.
#[test]
fn a_legacy_refusal_repeats_nothing_of_the_file() {
    let message = |text: &str| {
        parse_legacy(text.as_bytes())
            .unwrap_err()
            .into_error(true)
            .message
    };
    let long = format!(
        "{{\"check\": {{\"argv\": \"\\u001b[31m{}\"}}}}",
        "A".repeat(60_000)
    );
    assert_eq!(
        message(&long),
        ".swarmops/workspaces.json has a value of the wrong type or lacks a key, at column \
         60031 (line 1)"
    );
    assert_eq!(
        message("{\n\"check\": {\"argv\": [\"x\"], \"timeout_s\": \"60\"}}"),
        ".swarmops/workspaces.json has a value of the wrong type or lacks a key, at column 42 \
         (line 2)"
    );
    assert_eq!(
        message("{\"check\": {}}"),
        ".swarmops/workspaces.json has a value of the wrong type or lacks a key, at column 12 \
         (line 1)"
    );
    assert_eq!(
        message("{\n  \"check\" 1}"),
        ".swarmops/workspaces.json is not JSON, at column 11 (line 2)"
    );
    assert_eq!(
        message("{\"check\": "),
        ".swarmops/workspaces.json is not JSON: it ends before its last value (line 1)"
    );
}

// The digest.

/// The name is no part of the digest; a default written out is the default; the legacy check
/// is the same definition as a table of the same values.
#[test]
fn a_definition_digest_ignores_names_and_written_defaults() {
    let written = one(
        "other",
        "argv = [\"./check.sh\"]\ndir = \".\"\ntimeout_s = 900",
    );
    let from_toml = &checks(&written)[0];
    let legacy = parse_legacy(br#"{"check": {"argv": ["./check.sh"]}}"#)
        .unwrap()
        .unwrap();
    assert_eq!(from_toml.definition_digest(), legacy.definition_digest());
    let read = parse(FIXTURE.as_bytes()).unwrap();
    let docs = &read.checks[0];
    let unwritten = one(
        "x",
        "argv = [\"python3\", \"-I\", \"scripts/check-docs.py\"]\n\
         inputs = [\"scripts/check-docs.py\", \"docs/**\"]",
    );
    assert_eq!(
        docs.definition_digest(),
        checks(&unwritten)[0].definition_digest()
    );
}

/// Any change of an argument, their order or split, the directory or the timeout changes it.
#[test]
fn a_definition_digest_changes_with_the_definition() {
    let base = check("a", &["make", "test"], ".", 900);
    let others = [
        check("a", &["make", "tests"], ".", 900),
        check("a", &["test", "make"], ".", 900),
        check("a", &["make test"], ".", 900),
        check("a", &["make", "te", "st"], ".", 900),
        check("a", &["make", "test", ""], ".", 900),
        check("a", &["make", "test"], "src", 900),
        check("a", &["make", "test"], ".", 901),
    ];
    let mut digests = vec![base.definition_digest()];
    digests.extend(others.iter().map(Check::definition_digest));
    let unique: std::collections::BTreeSet<&String> = digests.iter().collect();
    assert_eq!(unique.len(), digests.len(), "{digests:#?}");
}

/// Two digests pinned: the recipe of `v0`, changed only in the open until a release fixes it.
#[test]
fn two_definition_digests_are_pinned() {
    assert_eq!(
        check("a", &["make"], ".", 900).definition_digest(),
        "25fb129d52047b2d4fdc6f5c464153fd633dd6a40d8abee361f8a845211f3019"
    );
    assert_eq!(
        check("a", &["cargo", "test"], "crates/app", 600).definition_digest(),
        "2aa3a3895d0e2eb77750f1b1a909a97866c751047576c45bcbc77affe9a0329e"
    );
}

/// The recipe is the one the digest module documents, byte for byte: its domain, then argv,
/// dir, timeout_s and inputs, each a tag, a length and the value; a default left out.
#[test]
fn a_definition_digest_hashes_the_documented_bytes() {
    let le = |n: u64| n.to_le_bytes().to_vec();
    let mut bytes = b"swarmops:check-definition:v0\0".to_vec();
    let argv = [le(2), le(5), b"cargo".to_vec(), le(4), b"test".to_vec()].concat();
    bytes.extend([vec![1], le(33), argv].concat());
    bytes.extend([vec![2], le(10), b"crates/app".to_vec()].concat());
    bytes.extend([vec![3], le(8), le(600)].concat());
    assert_eq!(
        check("a", &["cargo", "test"], "crates/app", 600).definition_digest(),
        blake3::hash(&bytes).to_hex().to_string()
    );

    // Tag 5 after them: the count, then each pattern with its length, sorted bytewise.
    let patterns = [
        le(2),
        le(9),
        b"README.md".to_vec(),
        le(7),
        b"docs/**".to_vec(),
    ]
    .concat();
    bytes.extend([vec![5], le(40), patterns].concat());
    let mut with_inputs = check("a", &["cargo", "test"], "crates/app", 600);
    with_inputs.inputs = vec!["docs/**".to_owned(), "README.md".to_owned()];
    assert_eq!(
        with_inputs.definition_digest(),
        blake3::hash(&bytes).to_hex().to_string()
    );

    // Tags 6 and 7 after it: the needs, sorted bytewise as the inputs are, and `always`.
    let needs = [le(2), le(5), b"build".to_vec(), le(4), b"lint".to_vec()].concat();
    bytes.extend([vec![6], le(33), needs].concat());
    with_inputs.needs = vec!["lint".to_owned(), "build".to_owned()];
    assert_eq!(
        with_inputs.definition_digest(),
        blake3::hash(&bytes).to_hex().to_string()
    );
    bytes.extend([vec![7], le(1), vec![1]].concat());
    with_inputs.always = true;
    assert_eq!(
        with_inputs.definition_digest(),
        blake3::hash(&bytes).to_hex().to_string()
    );
    let root = [b"swarmops:check-definition:v0\0".to_vec(), vec![1], le(20)].concat();
    let argv = [le(1), le(4), b"make".to_vec()].concat();
    assert_eq!(
        check("b", &["make"], ".", 900).definition_digest(),
        blake3::hash(&[root, argv].concat()).to_hex().to_string()
    );
}

// Inputs (M30-3).

/// The inputs of the check `a` whose table holds `body` after its argv.
fn inputs_of(body: &str) -> Vec<String> {
    checks(&one("a", &format!("argv = [\"x\"]\n{body}")))[0]
        .inputs
        .clone()
}

/// A check's inputs come sorted bytewise, whatever order the file wrote them in, and `check
/// list` gives them so; a check that declares none has none, as the legacy check has.
#[test]
fn inputs_read_sorted_whatever_the_file_s_order() {
    assert_eq!(inputs_of(""), Vec::<String>::new());
    let sorted = ["*/x", "README", "docs/*", "docs/**", "src/a.rs"];
    let written = "inputs = [\"docs/**\", \"src/a.rs\", \"README\", \"docs/*\", \"*/x\"]";
    assert_eq!(inputs_of(written), sorted);
    let lines = ["src/a.rs", "*/x", "docs/*", "README", "docs/**"].map(|p| format!("  {p:?},"));
    let other = format!("inputs = [\n{}\n]", lines.join("\n"));
    assert_eq!(inputs_of(&other), sorted);
    let read = checks(&one("a", &format!("argv = [\"x\"]\n{written}")));
    assert_eq!(read[0].out().inputs, sorted);

    // `**` alone, a name with a dot or a space, a pattern of 4,096 bytes and 256 patterns are
    // taken.
    assert_eq!(inputs_of("inputs = [\"**\"]"), ["**"]);
    let named = inputs_of("inputs = [\".github/*\", \"my docs/a b.md\"]");
    assert_eq!(named, [".github/*", "my docs/a b.md"]);
    let long = "n".repeat(MAX_INPUT_PATTERN_BYTES);
    assert_eq!(inputs_of(&format!("inputs = [\"{long}\"]")), [long]);
    let most: Vec<String> = (0..MAX_CHECK_INPUTS).map(|i| format!("p{i:03}")).collect();
    let items: Vec<String> = most.iter().map(|p| format!("{p:?}")).collect();
    assert_eq!(inputs_of(&format!("inputs = [{}]", items.join(", "))), most);

    // The legacy check declares none, and lists none.
    let legacy = parse_legacy(br#"{"check": {"argv": ["make"]}}"#)
        .unwrap()
        .unwrap();
    assert_eq!(legacy.inputs, Vec::<String>::new());
    let listed = serde_json::to_value(legacy.out()).unwrap();
    assert_eq!(listed.get("inputs"), None, "{listed}");
}

/// Each fault of `inputs` is `value`, naming the key and the line of what is at fault: the
/// value, the item, or the second of a pattern given twice.
#[test]
fn inputs_refuse_each_fault_at_its_line() {
    let key = Some("check.a.inputs");
    let at = |body: &str| one("a", &format!("argv = [\"x\"]\n{body}"));
    let third = |item: &str| at(&format!("inputs = [\n  \"docs/**\",\n  {item},\n]"));

    // 1. Not an array, an empty one, an item that is not a string.
    refuses(&at("inputs = \"docs/**\""), Reason::Value, Some(4), key);
    refuses(&at("inputs = { paths = [] }"), Reason::Value, Some(4), key);
    refuses(&at("inputs = []"), Reason::Value, Some(4), key);
    refuses(&third("1"), Reason::Value, Some(6), key);

    // 2. Outside the grammar: a `**` before the end, a `*` beside other bytes, an empty
    //    segment; and a name no repository path holds.
    for pattern in [
        "a/**/b", "**/b", "fe*", "*.rs", "a//b", "/a", "a/", "", "../x", "a/./b",
    ] {
        let text = third(&format!("\"{pattern}\""));
        refuses(&text, Reason::Value, Some(6), key);
    }
    refuses(&third("\"a\\u0000b\""), Reason::Value, Some(6), key);

    // 3. One twice, at the second; the 257th; one of 4,097 bytes.
    refuses(&third("\"docs/**\""), Reason::Value, Some(6), key);
    let items: Vec<String> = (0..=MAX_CHECK_INPUTS)
        .map(|i| format!("  \"p{i}\","))
        .collect();
    refuses(
        &at(&format!("inputs = [\n{}\n]", items.join("\n"))),
        Reason::Value,
        Some(4 + 257),
        key,
    );
    let long = "n".repeat(MAX_INPUT_PATTERN_BYTES + 1);
    refuses(&third(&format!("\"{long}\"")), Reason::Value, Some(6), key);

    // 4. A pattern at fault is named before a later item that is no string.
    let both = at("inputs = [\n  \"fe*\",\n  1,\n]");
    refuses(&both, Reason::Value, Some(5), key);

    // 5. The message names the pattern, quoted and cut, and what a pattern is; the hint names
    //    the key.
    let error = refused(third("\"scripts/server-*\"").as_bytes()).into_error(false);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.a.inputs holds \"scripts/server-*\", not a path \
         pattern: segments between /, each a name or *, the last one possibly ** (line 6)"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "value", "vouched": false,
               "line": 6, "key": "check.a.inputs"})
    );
    assert!(error.hint.unwrap().contains("inputs"));
    let refusal = refused(third(&format!("\"{long}\"")).as_bytes());
    assert!(refusal.what.len() < 200, "{refusal:?}");
    let refusal = refused(third(&format!("\"{}*\"", "n".repeat(500))).as_bytes());
    assert!(refusal.what.len() < 200, "{refusal:?}");
    assert!(refusal.what.contains('…'), "{refusal:?}");
}

/// The digest: unchanged by no `inputs`; changed by a pattern and by another one; the same
/// whatever order the patterns are written in.
#[test]
fn inputs_are_part_of_the_definition_digest() {
    let digest = |inputs: &str| {
        checks(&one("a", &format!("argv = [\"make\"]\n{inputs}")))[0].definition_digest()
    };
    let none = digest("");
    assert_eq!(
        none,
        "25fb129d52047b2d4fdc6f5c464153fd633dd6a40d8abee361f8a845211f3019"
    );
    let digests = [
        none,
        digest("inputs = [\"docs/**\"]"),
        digest("inputs = [\"docs/*\"]"),
        digest("inputs = [\"**\"]"),
        digest("inputs = [\"docs/**\", \"README.md\"]"),
        digest("inputs = [\"docs\", \"**\", \"README.md\"]"),
        digest("inputs = [\"docs/README.md\"]"),
    ];
    let unique: std::collections::BTreeSet<&String> = digests.iter().collect();
    assert_eq!(unique.len(), digests.len(), "{digests:#?}");
    assert_eq!(
        digest("inputs = [\"README.md\", \"docs/**\"]"),
        digests[4],
        "the order written in is no part of the definition"
    );

    // A check built with its patterns out of order hashes as the sorted one does.
    let mut unsorted = check("a", &["make"], ".", 900);
    unsorted.inputs = vec!["docs/**".to_owned(), "README.md".to_owned()];
    assert_eq!(unsorted.definition_digest(), digests[4]);
}

// Needs and always (M30-7).

/// The `needs` of the check `a` whose table holds `body` after its argv.
fn needs_of(body: &str) -> Vec<String> {
    checks(&one("a", &format!("argv = [\"x\"]\n{body}")))[0]
        .needs
        .clone()
}

/// A check's needs come sorted bytewise, whatever order the file wrote them in, and `check list`
/// gives them so; a check that declares none has none, is not `always`, and lists neither key,
/// as the legacy check does.
#[test]
fn needs_read_sorted_and_refuse_each_fault_at_its_line() {
    assert_eq!(needs_of(""), Vec::<String>::new());
    let sorted = ["build", "docs", "lint", "x-2", "x_1"];
    let written = "needs = [\"lint\", \"x-2\", \"build\", \"x_1\", \"docs\"]";
    assert_eq!(needs_of(written), sorted);
    let lines = ["x_1", "docs", "x-2", "build", "lint"].map(|n| format!("  {n:?},"));
    let other = format!("needs = [\n{}\n]", lines.join("\n"));
    assert_eq!(needs_of(&other), sorted);
    let read = checks(&one("a", &format!("argv = [\"x\"]\n{written}")));
    assert_eq!(read[0].out().needs, sorted);
    assert!(!read[0].out().always);

    // A name of 64 bytes and 32 names are taken.
    let long = "n".repeat(MAX_CHECK_NAME_BYTES);
    assert_eq!(needs_of(&format!("needs = [\"{long}\"]")), [long]);
    let most: Vec<String> = (0..MAX_CHECK_NEEDS).map(|i| format!("n{i:02}")).collect();
    let items: Vec<String> = most.iter().map(|n| format!("{n:?}")).collect();
    assert_eq!(needs_of(&format!("needs = [{}]", items.join(", "))), most);

    // A check that declares needs lists them and no `always`; one that declares none, and the
    // legacy check, list neither key.
    let listed = serde_json::to_value(read[0].out()).unwrap();
    assert!(
        listed.get("needs").is_some() && listed.get("always").is_none(),
        "{listed}"
    );
    let bare = serde_json::to_value(checks(&one("a", "argv = [\"x\"]"))[0].out()).unwrap();
    assert!(
        bare.get("needs").is_none() && bare.get("always").is_none(),
        "{bare}"
    );
    let legacy = parse_legacy(br#"{"check": {"argv": ["make"]}}"#)
        .unwrap()
        .unwrap();
    assert_eq!((legacy.needs.is_empty(), legacy.always), (true, false));
    let listed = serde_json::to_value(legacy.out()).unwrap();
    assert!(
        listed.get("needs").is_none() && listed.get("always").is_none(),
        "{listed}"
    );

    // Each fault is `value`, naming the key and the line of what is at fault.
    let key = Some("check.a.needs");
    let at = |body: &str| one("a", &format!("argv = [\"x\"]\n{body}"));
    let third = |item: &str| at(&format!("needs = [\n  \"build\",\n  {item},\n]"));
    refuses(&at("needs = \"build\""), Reason::Value, Some(4), key);
    refuses(&at("needs = { build = true }"), Reason::Value, Some(4), key);
    refuses(&at("needs = []"), Reason::Value, Some(4), key);
    refuses(&third("1"), Reason::Value, Some(6), key);
    for bad in [
        "\"Build\"",
        "\"a b\"",
        "\"\"",
        "\"../x\"",
        "\"-x\"",
        "\"a/b\"",
    ] {
        refuses(&third(bad), Reason::Value, Some(6), key);
    }
    let too_long = format!("\"{}\"", "n".repeat(MAX_CHECK_NAME_BYTES + 1));
    refuses(&third(&too_long), Reason::Value, Some(6), key);
    refuses(&third("\"a\""), Reason::Value, Some(6), key);
    refuses(&third("\"build\""), Reason::Value, Some(6), key);
    let items: Vec<String> = (0..=MAX_CHECK_NEEDS)
        .map(|i| format!("  \"n{i:02}\","))
        .collect();
    refuses(
        &at(&format!("needs = [\n{}\n]", items.join("\n"))),
        Reason::Value,
        Some(4 + 33),
        key,
    );

    // The first fault in file order is the one named: a name at fault before a later item that
    // is no string.
    refuses(
        &at("needs = [\n  \"A\",\n  1,\n]"),
        Reason::Value,
        Some(5),
        key,
    );

    // The message says what is wrong and where; the hint names the key.
    let error = refused(third("\"a\"").as_bytes()).into_error(false);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.a.needs holds \"a\", the check itself (line 6)"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "value", "vouched": false,
               "line": 6, "key": "check.a.needs"})
    );
    assert!(error.hint.unwrap().contains("needs"));
    let refusal = refused(third(&format!("\"{}*\"", "n".repeat(500))).as_bytes());
    assert!(refusal.what.len() < 200, "{refusal:?}");
}

/// `always` is a boolean; `false` written out is the default.
#[test]
fn always_is_a_boolean() {
    let always = |body: &str| checks(&one("a", &format!("argv = [\"x\"]\n{body}")))[0].always;
    assert!(!always(""));
    assert!(!always("always = false"));
    assert!(always("always = true"));
    let at = |body: &str| one("a", &format!("argv = [\"x\"]\n{body}"));
    let key = Some("check.a.always");
    for bad in ["\"true\"", "1", "[true]", "{ a = true }"] {
        refuses(&at(&format!("always = {bad}")), Reason::Value, Some(4), key);
    }
    let error = refused(at("always = \"yes\"").as_bytes()).into_error(false);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.a.always \"yes\", not true or false (line 4)"
    );
    let written = checks(&at("always = true\nneeds = [\"b\"]"));
    let out = serde_json::to_string(&written[0].out()).unwrap();
    assert!(out.contains(r#""needs":["b"],"always":true"#), "{out}");
}

// A check's group (M31-8).

/// The first check of the file `a` whose table holds `body` after its argv.
fn group_file(body: &str) -> String {
    one("a", &format!("argv = [\"x\"]\n{body}"))
}

/// A group names itself, says `host`, and waits 900 s unless it says otherwise; `check list`
/// gives it as `{name, scope, wait_s}`, and a check with none lists no key.
#[test]
fn a_group_reads_with_its_defaults() {
    let read = |body: &str| checks(&group_file(body)).remove(0);
    assert!(read("").group.is_none());

    let group = read("group = { name = \"heavy\", scope = \"host\" }")
        .group
        .unwrap();
    assert_eq!(
        (group.name.as_str(), group.scope, group.wait_s),
        ("heavy", CheckGroupScope::Host, 900)
    );
    assert_eq!(DEFAULT_GROUP_WAIT_S, 900);

    // The keys in any order, over several lines, a bound at each end.
    let spelled = "group = {\n  wait_s = 0,\n  scope = \"host\",\n  name = \"a_1-b\",\n}";
    let group = read(spelled).group.unwrap();
    assert_eq!((group.name.as_str(), group.wait_s), ("a_1-b", 0));
    let most = format!("group = {{ name = \"h\", scope = \"host\", wait_s = {MAX_GROUP_WAIT_S} }}");
    assert_eq!(read(&most).group.unwrap().wait_s, 86_400);

    // The table's own table form reads the same.
    let table = "[check.a.group]\nname = \"heavy\"\nscope = \"host\"\nwait_s = 3600\n";
    let text = format!("version = 1\n[check.a]\nargv = [\"x\"]\n{table}");
    assert_eq!(checks(&text)[0].group.as_ref().unwrap().wait_s, 3600);

    // `check list` gives it, and a check with none lists no key.
    let out = read("group = { name = \"heavy\", scope = \"host\", wait_s = 7 }").out();
    let listed = serde_json::to_value(&out).unwrap();
    assert_eq!(
        listed["group"],
        json!({"name": "heavy", "scope": "host", "wait_s": 7})
    );
    let bare = serde_json::to_value(read("").out()).unwrap();
    assert!(bare.get("group").is_none(), "{bare}");
    let legacy = parse_legacy(br#"{"check": {"argv": ["make"]}}"#)
        .unwrap()
        .unwrap();
    assert!(legacy.group.is_none());
}

/// Each fault of a group is `value` (an unknown key `unknown_key`), naming the key and the line
/// of what is at fault: a group that is no table, one without a name or a scope, a name outside
/// the grammar, a scope other than `host`, a `wait_s` past 86,400 or not a whole number.
#[test]
fn a_group_is_refused_at_its_line() {
    let at = |body: &str| group_file(body);
    let group = "check.a.group";

    // Not a table: at the value.
    refuses(
        &at("group = \"heavy\""),
        Reason::Value,
        Some(4),
        Some(group),
    );
    refuses(
        &at("group = [\"heavy\"]"),
        Reason::Value,
        Some(4),
        Some(group),
    );
    refuses(&at("group = 1"), Reason::Value, Some(4), Some(group));

    // No name, no scope: at the group's line, naming the key that is missing.
    refuses(
        &at("group = { scope = \"host\" }"),
        Reason::Value,
        Some(4),
        Some("check.a.group.name"),
    );
    refuses(
        &at("group = { name = \"heavy\" }"),
        Reason::Value,
        Some(4),
        Some("check.a.group.scope"),
    );
    refuses(
        &at("group = {}"),
        Reason::Value,
        Some(4),
        Some("check.a.group.name"),
    );

    // A name outside the grammar, or not a string, at the name's line.
    let name = Some("check.a.group.name");
    let with_name = |name: &str| {
        at(&format!(
            "group = {{\n  name = {name},\n  scope = \"host\",\n}}"
        ))
    };
    let too_long = format!("\"{}\"", "n".repeat(MAX_CHECK_NAME_BYTES + 1));
    for bad in [
        "\"Heavy\"",
        "\"a b\"",
        "\"\"",
        "\"-x\"",
        "\"a/b\"",
        "1",
        "true",
        &too_long,
    ] {
        refuses(&with_name(bad), Reason::Value, Some(5), name);
    }
    let long = format!("\"{}\"", "n".repeat(MAX_CHECK_NAME_BYTES));
    let taken = checks(&with_name(&long));
    assert_eq!(
        taken[0].group.as_ref().unwrap().name.len(),
        MAX_CHECK_NAME_BYTES
    );

    // A scope other than host, at the scope's line.
    let scope = Some("check.a.group.scope");
    let with_scope = |scope: &str| {
        at(&format!(
            "group = {{\n  name = \"h\",\n  scope = {scope},\n}}"
        ))
    };
    for bad in ["\"store\"", "\"Host\"", "\"\"", "1", "[\"host\"]"] {
        refuses(&with_scope(bad), Reason::Value, Some(6), scope);
    }
}

/// A group's `wait_s` outside 0 to 86,400, or not a whole number, is refused at its line, as is
/// a key of the table that is none of its three; the first fault in file order is the one named,
/// and the message and the hint say what is wrong.
#[test]
fn a_group_s_wait_and_other_keys_are_refused_at_their_line() {
    let at = |body: &str| group_file(body);
    let with_scope = |scope: &str| {
        at(&format!(
            "group = {{\n  name = \"h\",\n  scope = {scope},\n}}"
        ))
    };
    // A wait outside 0 to 86,400, or not a whole number, at the wait's line.
    let wait = Some("check.a.group.wait_s");
    let with_wait = |wait: &str| {
        at(&format!(
            "group = {{\n  name = \"h\",\n  scope = \"host\",\n  wait_s = {wait},\n}}"
        ))
    };
    for bad in ["86_401", "-1", "1.5", "\"60\"", "true", "86401"] {
        refuses(&with_wait(bad), Reason::Value, Some(7), wait);
    }

    // Any other key of the table: `unknown_key`, at its line, a build that knows no group
    // says the same of the key `group`.
    let extra = at("group = {\n  name = \"h\",\n  scope = \"host\",\n  order = 1,\n}");
    refuses(
        &extra,
        Reason::UnknownKey,
        Some(7),
        Some("check.a.group.order"),
    );
    let flat = at("group_scope = \"host\"");
    refuses(
        &flat,
        Reason::UnknownKey,
        Some(4),
        Some("check.a.group_scope"),
    );

    // The first fault in file order is the one named.
    let two = at("group = {\n  scope = \"store\",\n  name = \"A\",\n}");
    refuses(&two, Reason::Value, Some(5), Some("check.a.group.scope"));

    // The message says what is wrong and where; the hint names the key.
    let error = refused(with_scope("\"store\"").as_bytes()).into_error(false);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.a.group.scope \"store\", not a scope: host (line 6)"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "value", "vouched": false,
               "line": 6, "key": "check.a.group.scope"})
    );
    assert!(error.hint.unwrap().contains("group"));
    let error = refused(extra.as_bytes()).into_error(false);
    assert!(error.hint.unwrap().contains("group"));
}

/// A group says when a check may run, as `stages` does, and is no part of the definition: the
/// digest with and without it, and with any group, is the same, and renaming the group ends no
/// reuse.
#[test]
fn a_group_changes_no_digest() {
    let digest = |body: &str| checks(&group_file(body))[0].definition_digest();
    let none = digest("");
    assert_eq!(none, check("a", &["x"], ".", 900).definition_digest());
    assert_eq!(
        digest("group = { name = \"heavy\", scope = \"host\" }"),
        none
    );
    assert_eq!(
        digest("group = { name = \"light\", scope = \"host\", wait_s = 0 }"),
        none
    );
}

/// Checks that need one another in a circle are refused at parse, after every fault of a key,
/// for the cycle that holds the smallest name: `details.cycle` is that circle from it round to
/// itself, the key and line those of its check, and the hint the needs hint.
#[test]
fn a_cycle_is_refused_at_parse() {
    let table = |name: &str, needs: &[&str]| {
        let list: Vec<String> = needs.iter().map(|n| format!("{n:?}")).collect();
        format!(
            "[check.{name}]\nargv = [\"x\"]\nneeds = [{}]\n",
            list.join(", ")
        )
    };
    let file = |tables: &[String]| format!("version = 1\n{}", tables.concat());

    // 1. Two checks, written the larger first: the smaller names the cycle, at its table.
    let text = file(&[table("b", &["a"]), table("a", &["b"])]);
    let refusal = refused(text.as_bytes());
    assert_eq!(
        (refusal.reason, refusal.line, refusal.key.as_deref()),
        (Reason::Cycle, Some(5), Some("check.a.needs"))
    );
    assert_eq!(
        refusal.cycle.as_deref().map(file::Cycle::names),
        Some(&["a", "b", "a"].map(String::from)[..])
    );
    let error = refusal.into_error(true);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has checks that need one another in a circle: a -> b -> a \
         (line 5)"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "cycle", "vouched": true,
               "line": 5, "key": "check.a.needs", "cycle": ["a", "b", "a"]})
    );
    assert_eq!(error.hint.as_deref(), Some(file::NEEDS_HINT));

    // 2. Three checks round a circle.
    let text = file(&[table("c", &["a"]), table("a", &["b"]), table("b", &["c"])]);
    assert_eq!(
        refused(text.as_bytes()).cycle.unwrap().names(),
        ["a", "b", "c", "a"]
    );

    // 3. A check that only needs a circle is no part of it, whatever its name: the circle that
    //    holds the smallest name on one is named.
    let text = file(&[table("a", &["b"]), table("b", &["c"]), table("c", &["b"])]);
    let refusal = refused(text.as_bytes());
    assert_eq!(
        refusal.cycle.as_deref().map(file::Cycle::names),
        Some(&["b", "c", "b"].map(String::from)[..])
    );
    assert_eq!(refusal.key.as_deref(), Some("check.b.needs"));

    // 4. The shortest way round, the smaller name first: a needs b and c, c needs a, b needs c.
    let text = file(&[
        table("a", &["b", "c"]),
        table("b", &["c"]),
        table("c", &["a"]),
    ]);
    let cycle = refused(text.as_bytes()).cycle.unwrap();
    assert_eq!(cycle.names(), ["a", "c", "a"]);

    // 5. No cycle: a diamond, a chain, two checks that need the same one.
    let text = file(&[
        table("a", &["b", "c"]),
        table("b", &["d"]),
        table("c", &["d"]),
        table("d", &[]).replace("needs = []\n", ""),
    ]);
    assert_eq!(checks(&text).len(), 4);

    // 6. A fault of a key is refused before a cycle, wherever it is in the file.
    let text = format!(
        "{}[check.z]\nargv = [\"x\"]\ninputs = []\n",
        file(&[table("a", &["b"]), table("b", &["a"])])
    );
    refuses(&text, Reason::Value, Some(10), Some("check.z.inputs"));

    // 7. A circle of 1,000 checks is found, its message cut and its `details.cycle` whole.
    let ring: Vec<String> = (0..MAX_CHECKS)
        .map(|i| {
            table(
                &format!("c{i:04}"),
                &[&format!("c{:04}", (i + 1) % MAX_CHECKS)],
            )
        })
        .collect();
    let refusal = refused(file(&ring).as_bytes());
    assert_eq!(
        refusal.cycle.as_ref().map(|c| c.names().len()),
        Some(MAX_CHECKS + 1)
    );
    assert!(
        refusal.what.len() < 200 && refusal.what.contains('…'),
        "{refusal:?}"
    );
}

/// A need that names no check is no fault of the file: `check list` reads it, and `check run` and
/// `check lint` judge it.
#[test]
fn a_need_that_names_nothing_still_parses() {
    let text = "version = 1\n[check.a]\nargv = [\"x\"]\nneeds = [\"nothing\"]\n";
    let read = checks(text);
    assert_eq!(read[0].needs, ["nothing"]);
    assert_eq!(read[0].out().needs, ["nothing"]);
}

/// The digest: unchanged by no needs and `always = false`; changed by a need, another one, and
/// `always`; the same whatever order the needs are written in.
#[test]
fn needs_and_always_are_part_of_the_definition_digest() {
    let digest = |body: &str| {
        checks(&one("a", &format!("argv = [\"make\"]\n{body}")))[0].definition_digest()
    };
    let none = digest("");
    assert_eq!(
        none,
        "25fb129d52047b2d4fdc6f5c464153fd633dd6a40d8abee361f8a845211f3019"
    );
    assert_eq!(digest("always = false"), none);
    let digests = [
        none,
        digest("needs = [\"build\"]"),
        digest("needs = [\"lint\"]"),
        digest("needs = [\"build\", \"lint\"]"),
        digest("always = true"),
        digest("needs = [\"build\"]\nalways = true"),
        digest("inputs = [\"build\"]"),
    ];
    let unique: std::collections::BTreeSet<&String> = digests.iter().collect();
    assert_eq!(unique.len(), digests.len(), "{digests:#?}");
    assert_eq!(
        digest("needs = [\"lint\", \"build\"]"),
        digests[3],
        "the order written in is no part of the definition"
    );

    // A check built with its needs out of order hashes as the sorted one does.
    let mut unsorted = check("a", &["make"], ".", 900);
    unsorted.needs = vec!["lint".to_owned(), "build".to_owned()];
    assert_eq!(unsorted.definition_digest(), digests[3]);
}

// Reports (M31-5).

/// The reports of the check `a` whose table holds `body` after its argv.
fn reports(body: &str) -> Vec<Report> {
    checks(&one("a", &format!("argv = [\"x\"]\n{body}")))[0]
        .reports
        .clone()
}

/// `reports` reads in both table forms, in declared order, both formats; `check list` gives them
/// in that order, and a check without them gives none.
#[test]
fn reports_read_in_their_declared_order() {
    let inline = reports(
        "reports = [{ format = \"sarif\", path = \"out/a.sarif\" }, \
         { path = \"out/junit.xml\", format = \"junit\" }]",
    );
    let expected = [
        Report::new(CheckReportFormat::Sarif, "out/a.sarif"),
        Report::new(CheckReportFormat::Junit, "out/junit.xml"),
    ];
    assert_eq!(inline, expected);
    let tables = checks(
        "version = 1\n[check.a]\nargv = [\"x\"]\n\
         [[check.a.reports]]\nformat = \"sarif\"\npath = \"out/a.sarif\"\n\
         [[check.a.reports]]\nformat = \"junit\"\npath = \"out/junit.xml\"\n",
    );
    assert_eq!(tables[0].reports, expected);
    let out = tables[0].out();
    let listed: Vec<(CheckReportFormat, &str)> = (out.reports.iter())
        .map(|report| (report.format, report.path.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            (CheckReportFormat::Sarif, "out/a.sarif"),
            (CheckReportFormat::Junit, "out/junit.xml"),
        ]
    );
    assert_eq!(reports(""), []);
    let read = parse(FIXTURE.as_bytes()).unwrap();
    assert_eq!(
        read.checks[2].reports,
        [Report::new(
            CheckReportFormat::Junit,
            "target/nextest/default/junit.xml"
        )]
    );
}

/// Each refusal of `reports`, with its reason, key and line.
#[test]
fn reports_refuse_each_fault_at_its_line() {
    let at = |body: &str| one("a", &format!("argv = [\"x\"]\n{body}"));
    let cases: &[(&str, Reason, u64, &str)] = &[
        ("reports = \"junit\"", Reason::Value, 4, "check.a.reports"),
        ("reports = []", Reason::Value, 4, "check.a.reports"),
        (
            "reports = [\n  \"out/junit.xml\",\n]",
            Reason::Value,
            5,
            "check.a.reports",
        ),
        (
            "reports = [\n  { format = \"xunit\", path = \"a.xml\" },\n]",
            Reason::Value,
            5,
            "check.a.reports.format",
        ),
        (
            "reports = [{ format = 1, path = \"a.xml\" }]",
            Reason::Value,
            4,
            "check.a.reports.format",
        ),
        (
            "reports = [{ format = \"findings\", path = \"a.xml\" }]",
            Reason::Value,
            4,
            "check.a.reports.format",
        ),
        (
            "reports = [{ format = \"junit\", path = \"/etc/a.xml\" }]",
            Reason::Value,
            4,
            "check.a.reports.path",
        ),
        (
            "reports = [{ format = \"junit\", path = \"../a.xml\" }]",
            Reason::Value,
            4,
            "check.a.reports.path",
        ),
        (
            "reports = [{ format = \"junit\", path = \".\" }]",
            Reason::Value,
            4,
            "check.a.reports.path",
        ),
        (
            "reports = [{ format = \"junit\", path = 7 }]",
            Reason::Value,
            4,
            "check.a.reports.path",
        ),
        (
            "reports = [\n  { format = \"junit\", path = \"a.xml\" },\n  \
             { format = \"sarif\", path = \"a.xml\" },\n]",
            Reason::Value,
            6,
            "check.a.reports.path",
        ),
        (
            "reports = [\n  { path = \"a.xml\" },\n]",
            Reason::Value,
            5,
            "check.a.reports.format",
        ),
        (
            "reports = [\n  { format = \"junit\" },\n]",
            Reason::Value,
            5,
            "check.a.reports.path",
        ),
        (
            "reports = [\n  { format = \"junit\", path = \"a.xml\",\n    kind = \"x\" },\n]",
            Reason::UnknownKey,
            6,
            "check.a.reports.kind",
        ),
    ];
    for (body, reason, line, key) in cases {
        refuses(&at(body), *reason, Some(*line), Some(key));
    }

    // The fixture: an unknown format at its line, the two formats named, the hint naming
    // `reports`.
    refuses(
        REFUSED_REPORTS,
        Reason::Value,
        Some(8),
        Some("check.unit.reports.format"),
    );
    let error = refused(REFUSED_REPORTS.as_bytes()).into_error(true);
    assert_eq!(
        error.message,
        ".swarmops/checks.toml has check.unit.reports.format \"xunit\", not a report format: \
         junit or sarif (line 8)"
    );
    assert!(error.hint.unwrap().contains("reports"));
    let unknown = refused(at("reports = [{ format = \"junit\", path = \"a\", x = 1 }]").as_bytes());
    assert!(unknown.into_error(true).hint.unwrap().contains("reports"));
}

/// Up to 16 reports are taken; the 17th is refused at its line.
#[test]
fn at_most_16_reports() {
    let items = |n: usize| -> String {
        let lines: Vec<String> = (0..n)
            .map(|i| format!("  {{ format = \"junit\", path = \"r{i}.xml\" }},"))
            .collect();
        format!("reports = [\n{}\n]", lines.join("\n"))
    };
    assert_eq!(reports(&items(16)).len(), 16);
    refuses(
        &one("a", &format!("argv = [\"x\"]\n{}", items(17))),
        Reason::Value,
        Some(21),
        Some("check.a.reports"),
    );
}

/// The digest: unchanged by no `reports`; changed by a report, its format, its path, and their
/// order; the bytes of tag 4 as the digest module documents them.
#[test]
fn reports_are_part_of_the_definition_digest() {
    // 1. Every other change shows in the digest.
    let with = |reports: &[(CheckReportFormat, &str)]| {
        let mut check = check("a", &["make"], ".", 900);
        check.reports = (reports.iter())
            .map(|(format, path)| Report::new(*format, *path))
            .collect();
        check.definition_digest()
    };
    let junit = (CheckReportFormat::Junit, "out/j.xml");
    let sarif = (CheckReportFormat::Sarif, "out/s.sarif");
    let digests = [
        with(&[]),
        with(&[junit]),
        with(&[(CheckReportFormat::Sarif, "out/j.xml")]),
        with(&[(CheckReportFormat::Junit, "out/k.xml")]),
        with(&[junit, sarif]),
        with(&[sarif, junit]),
    ];
    let unique: std::collections::BTreeSet<&String> = digests.iter().collect();
    assert_eq!(unique.len(), digests.len(), "{digests:#?}");
    assert_eq!(
        digests[0],
        "25fb129d52047b2d4fdc6f5c464153fd633dd6a40d8abee361f8a845211f3019"
    );

    // 2. The documented bytes.
    let le = |n: u64| n.to_le_bytes().to_vec();
    let mut bytes = b"swarmops:check-definition:v0\0".to_vec();
    let argv = [le(1), le(4), b"make".to_vec()].concat();
    bytes.extend([vec![1], le(20), argv].concat());
    let value = [
        le(2),
        vec![1],
        le(9),
        b"out/j.xml".to_vec(),
        vec![2],
        le(11),
        b"out/s.sarif".to_vec(),
    ]
    .concat();
    bytes.extend([vec![4], le(u64::try_from(value.len()).unwrap()), value].concat());
    assert_eq!(
        with(&[junit, sarif]),
        blake3::hash(&bytes).to_hex().to_string()
    );
}

// The two forms of `check list`.

/// A store whose main holds `files` (path, content), one of them maybe a link.
fn store_with(files: &[(&str, &str, ModeInput)]) -> (tempfile::TempDir, LocalOps) {
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
    let (ops, _) = LocalOps::init(&root, "test").unwrap();
    let who = Identity::parse("agent/test").unwrap();
    let mut changes = vec![{
        let mut readme = ChangeInput::new("README".to_owned(), ChangeOp::Put);
        readme.content = Some(ContentInput::Inline("hi\n".to_owned()));
        readme
    }];
    for (path, content, mode) in files {
        let mut change = ChangeInput::new((*path).to_owned(), ChangeOp::Put);
        change.content = Some(ContentInput::Inline((*content).to_owned()));
        change.mode = Some(*mode);
        changes.push(change);
    }
    let mut req = CommitReq::new(changes, "root".to_owned());
    req.advance = Some("main".to_owned());
    ops.commit(&who, req).unwrap();
    (dir, ops)
}

/// The error `result` holds, or the test fails.
#[track_caller]
fn error_of<T: std::fmt::Debug>(result: Result<T, OpError>) -> OpError {
    result.expect_err("an error")
}

#[test]
fn the_store_form_reads_the_tree_s_file() {
    let (_dir, ops) = store_with(&[(CHECK_FILE, FIXTURE, ModeInput::File)]);
    let resp = list(&ops, CheckListReq::default()).unwrap();
    assert!(!resp.vouched);
    assert_eq!(resp.file.as_deref(), Some(CHECK_FILE));
    assert_eq!(resp.version, Some(1));
    assert_eq!(resp.tree.as_ref().map(String::len), Some(64));
    let names: Vec<&str> = resp.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["docs", "lint", "unit"]);
    assert_eq!(resp.checks[1].line, Some(8));
}

#[test]
fn the_store_form_without_a_file_lists_nothing() {
    let (_dir, ops) = store_with(&[]);
    let resp = list(&ops, CheckListReq::default()).unwrap();
    assert_eq!(
        (resp.file, resp.version, resp.checks.len()),
        (None, None, 0)
    );
    assert!(resp.tree.is_some());

    let legacy = r#"{"check": {"argv": ["./check.sh"]}}"#;
    let (_dir, ops) = store_with(&[(LEGACY_FILE, legacy, ModeInput::File)]);
    let resp = list(&ops, CheckListReq::default()).unwrap();
    assert_eq!(resp.file.as_deref(), Some(LEGACY_FILE));
    assert_eq!(resp.version, None);
    assert_eq!(resp.checks[0].name, "default");
    assert_eq!(resp.checks[0].line, None);
}

/// A check file present makes `workspaces.json` irrelevant, even one that does not parse.
#[test]
fn a_check_file_replaces_the_legacy_one() {
    let (_dir, ops) = store_with(&[
        (CHECK_FILE, "version = 1\n", ModeInput::File),
        (LEGACY_FILE, "not json", ModeInput::File),
    ]);
    let resp = list(&ops, CheckListReq::default()).unwrap();
    assert_eq!(resp.file.as_deref(), Some(CHECK_FILE));
    assert_eq!(resp.checks, []);
}

#[test]
fn the_store_form_refuses_a_link_or_a_bad_file() {
    let (_dir, ops) = store_with(&[(CHECK_FILE, "other.toml", ModeInput::Symlink)]);
    let error = error_of(list(&ops, CheckListReq::default()));
    assert_eq!(error.code, ErrorCode::CheckFile.as_str());
    assert_eq!(error.details["reason"], "not_a_file");
    assert_eq!(error.details["vouched"], false);

    let (_dir, ops) = store_with(&[(".swarmops/checks.toml/x", "x", ModeInput::File)]);
    let error = error_of(list(&ops, CheckListReq::default()));
    assert_eq!(error.details["reason"], "not_a_file", "{error:?}");

    let (_dir, ops) = store_with(&[(CHECK_FILE, REFUSED, ModeInput::File)]);
    let error = error_of(list(&ops, CheckListReq::default()));
    assert_eq!(error.details["line"], 11);
    assert_eq!(error.details["vouched"], false);

    let (_dir, ops) = store_with(&[(CHECK_FILE, FIXTURE, ModeInput::File)]);
    let error = error_of(list(&ops, CheckListReq::new("release/none")));
    assert_eq!(error.code, ErrorCode::RevNotFound.as_str());
}

/// `.swarmops` as a symbolic link is refused in both forms alike, by a message that names it:
/// neither follows it, and neither lists the tree as one without checks.
#[test]
fn both_forms_refuse_swarmops_as_a_link() {
    let said = ".swarmops/checks.toml cannot be read: .swarmops is a symbolic link, which is not \
                followed";
    let (_dir, ops) = store_with(&[
        ("real/checks.toml", FIXTURE, ModeInput::File),
        (".swarmops", "real", ModeInput::Symlink),
    ]);
    let error = error_of(list(&ops, CheckListReq::default()));
    assert_eq!(error.code, ErrorCode::CheckFile.as_str());
    assert_eq!(error.message, said);
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "not_a_file", "vouched": false})
    );

    let (_dir, root) = dir_with(&[("real/checks.toml", FIXTURE.as_bytes())]);
    std::os::unix::fs::symlink("real", root.join(".swarmops")).unwrap();
    let error = error_of(list_dir(&root, None));
    assert_eq!(error.message, said);
    assert_eq!(
        Value::Object(error.details),
        json!({"file": ".swarmops/checks.toml", "reason": "not_a_file", "vouched": true})
    );
}

/// A file over the limit is refused by its size, never read whole.
#[test]
fn the_store_form_refuses_a_file_over_the_limit() {
    let big = "#".repeat(usize::try_from(MAX_CHECK_FILE_BYTES).unwrap() + 1);
    let (_dir, ops) = store_with(&[(CHECK_FILE, &big, ModeInput::File)]);
    let error = error_of(list(&ops, CheckListReq::default()));
    assert_eq!(error.details["reason"], "too_large");
    assert_eq!(error.details["bytes"], MAX_CHECK_FILE_BYTES + 1);
}

/// A directory holding `files` (path, content), below a temp directory.
fn dir_with(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Utf8PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(dir.path().join("tree")).unwrap();
    std::fs::create_dir(&root).unwrap();
    for (path, content) in files {
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, content).unwrap();
    }
    (dir, root)
}

#[test]
fn the_directory_form_is_vouched_for() {
    let (_dir, root) = dir_with(&[(CHECK_FILE, FIXTURE.as_bytes())]);
    let resp = list_dir(&root, None).unwrap();
    assert!(resp.vouched);
    assert_eq!(resp.tree, None);
    let (_store, ops) = store_with(&[(CHECK_FILE, FIXTURE, ModeInput::File)]);
    let stored = list(&ops, CheckListReq::default()).unwrap();
    assert_eq!(resp.checks, stored.checks);

    let (_dir, root) = dir_with(&[]);
    let resp = list_dir(&root, None).unwrap();
    assert_eq!(
        (resp.vouched, resp.file, resp.checks.len()),
        (true, None, 0)
    );

    let (_dir, root) = dir_with(&[(CHECK_FILE, REFUSED.as_bytes())]);
    let error = error_of(list_dir(&root, None));
    assert_eq!(error.details["vouched"], true);
    assert_eq!(error.details["line"], 11);

    let (_dir, root) = dir_with(&[(LEGACY_FILE, br#"{"check": {"argv": ["make"]}}"#)]);
    assert_eq!(list_dir(&root, None).unwrap().checks[0].name, "default");
}

#[test]
fn the_directory_form_follows_no_link() {
    let (_dir, root) = dir_with(&[("elsewhere.toml", FIXTURE.as_bytes())]);
    std::fs::create_dir(root.join(".swarmops")).unwrap();
    std::os::unix::fs::symlink("../elsewhere.toml", root.join(CHECK_FILE)).unwrap();
    let error = error_of(list_dir(&root, None));
    assert_eq!(error.details["reason"], "not_a_file");
    assert_eq!(error.details["vouched"], true);

    let (_dir, root) = dir_with(&[("real/checks.toml", FIXTURE.as_bytes())]);
    std::os::unix::fs::symlink("real", root.join(".swarmops")).unwrap();
    assert_eq!(
        error_of(list_dir(&root, None)).details["reason"],
        "not_a_file"
    );

    let (_dir, root) = dir_with(&[]);
    std::fs::create_dir_all(root.join(CHECK_FILE)).unwrap();
    assert_eq!(
        error_of(list_dir(&root, None)).details["reason"],
        "not_a_file"
    );
}

#[test]
fn the_directory_form_needs_a_directory() {
    let (_dir, root) = dir_with(&[("file", b"x")]);
    for dir in [root.join("missing"), root.join("file")] {
        let error = error_of(list_dir(&dir, None));
        assert_eq!(error.code, ErrorCode::InvalidArg.as_str());
        assert_eq!(error.details["reason"], "dir");
    }
    let error = error_of(list_dir(camino::Utf8Path::new(""), None));
    assert_eq!(error.message, "--dir \"\" names no directory");
    let (_dir, root) = dir_with(&[(".swarmops", b"a file")]);
    assert_eq!(list_dir(&root, None).unwrap().checks, []);
}

/// A file the directory form cannot read is `E_IO`, named below the directory and vouched for
/// like every answer of that form.
#[test]
fn the_directory_form_s_io_error_is_vouched_for() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, root) = dir_with(&[(CHECK_FILE, FIXTURE.as_bytes())]);
    let file = root.join(CHECK_FILE);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&file).is_ok() {
        return; // A user that reads every file, such as root: nothing to refuse.
    }
    let error = error_of(list_dir(&root, None));
    assert_eq!(error.code, ErrorCode::Io.as_str());
    assert_eq!(
        error.message,
        ".swarmops/checks.toml cannot be read: permission denied"
    );
    assert_eq!(
        Value::Object(error.details),
        json!({"path": ".swarmops/checks.toml", "vouched": true})
    );
}

#[test]
fn the_directory_form_refuses_a_file_over_the_limit() {
    let big = vec![b'#'; usize::try_from(MAX_CHECK_FILE_BYTES).unwrap() + 1];
    let (_dir, root) = dir_with(&[(CHECK_FILE, &big)]);
    let error = error_of(list_dir(&root, None));
    assert_eq!(error.details["reason"], "too_large");
    assert_eq!(error.details["bytes"], MAX_CHECK_FILE_BYTES + 1);
    assert!(!error.message.contains(root.as_str()), "{}", error.message);
}

// The round trip.

/// What [`definition`] gives: an argv, a dir, a timeout, and the patterns of the inputs.
type Written = (Vec<String>, String, u64, std::collections::BTreeSet<String>);

/// A check's definition that version 1 takes, with up to three inputs or none.
fn definition() -> impl Strategy<Value = Written> {
    let arg = "[ -~]{0,12}";
    let argv = ("[a-z./][ -~]{0,8}", proptest::collection::vec(arg, 0..4)).prop_map(
        |(program, mut rest)| {
            rest.insert(0, program);
            rest
        },
    );
    let dir = prop_oneof![Just(".".to_owned()), "[a-z]{1,4}(/[a-z0-9_]{1,4}){0,2}",];
    let pattern = "[a-z]{1,3}(/([a-z]{1,3}|\\*)){0,2}(/\\*\\*)?";
    let inputs = proptest::collection::btree_set(pattern, 0..4);
    (argv, dir, 1..=MAX_CHECK_TIMEOUT_S, inputs)
}

proptest! {
    /// Definitions written with `toml`'s own writer read back as the same checks, sorted, with
    /// the same digests; their inputs, written last first, read back sorted.
    #[test]
    fn written_checks_read_back(
        defs in proptest::collection::btree_map("[a-z0-9][a-z0-9_-]{0,10}", definition(), 0..6)
    ) {
        let mut table = toml::Table::new();
        table.insert("version".to_owned(), toml::Value::Integer(1));
        let mut all = toml::Table::new();
        for (name, (argv, dir, timeout_s, inputs)) in &defs {
            let mut one = toml::Table::new();
            let argv = argv.iter().cloned().map(toml::Value::String).collect();
            one.insert("argv".to_owned(), toml::Value::Array(argv));
            one.insert("dir".to_owned(), toml::Value::String(dir.clone()));
            one.insert(
                "timeout_s".to_owned(),
                toml::Value::Integer(i64::try_from(*timeout_s).unwrap()),
            );
            if !inputs.is_empty() {
                let patterns = inputs.iter().rev().cloned().map(toml::Value::String).collect();
                one.insert("inputs".to_owned(), toml::Value::Array(patterns));
            }
            all.insert(name.clone(), toml::Value::Table(one));
        }
        table.insert("check".to_owned(), toml::Value::Table(all));
        let text = toml::to_string(&table).unwrap();

        let read = checks(&text);
        prop_assert_eq!(read.len(), defs.len());
        for (check, (name, (argv, dir, timeout_s, inputs))) in read.iter().zip(&defs) {
            prop_assert_eq!(&check.name, name);
            prop_assert_eq!(&check.argv, argv);
            prop_assert_eq!(&check.dir, dir);
            prop_assert_eq!(check.timeout_s, *timeout_s);
            let sorted: Vec<String> = inputs.iter().cloned().collect();
            prop_assert_eq!(&check.inputs, &sorted);
            let fresh = digest::definition(&digest::Definition {
                argv,
                dir,
                timeout_s: *timeout_s,
                reports: &[],
                inputs: &sorted,
                needs: &[],
                always: false,
            });
            prop_assert_eq!(check.definition_digest(), fresh);
        }
    }
}

proptest! {
    /// The line index, found once, gives every offset the line a count from the file's start
    /// gives, an offset past the end included.
    #[test]
    fn the_line_index_counts_as_line_of(
        bytes in proptest::collection::vec(prop_oneof![Just(b'\n'), any::<u8>()], 0..64)
    ) {
        let lines = file::Lines::of(&bytes);
        for at in 0..=bytes.len() + 1 {
            prop_assert_eq!(lines.line(at), crate::error::line_of(&bytes, at), "at {}", at);
        }
    }
}

/// Nesting past the reader's depth is a syntax refusal, never a crash. Arrays and inline tables
/// name their line; dotted keys, which the parser gives no span for, name none.
#[test]
fn deep_nesting_is_refused() {
    for depth in [1_000, 100_000] {
        let arrays = format!(
            "version = 1\nx = {}{}\n",
            "[".repeat(depth),
            "]".repeat(depth)
        );
        refuses(&arrays, Reason::Syntax, Some(2), None);
        let tables = format!(
            "version = 1\nx = {}1{}\n",
            "{a=".repeat(depth),
            "}".repeat(depth)
        );
        refuses(&tables, Reason::Syntax, Some(2), None);
    }
    let keys = format!("version = 1\n{}a = 1\n", "a.".repeat(300_000));
    refuses(&keys, Reason::Syntax, None, None);
}

// The keys of a tree's checks (M32-1).

/// The checks of a file of the tables `(name, body)`, each body after the check's argv.
fn file_of(tables: &[(&str, &str)]) -> Vec<Check> {
    let mut text = "version = 1\n".to_owned();
    for (name, body) in tables {
        writeln!(text, "[check.{name}]\nargv = [\"{name}\"]\n{body}").unwrap();
    }
    checks(&text)
}

/// The keys of `wanted` in the tree of main of `ops`.
#[track_caller]
fn keys_at(
    ops: &LocalOps,
    checks: &[Check],
    wanted: &[&str],
) -> std::collections::BTreeMap<String, key::Keyed> {
    key::keys_of(ops, "main", checks, wanted).unwrap()
}

#[test]
fn key_ignores_paths_outside_inputs() {
    let file = file_of(&[("a", "inputs = [\"src/**\"]")]);
    let key_of = |src: &str, docs: &str| {
        let (_dir, ops) = store_with(&[
            ("src/x.rs", src, ModeInput::File),
            ("docs/d.md", docs, ModeInput::File),
        ]);
        keys_at(&ops, &file, &["a"])["a"]
    };
    let base = key_of("1", "a");
    assert_eq!(key_of("1", "b"), base, "a change outside the inputs");
    assert_ne!(key_of("2", "a").key, base.key, "a change inside them");
    assert_ne!(key_of("2", "a").inputs, base.inputs);
}

#[test]
fn key_changes_with_definition_not_with_stages_or_group() {
    let (_dir, ops) = store_with(&[("src/x.rs", "1", ModeInput::File)]);
    let key_of = |argv: &str, body: &str| {
        let text = one(
            "a",
            &format!("argv = [{argv}]\ninputs = [\"src/**\"]\n{body}"),
        );
        keys_at(&ops, &checks(&text), &["a"])["a"].key
    };
    let base = key_of("\"x\"", "");
    assert_ne!(key_of("\"y\"", ""), base, "the definition");
    assert_ne!(key_of("\"x\"", "timeout_s = 60"), base, "the definition");
    assert_eq!(
        key_of("\"x\"", "stages = [\"manual\", \"after-land\"]"),
        base
    );
    let group = "group = { name = \"heavy\", scope = \"host\" }";
    assert_eq!(key_of("\"x\"", group), base);
}

/// T (`tests/**`) needs `build` (`src/**`): a change under `src` is a change of T's key, one
/// under `docs` of neither.
#[test]
fn key_changes_when_a_needed_checks_inputs_change() {
    let file = file_of(&[
        ("build", "inputs = [\"src/**\"]"),
        ("t", "inputs = [\"tests/**\"]\nneeds = [\"build\"]"),
    ]);
    let keys_with = |src: &str, tests: &str, docs: &str| {
        let (_dir, ops) = store_with(&[
            ("src/x.rs", src, ModeInput::File),
            ("tests/t.rs", tests, ModeInput::File),
            ("docs/d.md", docs, ModeInput::File),
        ]);
        keys_at(&ops, &file, &["t"])
    };
    let base = keys_with("1", "1", "1");
    assert_eq!(base.len(), 2, "t and the build it needs: {base:?}");
    let t = base["t"];
    assert_eq!(keys_with("1", "1", "2")["t"], t);
    let src = keys_with("2", "1", "1");
    assert_ne!(src["t"].key, t.key, "t's key holds build's");
    assert_eq!(src["t"].inputs, t.inputs, "what t reads is the same");
    assert_ne!(src["build"].key, base["build"].key);
    let tests = keys_with("1", "2", "1");
    assert_ne!(tests["t"].key, t.key);
    assert_eq!(tests["build"], base["build"]);
}

#[test]
fn no_inputs_key_as_whole_tree() {
    let (_dir, ops) = store_with(&[("src/x.rs", "1", ModeInput::File)]);
    let file = file_of(&[("a", "")]);
    let keyed = keys_at(&ops, &file, &["a"])["a"];
    let root = ops.show(swarmops_api::ShowReq::new("main")).unwrap().root;
    let whole = swarmops_core::CheckInputs::Whole {
        tree: swarmops_core::ObjectId::from_hex(&root).unwrap().0,
    };
    assert_eq!(
        keyed.inputs,
        swarmops_core::input_digest_v1(&whole).unwrap()
    );
}

/// A tree of entries held in memory, all at its root.
struct Flat(Vec<inputs::Entry>);

impl inputs::Tree for Flat {
    fn list(&self, dir: Option<&str>) -> Result<Vec<inputs::Entry>, OpError> {
        Ok(if dir.is_none() {
            self.0.clone()
        } else {
            Vec::new()
        })
    }
}

#[test]
fn truncated_inputs_key_as_whole_tree() {
    let id = "01".repeat(32);
    let entry = |n: usize| {
        let mut entry = inputs::Entry::new(format!("f{n:06}"), swarmops_api::EntryKindOut::File);
        entry.id = Some(id.clone());
        entry
    };
    let whole =
        swarmops_core::input_digest_v1(&swarmops_core::CheckInputs::Whole { tree: [7; 32] })
            .unwrap();
    let file = file_of(&[("a", "inputs = [\"**\"]")]);
    let keyed = |count: usize| {
        let tree = Flat((0..count).map(entry).collect());
        key::keys_in(&tree, [7; 32], &file, &["a"]).unwrap()["a"]
    };
    // The most the recipe lists is listed; one more is the whole tree.
    assert_ne!(keyed(100_000).inputs, whole);
    assert_eq!(keyed(100_001).inputs, whole);
}

#[test]
fn need_outside_the_file_is_check_file_error() {
    let (_dir, ops) = store_with(&[]);
    let file = file_of(&[("a", "needs = [\"ghost\"]"), ("b", "")]);
    let error = error_of(key::keys_of(&ops, "main", &file, &["a"]));
    assert_eq!(error.code, ErrorCode::CheckFile.as_str());
    assert_eq!(error.details["reason"], "need");
    assert_eq!(error.details["check"], "a");
    assert_eq!(error.details["need"], "ghost");
    // The checks that need nothing missing are keyed.
    assert_eq!(keys_at(&ops, &file, &["b"]).len(), 1);
}

/// A tree that counts the times its root is listed: once for each resolution that walks.
struct Counted<'t> {
    /// The tree.
    tree: &'t dyn inputs::Tree,
    /// The root listings.
    roots: std::cell::Cell<usize>,
}

impl inputs::Tree for Counted<'_> {
    fn list(&self, dir: Option<&str>) -> Result<Vec<inputs::Entry>, OpError> {
        if dir.is_none() {
            self.roots.set(self.roots.get() + 1);
        }
        self.tree.list(dir)
    }
}

#[test]
fn each_check_resolved_once_per_call() {
    let file = file_of(&[
        ("build", "inputs = [\"src/**\"]"),
        ("a", "inputs = [\"a/**\"]\nneeds = [\"build\"]"),
        ("b", "inputs = [\"b/**\"]\nneeds = [\"build\"]"),
        ("c", "inputs = [\"c/**\"]\nneeds = [\"build\"]"),
    ]);
    let tree = Flat(Vec::new());
    let counted = Counted {
        tree: &tree,
        roots: std::cell::Cell::new(0),
    };
    let keys = key::keys_in(&counted, [7; 32], &file, &["a", "b", "c"]).unwrap();
    assert_eq!(keys.len(), 4);
    assert_eq!(counted.roots.get(), 4, "build once, not once per check");
}

/// A wanted name that is no check of the file is the caller's error (`E_INVALID_ARG`,
/// `no_such_check`), decided before any key is made: the tree is never read, even for a wanted
/// check named before it.
#[test]
fn an_unknown_wanted_check_is_the_callers_error_before_any_key() {
    let file = file_of(&[("build", "inputs = [\"src/**\"]")]);
    let tree = Flat(Vec::new());
    let counted = Counted {
        tree: &tree,
        roots: std::cell::Cell::new(0),
    };
    let error = error_of(key::keys_in(&counted, [7; 32], &file, &["build", "ghost"]));
    assert_eq!(error.code, ErrorCode::InvalidArg.as_str());
    assert_eq!(error.details["reason"], "no_such_check");
    assert_eq!(error.details["check"], "ghost");
    assert_eq!(counted.roots.get(), 0, "no key made");
}

/// A cycle of needs that got past the file's reader is an internal error, never a stack
/// overflow: the keyer keeps the checks it is in the middle of.
#[test]
fn a_cycle_of_needs_is_an_internal_error() {
    let mut a = check("a", &["a"], ".", 60);
    a.needs = vec!["b".to_owned()];
    let mut b = check("b", &["b"], ".", 60);
    b.needs = vec!["a".to_owned()];
    let mut c = check("c", &["c"], ".", 60);
    c.needs = vec!["c".to_owned()];
    let tree = Flat(Vec::new());
    for (table, wanted) in [(vec![a, b], "a"), (vec![c], "c")] {
        let error = error_of(key::keys_in(&tree, [7; 32], &table, &[wanted]));
        assert_eq!(error.code, ErrorCode::Internal.as_str(), "{wanted}");
        assert!(error.message.contains("cycle"), "{}", error.message);
    }
}

/// An empty check name, `[check.""]`, is refused at parse (`name`): no key is ever made of it.
#[test]
fn an_empty_check_name_is_refused() {
    refuses(
        "version = 1\n[check.\"\"]\nargv = [\"x\"]\n",
        Reason::Name,
        Some(2),
        Some("check.\"\""),
    );
}
