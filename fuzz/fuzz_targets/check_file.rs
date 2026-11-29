//! The check file's reader (M30-1) never panics, refuses only for a reason of its closed set at a
//! line the input has, and reads back what it accepted. The first input byte picks the reader,
//! the rest is the file:
//!
//! ```text
//! even ─▶ check::parse(.swarmops/checks.toml)   odd ─▶ check::parse_legacy(workspaces.json)
//! accepted: names unique, sorted, of the grammar; argv, dir and timeout_s inside their rules;
//!           stages (M30-6) never empty, known, none twice, in their own order; reports (M31-5)
//!           at most 16, junit or sarif, repository paths, none twice, listed in order; inputs
//!           (M30-3) at most 256, sorted, none twice, each a pattern its own reader takes; needs
//!           (M30-7) at most 32, sorted, none twice, each of the name grammar, none the check
//!           itself, and no circle among those that name a check of the file; group (M31-8) none or
//!           a name of the grammar, scope host and a wait_s of at most 86,400, listed as read and
//!           no part of the digest; each digest the one its definition gives; written back by
//!           this target as TOML, read as the same checks
//! refused:  E_CHECK_FILE, a known reason, a line from 1 to the input's lines + 1, a message
//!           of one line and at most 512 bytes
//! ```
#![no_main]

use std::fmt::Write as _;

use libfuzzer_sys::fuzz_target;
use swarmops_api::{CheckGroupScope, CheckReportFormat, CheckStage};
use swarmops_ops::check::{
    self, CHECK_FILE, Check, LEGACY_CHECK, LEGACY_FILE, MAX_ARGV_BYTES, MAX_ARGV_ITEMS,
    MAX_CHECK_INPUTS, MAX_CHECK_NAME_BYTES, MAX_CHECK_NEEDS, MAX_CHECK_REPORTS,
    MAX_CHECK_TIMEOUT_S, MAX_CHECKS, MAX_GROUP_WAIT_S, MAX_INPUT_PATTERN_BYTES, ROOT_DIR, Reason,
    Refusal, inputs,
};

fuzz_target!(|data: &[u8]| {
    let Some((&reader, file)) = data.split_first() else {
        return;
    };
    if reader % 2 == 0 {
        match check::parse(file) {
            Ok(read) => {
                assert_eq!(read.version, 1);
                accepted(&read.checks);
                round_trip(&read.checks);
            }
            Err(refusal) => refused(&refusal, file, CHECK_FILE),
        }
        return;
    }
    match check::parse_legacy(file) {
        Ok(Some(default)) => {
            assert_eq!(default.name, LEGACY_CHECK);
            assert_eq!(default.line, None);
            assert_eq!(default.stages, [CheckStage::BeforeLand]);
            assert!(default.reports.is_empty(), "{default:?}");
            assert!(default.inputs.is_empty(), "{default:?}");
            assert!(default.needs.is_empty() && !default.always, "{default:?}");
            assert!(default.group.is_none(), "{default:?}");
            accepted(std::slice::from_ref(&default));
        }
        Ok(None) => {}
        Err(refusal) => refused(&refusal, file, LEGACY_FILE),
    }
});

