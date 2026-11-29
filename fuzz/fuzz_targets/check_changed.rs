//! The changed paths a stranger gives `check plan --dir` (M30-4): the reader of their list never
//! panics, keeps only paths that are repository paths without a control character, sorted, each
//! once, and says in the plan's widening whatever it could not read. The input is:
//!
//! ```text
//! <flags: bit 0 NUL separated, bit 1 cut> <paths as arguments, one a line> 0x01 <the file's bytes>
//!                                                    (no 0x01: no file, the rest is arguments)
//!
//! no path given at all   the changes are not known: widened as changes_unknown
//! every entry readable   known in full, no widening, the paths sorted and unique
//! an entry unreadable    left out, the plan widened (path_unreadable)
//! a file cut             the plan widened (changes_truncated), before an unreadable path
//! ```
#![no_main]

use std::collections::BTreeSet;

use libfuzzer_sys::fuzz_target;
use swarmops_api::CheckPlanWidened;
use swarmops_core::RepoPath;
use swarmops_ops::check::plan::{Changed, ChangedFile, MAX_PLAN_CHANGED_PATHS};

fuzz_target!(|data: &[u8]| {
    let Some((flags, rest)) = data.split_first() else {
        return;
    };
    let (nul, cut) = (flags & 1 == 1, flags & 2 == 2);
    let (given, file) = match rest.iter().position(|byte| *byte == 1) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let listed: Vec<String> = if given.is_empty() {
        Vec::new()
    } else {
        let text = String::from_utf8_lossy(given);
        text.split('\n').map(str::to_owned).collect()
    };
    let filed = file.map(|bytes| {
        let mut file = ChangedFile::new(bytes);
        file.nul = nul;
        file.cut = cut;
        file
    });
    let changed = Changed::from_parts(&listed, filed);

    // 1. Nothing given: not known. Given: known, every path one a plan may match.
    let Some(paths) = changed.paths.as_ref() else {
        assert!(listed.is_empty() && file.is_none(), "{listed:?}");
        assert_eq!(changed.widened, Some(CheckPlanWidened::ChangesUnknown));
        return;
    };
    assert!(paths.len() <= MAX_PLAN_CHANGED_PATHS, "{}", paths.len());
    assert!(paths.windows(2).all(|pair| pair[0] < pair[1]), "{paths:?}");
    for path in paths {
        assert!(RepoPath::new(path.as_str()).is_ok(), "{path:?}");
        assert!(!path.chars().any(char::is_control), "{path:?}");
    }

    // 2. What was given, read again here: the entries, and whether one cannot be read.
    let mut entries: Vec<Option<String>> = listed.iter().map(|e| readable(e)).collect();
    if let Some(bytes) = file {
        let separator = if nul { 0 } else { b'\n' };
        let mut parts: Vec<&[u8]> = bytes.split(|byte| *byte == separator).collect();
        if parts.last().is_some_and(|last| last.is_empty()) {
            parts.pop();
        }
        for part in parts {
            entries.push(match std::str::from_utf8(part) {
                Ok(text) if nul || !text.starts_with('"') => readable(text),
                _ => None,
            });
        }
    }
    let unreadable = entries.iter().any(Option::is_none);
    let expected: BTreeSet<String> = entries.into_iter().flatten().collect();
    assert_eq!(
        paths.iter().cloned().collect::<BTreeSet<_>>(),
        expected,
        "the paths kept"
    );

    // 3. The widening names what could not be read, the cut first.
    let cause = match (cut && file.is_some(), unreadable) {
        (true, _) => Some(CheckPlanWidened::ChangesTruncated),
        (false, true) => Some(CheckPlanWidened::PathUnreadable),
        (false, false) => None,
    };
    assert_eq!(changed.widened, cause, "{listed:?} {file:?}");
});

/// `entry` if it is a repository path with no control character.
fn readable(entry: &str) -> Option<String> {
    let fine = !entry.chars().any(char::is_control) && RepoPath::new(entry).is_ok();
    fine.then(|| entry.to_owned())
}
