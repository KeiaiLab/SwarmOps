//! Shadow selection's miss rule and its tally.

use swarmops_api::CheckOutcome;

use super::*;

/// The table of a check the plan marked `not_applicable`: what each outcome counts as, `skipped`
/// and `not_run` (which leave no line) and a `not_started` word this build does not know among
/// the rows; a plan that did not say `not_applicable` counts nothing, whatever its word.
#[test]
fn a_miss_is_a_would_be_skip_with_evidence() {
    let plan = Some("not_applicable");
    // (outcome, not_started, would-be skip, miss)
    let rows: [(CheckOutcome, Option<&str>, bool, bool); 11] = [
        (CheckOutcome::Passed, None, true, false),
        (CheckOutcome::Failed, None, true, true),
        (CheckOutcome::TimedOut, None, true, true),
        (CheckOutcome::NotStarted, Some("program"), true, true),
        (CheckOutcome::NotStarted, Some("dir"), true, true),
        (CheckOutcome::NotStarted, Some("group"), true, false),
        (CheckOutcome::NotStarted, Some("log"), true, false),
        (
            CheckOutcome::NotStarted,
            Some("a_later_reason"),
            true,
            false,
        ),
        (CheckOutcome::Cancelled, None, true, false),
        (CheckOutcome::Skipped, None, true, false),
        (CheckOutcome::NotRun, None, true, false),
    ];
    for (outcome, not_started, skip, miss) in rows {
        assert_eq!(would_skip(plan), skip, "{outcome:?} {not_started:?}");
        assert_eq!(
            is_miss(plan, outcome, not_started),
            miss,
            "{outcome:?} {not_started:?}"
        );
    }
    // A `not_started` line with no reason this build can read is no miss.
    assert!(!is_miss(plan, CheckOutcome::NotStarted, None));

    // Any other plan word, or none, is neither a skip nor a miss.
    for other in [Some("run"), Some("reused"), Some("needed"), Some(""), None] {
        assert!(!would_skip(other), "{other:?}");
        for outcome in [
            CheckOutcome::Passed,
            CheckOutcome::Failed,
            CheckOutcome::TimedOut,
        ] {
            assert!(!is_miss(other, outcome, None), "{other:?} {outcome:?}");
        }
        assert!(!is_miss(other, CheckOutcome::NotStarted, Some("program")));
    }
}

/// The tally counts every line and keeps the 1,000 smallest names whatever the order the lines
/// came in, the lines of the others going to `checks_omitted`.
#[test]
fn a_tally_keeps_the_smallest_names_in_any_order() {
    let names: Vec<String> = (0..MAX_SELECTION_CHECKS + 2)
        .map(|i| format!("c{i:04}"))
        .collect();
    let tally = |order: &[&String]| {
        let mut tally = Tally::new();
        for name in order {
            // Two lines of each name, one a miss of a plan that would have skipped it.
            tally.add(name, Some("not_applicable"), CheckOutcome::Failed, None);
            tally.add(name, Some("run"), CheckOutcome::Passed, None);
        }
        tally.out()
    };
    let forward: Vec<&String> = names.iter().collect();
    let backward: Vec<&String> = names.iter().rev().collect();
    let one = tally(&forward);
    let other = tally(&backward);
    assert_eq!(one, other);
    assert_eq!(one.checks.len(), MAX_SELECTION_CHECKS);
    assert_eq!(one.checks[0].check, "c0000");
    assert_eq!(one.checks.last().unwrap().check, "c0999");
    assert_eq!(
        one.checks_omitted, 4,
        "the two lines of each of the two greatest"
    );
    assert_eq!(one.lines, 2 * (MAX_SELECTION_CHECKS as u64 + 2));
    assert_eq!(
        (one.would_skip, one.misses),
        (
            MAX_SELECTION_CHECKS as u64 + 2,
            MAX_SELECTION_CHECKS as u64 + 2
        )
    );
    assert_eq!(
        (
            one.checks[0].lines,
            one.checks[0].would_skip,
            one.checks[0].misses
        ),
        (2, 1, 1)
    );
}