/// `checks` keep version 1's rules, and each digest is its definition's.
fn accepted(checks: &[Check]) {
    assert!(checks.len() <= MAX_CHECKS, "{}", checks.len());
    for pair in checks.windows(2) {
        assert!(pair[0].name < pair[1].name, "{pair:?}");
    }
    assert!(no_circle(checks), "{checks:?}");
    for check in checks {
        let name = check.name.as_bytes();
        assert!(
            !name.is_empty() && name.len() <= MAX_CHECK_NAME_BYTES,
            "{check:?}"
        );
        assert!(
            name[0].is_ascii_lowercase() || name[0].is_ascii_digit(),
            "{check:?}"
        );
        let allowed = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(b);
        assert!(name.iter().all(allowed), "{check:?}");

        assert!(
            !check.argv.is_empty() && check.argv.len() <= MAX_ARGV_ITEMS,
            "{check:?}"
        );
        assert!(!check.argv[0].is_empty(), "{check:?}");
        let bytes: usize = check.argv.iter().map(String::len).sum();
        assert!(bytes as u64 <= MAX_ARGV_BYTES, "{check:?}");
        assert!(
            check.argv.iter().all(|arg| !arg.contains('\0')),
            "{check:?}"
        );

        let dir_ok =
            check.dir == ROOT_DIR || swarmops_core::RepoPath::new(check.dir.as_str()).is_ok();
        assert!(dir_ok, "{check:?}");
        assert!(
            (1..=MAX_CHECK_TIMEOUT_S).contains(&check.timeout_s),
            "{check:?}"
        );

        assert!(
            !check.stages.is_empty() && check.stages.len() <= CheckStage::ALL.len(),
            "{check:?}"
        );
        for pair in check.stages.windows(2) {
            assert!(pair[0] < pair[1], "{check:?}");
        }
        assert!(
            check.stages.iter().all(|s| CheckStage::ALL.contains(s)),
            "{check:?}"
        );
        assert_eq!(check.out().stages, check.stages);

        assert!(check.reports.len() <= MAX_CHECK_REPORTS, "{check:?}");
        for (at, report) in check.reports.iter().enumerate() {
            assert!(
                CheckReportFormat::DECLARED.contains(&report.format),
                "{check:?}"
            );
            assert!(
                swarmops_core::RepoPath::new(report.path.as_str()).is_ok(),
                "{check:?}"
            );
            assert!(
                check.reports[..at].iter().all(|r| r.path != report.path),
                "{check:?}"
            );
        }
        let out = check.out();
        let listed: Vec<(CheckReportFormat, &str)> = (out.reports.iter())
            .map(|r| (r.format, r.path.as_str()))
            .collect();
        let declared: Vec<(CheckReportFormat, &str)> = (check.reports.iter())
            .map(|r| (r.format, r.path.as_str()))
            .collect();
        assert_eq!(listed, declared);

        assert!(check.inputs.len() <= MAX_CHECK_INPUTS, "{check:?}");
        for pair in check.inputs.windows(2) {
            assert!(pair[0] < pair[1], "{check:?}");
        }
        assert!(
            (check.inputs.iter()).all(|pattern| pattern.len() <= MAX_INPUT_PATTERN_BYTES),
            "{check:?}"
        );
        let read = inputs::parse(&check.inputs).unwrap_or_else(|e| panic!("{check:?}: {e:?}"));
        assert_eq!(read.len(), check.inputs.len(), "{check:?}");
        assert_eq!(out.inputs, check.inputs);

        assert!(check.needs.len() <= MAX_CHECK_NEEDS, "{check:?}");
        for pair in check.needs.windows(2) {
            assert!(pair[0] < pair[1], "{check:?}");
        }
        for need in &check.needs {
            assert!(need != &check.name, "{check:?}");
            assert!(
                !need.is_empty() && need.len() <= MAX_CHECK_NAME_BYTES,
                "{check:?}"
            );
            let first = need.as_bytes()[0];
            assert!(
                first.is_ascii_lowercase() || first.is_ascii_digit(),
                "{check:?}"
            );
            let allowed =
                |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(b);
            assert!(need.bytes().all(|b| allowed(&b)), "{check:?}");
        }
        assert_eq!(out.needs, check.needs);
        assert_eq!(out.always, check.always);

        // A group is a name of the grammar, the host's scope and a wait within its bound; it is
        // listed as read, and no part of the digest.
        let listed = out
            .group
            .as_ref()
            .map(|g| (g.name.as_str(), g.scope, g.wait_s));
        let read = (check.group.as_ref()).map(|g| (g.name.as_str(), g.scope, g.wait_s));
        assert_eq!(listed, read, "{check:?}");
        if let Some(group) = &check.group {
            let first = group.name.as_bytes().first().copied().unwrap_or(b'-');
            assert!(
                (1..=MAX_CHECK_NAME_BYTES).contains(&group.name.len())
                    && (first.is_ascii_lowercase() || first.is_ascii_digit())
                    && group.name.bytes().all(|b| allowed(&b)),
                "{check:?}"
            );
            assert_eq!(group.scope, CheckGroupScope::Host, "{check:?}");
            assert!(group.wait_s <= MAX_GROUP_WAIT_S, "{check:?}");
            let mut ungrouped = Check::clone(check);
            ungrouped.group = None;
            assert_eq!(
                ungrouped.definition_digest(),
                check.definition_digest(),
                "{check:?}"
            );
        }

        let same = Check::clone(check);
        assert_eq!(same.definition_digest(), check.definition_digest());
        assert_eq!(check.definition_digest().len(), 64, "{check:?}");
        assert_eq!(check.out().definition_digest, check.definition_digest());
    }
}

