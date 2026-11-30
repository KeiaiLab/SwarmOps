//! `rules.toml`'s reader: the file's keys and defaults, which table decides, and each refusal
//! with its line and no host path.

use camino::Utf8PathBuf;
use swarmops_api::{CheckStage, ErrorCode, OpError};
use swarmops_testkit::fs::RecordingFs;

use super::{DefinitionChange, MAX_RULES_BYTES, Rules, parse};
use crate::LocalOps;

/// A fresh store, its root, and the directory that holds it.
fn store() -> (tempfile::TempDir, Utf8PathBuf, LocalOps) {
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
    let (ops, _) = LocalOps::init(&root, "test").unwrap();
    (dir, root, ops)
}

/// What the store's rules.toml `text` gives.
fn load(text: &str) -> Result<Option<Rules>, OpError> {
    let (_dir, root, ops) = store();
    std::fs::write(root.join("rules.toml"), text).unwrap();
    Rules::load(&ops)
}

/// `error` is `rules_file_invalid` at `line` and names no host path.
fn assert_invalid(error: &OpError, line: u64) {
    assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
    assert_eq!(error.details["reason"], "rules_file_invalid", "{error:?}");
    assert_eq!(error.details["line"], line, "{error:?}");
    assert!(error.message.starts_with("rules.toml "), "{error:?}");
    assert!(
        error.message.ends_with(&format!("(line {line})")),
        "{error:?}"
    );
    assert_no_path(error);
}

/// Nothing `error` says holds a host path: an absolute one, or the temp directory's.
fn assert_no_path(error: &OpError) {
    let text = serde_json::to_string(error).unwrap();
    let tmp = std::env::temp_dir();
    assert!(!text.contains(tmp.to_str().unwrap()), "{text}");
    assert!(!text.contains("/store"), "{text}");
}

#[test]
fn minimal_file_parses() {
    let rules = load("version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"tests\"]\n")
        .unwrap()
        .unwrap();
    let rule = rules.rule("main").expect("a rule");
    assert_eq!(rule.stage, CheckStage::BeforeLand);
    assert_eq!(rule.require, ["tests"]);
    assert_eq!(rule.definition_change, DefinitionChange::Refuse);
    assert!(rules.rule("other").is_none());

    // Every key given.
    let full = "version = 1\n[[target]]\nref = [\"main\", \"release/*\"]\nstage = \"after-land\"\n\
                require = [\"tests\", \"github/lint\"]\ndefinition_change = \"allow\"\n";
    let rules = load(full).unwrap().unwrap();
    let rule = rules.rule("release/1").expect("a rule");
    assert_eq!(rule.stage, CheckStage::AfterLand);
    assert_eq!(rule.require, ["tests", "github/lint"]);
    assert_eq!(rule.definition_change, DefinitionChange::Allow);

    // No target at all is a file that names nothing.
    let none = load("version = 1\n").unwrap().unwrap();
    assert!(none.rule("main").is_none());
}

#[test]
fn first_matching_table_decides() {
    let text = "version = 1\n\
        [[target]]\nref = [\"release/*\"]\nrequire = [\"a\"]\n\
        [[target]]\nref = [\"release/1\", \"main\"]\nrequire = [\"b\"]\n";
    let rules = load(text).unwrap().unwrap();
    assert_eq!(rules.rule("release/1").unwrap().require, ["a"]);
    assert_eq!(rules.rule("main").unwrap().require, ["b"]);
    assert!(rules.rule("topic").is_none());
}

#[test]
fn no_file_marks_nothing() {
    let (_dir, root, _ops) = store();
    let (fs, calls) = RecordingFs::new();
    let ops = LocalOps::open_on(&root, fs);
    calls();
    assert_eq!(Rules::load(&ops).unwrap(), None);
    // The absence was decided by looking at the path alone: nothing was measured or read, so
    // dropping the look would show here as a read of a file that is not there.
    let calls = calls();
    assert!(calls.iter().all(|c| !c.contains("rules.toml")), "{calls:?}");

    // A file there is read; the same store without it is no rules again.
    std::fs::write(root.join("rules.toml"), "version = 1\n").unwrap();
    assert!(Rules::load(&ops).unwrap().is_some());
    std::fs::remove_file(root.join("rules.toml")).unwrap();
    assert_eq!(Rules::load(&ops).unwrap(), None);
}