/// `checks`, written as a version 1 file by this target's own writer, read back as the same
/// checks and digests (the lines aside).
fn round_trip(checks: &[Check]) {
    let mut text = String::from("version = 1\n");
    for check in checks {
        let _ = writeln!(text, "\n[check.{}]", check.name);
        let argv: Vec<String> = check.argv.iter().map(|arg| basic(arg)).collect();
        let _ = writeln!(text, "argv = [{}]", argv.join(", "));
        let _ = writeln!(text, "dir = {}", basic(&check.dir));
        let _ = writeln!(text, "timeout_s = {}", check.timeout_s);
        let stages: Vec<String> = check.stages.iter().map(|s| basic(s.as_str())).collect();
        let _ = writeln!(text, "stages = [{}]", stages.join(", "));
        if !check.reports.is_empty() {
            let reports: Vec<String> = (check.reports.iter())
                .map(|r| {
                    let (format, path) = (basic(r.format.as_str()), basic(&r.path));
                    format!("{{ format = {format}, path = {path} }}")
                })
                .collect();
            let _ = writeln!(text, "reports = [{}]", reports.join(", "));
        }
        if !check.inputs.is_empty() {
            let patterns: Vec<String> = check.inputs.iter().map(|p| basic(p)).collect();
            let _ = writeln!(text, "inputs = [{}]", patterns.join(", "));
        }
        if !check.needs.is_empty() {
            let needs: Vec<String> = check.needs.iter().map(|n| basic(n)).collect();
            let _ = writeln!(text, "needs = [{}]", needs.join(", "));
        }
        if check.always {
            let _ = writeln!(text, "always = true");
        }
        if let Some(group) = &check.group {
            let (name, scope) = (basic(&group.name), basic(group.scope.as_str()));
            let wait_s = group.wait_s;
            let _ = writeln!(
                text,
                "group = {{ name = {name}, scope = {scope}, wait_s = {wait_s} }}"
            );
        }
    }
    let again = check::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
    assert_eq!(again.checks.len(), checks.len(), "{text:?}");
    for (read, check) in again.checks.iter().zip(checks) {
        assert_eq!(
            (&read.name, &read.argv, &read.dir, read.timeout_s),
            (&check.name, &check.argv, &check.dir, check.timeout_s),
            "{text:?}"
        );
        assert_eq!(read.stages, check.stages, "{text:?}");
        assert_eq!(read.reports, check.reports, "{text:?}");
        assert_eq!(read.inputs, check.inputs, "{text:?}");
        assert_eq!(
            (&read.needs, read.always),
            (&check.needs, check.always),
            "{text:?}"
        );
        assert_eq!(read.group, check.group, "{text:?}");
        assert_eq!(read.definition_digest(), check.definition_digest());
    }
}

/// Whether the needs of `checks`, as far as they name a check of the list, lead back to none: by
/// repeatedly taking out the checks whose needs are all taken out.
fn no_circle(checks: &[Check]) -> bool {
    let mut left: Vec<&Check> = checks.iter().collect();
    loop {
        let before = left.len();
        let names: Vec<&str> = left.iter().map(|check| check.name.as_str()).collect();
        left.retain(|check| {
            check
                .needs
                .iter()
                .any(|need| names.contains(&need.as_str()))
        });
        if left.len() == before {
            return left.is_empty();
        }
    }
}

/// `value` as a TOML basic string: quoted, with `"`, `\` and every control character escaped.
fn basic(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `refusal` of `file` (`bytes`): a reason of the closed set, a line the input has, and the
/// error it makes `E_CHECK_FILE`, exit 1.
fn refused(refusal: &Refusal, bytes: &[u8], file: &str) {
    assert_eq!(refusal.file, file);
    assert!(Reason::ALL.contains(&refusal.reason), "{refusal:?}");
    let lines = bytes.iter().filter(|&&b| b == b'\n').count() as u64 + 1;
    if let Some(line) = refusal.line {
        assert!(
            (1..=lines + 1).contains(&line),
            "{refusal:?} in {lines} lines"
        );
    }
    let error = refusal.clone().into_error(true);
    assert_eq!(error.code, "E_CHECK_FILE");
    assert_eq!((error.exit, error.retryable), (1, false));
    assert!(!error.message.contains('\n'), "{error:?}");
    assert!(error.message.len() <= 512, "{} bytes", error.message.len());
    assert_eq!(error.details["reason"], refusal.reason.as_str());
    assert_eq!(error.details["vouched"], true);
}