/// `error` is the store's I/O refusal of a file that is there and does not read, never a pass.
fn assert_unreadable(error: &OpError) {
    let codes = [ErrorCode::Io.as_str(), ErrorCode::StoreCorrupt.as_str()];
    assert!(codes.contains(&error.code.as_str()), "{error:?}");
    assert_eq!(error.details["store_file"], "rules.toml", "{error:?}");
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_not_no_rules() {
    let (_dir, root, ops) = store();
    std::os::unix::fs::symlink("nowhere", root.join("rules.toml")).unwrap();
    assert_unreadable(&Rules::load(&ops).unwrap_err());

    // A loop is no different.
    std::fs::remove_file(root.join("rules.toml")).unwrap();
    std::os::unix::fs::symlink("rules.toml", root.join("rules.toml")).unwrap();
    assert_unreadable(&Rules::load(&ops).unwrap_err());
}

#[test]
fn a_directory_named_rules_toml_is_not_no_rules() {
    let (_dir, root, ops) = store();
    std::fs::create_dir(root.join("rules.toml")).unwrap();
    assert_unreadable(&Rules::load(&ops).unwrap_err());
}

#[test]
#[allow(clippy::too_many_lines, reason = "one table of refusals, a case each")]
fn each_refusal_names_its_line() {
    let head = "version = 1\n[[target]]\n";
    let long_name = "n".repeat(129);
    let list = |prefix: &str| {
        (0..65)
            .map(|n| format!("\"{prefix}{n}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (many_refs, many_names) = (list("r"), list("n"));
    // (what, text, line)
    let cases: Vec<(&str, String, u64)> = vec![
        ("not toml", "version = \n".to_owned(), 1),
        (
            "version missing",
            "[[target]]\nref = [\"a\"]\nrequire = [\"b\"]\n".to_owned(),
            1,
        ),
        ("version 2", "version = 2\n".to_owned(), 1),
        ("version not a number", "version = \"1\"\n".to_owned(), 1),
        ("unknown top key", "version = 1\nextra = 1\n".to_owned(), 2),
        (
            "unknown target key",
            format!("{head}ref = [\"a\"]\nrequire = [\"b\"]\nmax_timeout_s = 60\n"),
            5,
        ),
        (
            "empty ref",
            format!("{head}ref = []\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "too many refs",
            format!("{head}ref = [{many_refs}]\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "bad pattern",
            format!("{head}ref = [\"a\", \"b//c\"]\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "tags first segment",
            format!("{head}ref = [\"tags/v1\"]\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "remote first segment",
            format!("{head}ref = [\"remote/x\"]\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "star first segment",
            format!("{head}ref = [\"*\"]\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "doublestar first segment",
            format!("{head}ref = [\"**\"]\nrequire = [\"b\"]\n"),
            3,
        ),
        (
            "stage not a stage",
            format!("{head}ref = [\"a\"]\nstage = \"soon\"\nrequire = [\"b\"]\n"),
            4,
        ),
        ("require missing", format!("{head}ref = [\"a\"]\n"), 2),
        (
            "require empty",
            format!("{head}ref = [\"a\"]\nrequire = []\n"),
            4,
        ),
        (
            "require too long",
            format!("{head}ref = [\"a\"]\nrequire = [{many_names}]\n"),
            4,
        ),
        (
            "name empty",
            format!("{head}ref = [\"a\"]\nrequire = [\"\"]\n"),
            4,
        ),
        (
            "name with a space",
            format!("{head}ref = [\"a\"]\nrequire = [\"a b\"]\n"),
            4,
        ),
        (
            "name with a control character",
            format!("{head}ref = [\"a\"]\nrequire = [\"a\\u0007\"]\n"),
            4,
        ),
        (
            "name too long",
            format!("{head}ref = [\"a\"]\nrequire = [\"{long_name}\"]\n"),
            4,
        ),
        (
            "name twice",
            format!("{head}ref = [\"a\"]\nrequire = [\n\"x\",\n\"x\"]\n"),
            6,
        ),
        (
            "definition_change another word",
            format!("{head}ref = [\"a\"]\nrequire = [\"x\"]\ndefinition_change = \"maybe\"\n"),
            5,
        ),
    ];
    for (what, text, line) in cases {
        let error = load(&text).expect_err(what);
        assert_invalid(&error, line);
        let hint = error.hint.as_deref().unwrap_or_default();
        assert!(hint.contains("rules.toml"), "{what}: {hint}");
    }

    // Not UTF-8: the line of the first bad byte.
    let error = parse(b"version = 1\n\xff").unwrap_err();
    assert_invalid(&error, 2);
}

#[test]
fn empty_require_is_invalid() {
    let error = parse(b"version = 1\n[[target]]\nref = [\"a\"]\nrequire = []\n").unwrap_err();
    assert_invalid(&error, 4);
    assert!(error.message.contains("empty require"), "{error:?}");
}

#[test]
fn duplicate_name_is_invalid() {
    let text = b"version = 1\n[[target]]\nref = [\"a\"]\nrequire = [\"x\", \"y\", \"x\"]\n";
    let error = parse(text).unwrap_err();
    assert_invalid(&error, 4);
    assert!(error.message.contains("twice"), "{error:?}");
}

#[test]
fn timeout_key_is_invalid_in_v1() {
    let text = "version = 1\n[[target]]\nref = [\"a\"]\nrequire = [\"x\"]\nmax_timeout_s = 60\n";
    let error = parse(text.as_bytes()).unwrap_err();
    assert_invalid(&error, 5);
    assert!(error.message.contains("max_timeout_s"), "{error:?}");
}

#[test]
fn tags_and_remote_refs_are_refused() {
    for first in ["tags", "remote", "*", "**"] {
        let text = format!("version = 1\n[[target]]\nref = [\"{first}\"]\nrequire = [\"x\"]\n");
        assert_invalid(&parse(text.as_bytes()).unwrap_err(), 3);
    }
    for first in ["tags/v1", "remote/origin/main", "*/x", "**/x"] {
        let text =
            format!("version = 1\n[[target]]\nref = [\"main\", \"{first}\"]\nrequire = [\"x\"]\n");
        assert_invalid(&parse(text.as_bytes()).unwrap_err(), 3);
    }
    // A name that only starts like one is fine.
    let fine = b"version = 1\n[[target]]\nref = [\"tagsy\", \"remotes/x\"]\nrequire = [\"x\"]\n";
    assert!(parse(fine).is_ok());
}

#[test]
fn over_one_mib_is_invalid_without_reading_it_whole() {
    // 1. The limit itself is read.
    let limit = usize::try_from(MAX_RULES_BYTES).unwrap();
    let mut text = "version = 1\n".to_owned();
    text.push_str(&"#".repeat(limit - text.len()));
    assert!(load(&text).is_ok());

    // 2. One byte over is refused, with no line, and the seam's whole-file read never ran.
    text.push('#');
    let (_dir, root, _ops) = store();
    std::fs::write(root.join("rules.toml"), &text).unwrap();
    let (fs, calls) = RecordingFs::new();
    let ops = LocalOps::open_on(&root, fs);
    calls();
    let error = Rules::load(&ops).unwrap_err();
    assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
    assert_eq!(error.details["reason"], "rules_file_invalid", "{error:?}");
    assert_eq!(error.details["limit"], MAX_RULES_BYTES, "{error:?}");
    assert_eq!(error.details["bytes"], MAX_RULES_BYTES + 1, "{error:?}");
    assert!(!error.details.contains_key("line"), "{error:?}");
    assert_no_path(&error);
    let calls = calls();
    assert!(!calls.contains(&"read rules.toml".to_owned()), "{calls:?}");
}

#[test]
fn a_target_pattern_named_twice_is_refused() {
    // The first table whose pattern matches decides, so a second table for the same ref (another
    // stage, say) could never apply: it is refused, at the repeated pattern's line.
    let text = "version = 1\n\
        [[target]]\nref = [\"main\"]\nrequire = [\"a\"]\n\
        [[target]]\nref = [\"release/*\", \"main\"]\nstage = \"after-land\"\nrequire = [\"b\"]\n";
    assert_invalid(&parse(text.as_bytes()).unwrap_err(), 6);

    // Patterns that merely overlap are fine: the first still decides.
    let text = "version = 1\n\
        [[target]]\nref = [\"release/*\"]\nrequire = [\"a\"]\n\
        [[target]]\nref = [\"release/1\"]\nstage = \"after-land\"\nrequire = [\"b\"]\n";
    assert!(parse(text.as_bytes()).is_ok());
}

#[test]
fn a_required_name_is_ascii_graphic_only() {
    for bad in [
        "\u{202E}lint",
        "li\u{00A0}nt",
        "lint\u{3164}",
        "a\u{FE0F}",
        "tests-\u{00E9}",
        "a b",
    ] {
        let text =
            format!("version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"ok\", \"{bad}\"]\n");
        assert_invalid(&parse(text.as_bytes()).unwrap_err(), 4);
    }
    for good in ["github/lint", "CI:build.v2"] {
        let text = format!("version = 1\n[[target]]\nref = [\"main\"]\nrequire = [\"{good}\"]\n");
        assert!(parse(text.as_bytes()).is_ok(), "{good}");
    }
}
