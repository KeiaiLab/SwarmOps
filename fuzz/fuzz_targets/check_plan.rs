//! The plan of a change's checks (M30-4, M30-5): two check files and a list of changed paths, as
//! strangers write them, never panic, and give each check one state and one reason of the closed
//! sets, and a check marked `not_applicable` has an unchanged definition and no changed input.
//! The input is:
//!
//! ```text
//! <flags: bits 0 to 6 a stage's place from 1, none for 0; bit 7 a target that does not read>
//! <the target's check file> 0x1f <the candidate's check file> 0x1f <the changed paths, lines>
//!
//! run             input_changed | whole_tree | definition_changed | widened | needed (a check
//!                 that runs needs it, and `needed_by` names the first of those by name)
//! not_applicable  no_input_changed, only when the target's file reads, the check's definition
//!                 and the stage are the target's, the plan is not widened, and no changed path
//!                 is one of its inputs (or it has none, and no path changed)
//! removed         the target's checks of the stage that the candidate's file does not define
//! ```
#![no_main]

use libfuzzer_sys::fuzz_target;
use swarmops_api::{CheckPlanReason, CheckPlanState, CheckStage};
use swarmops_ops::check::inputs;
use swarmops_ops::check::parse;
use swarmops_ops::check::plan::{Changed, ChangedFile, Target, decide};

fuzz_target!(|data: &[u8]| {
    // 1. The parts: the flags, two files that read, and the list.
    let Some((flags, rest)) = data.split_first() else {
        return;
    };
    let mut parts = rest.splitn(3, |byte| *byte == 0x1f);
    let (old, new, list) = (parts.next(), parts.next(), parts.next());
    let (Ok(old), Ok(new)) = (
        parse(old.unwrap_or_default()),
        parse(new.unwrap_or_default()),
    ) else {
        return;
    };
    let changed = Changed::from_parts(&[], Some(ChangedFile::new(list.unwrap_or_default())));
    let place = usize::from(flags & 0x7f);
    let stage = place
        .checked_sub(1)
        .and_then(|at| CheckStage::ALL.get(at).copied());
    let unreadable = flags & 0x80 != 0;
    let target = if unreadable {
        Target::Unreadable
    } else {
        Target::Checks(&old.checks)
    };

    // 2. The plan: sorted, one pair of the closed sets each.
    let decided = decide(target, &new.checks, &changed, stage, &[]);
    assert!(
        decided
            .checks
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name),
        "sorted by name"
    );
    for out in &decided.checks {
        let allowed = matches!(
            (out.state, out.reason),
            (
                CheckPlanState::Run,
                CheckPlanReason::InputChanged
                    | CheckPlanReason::WholeTree
                    | CheckPlanReason::DefinitionChanged
                    | CheckPlanReason::Widened
                    | CheckPlanReason::Needed
            ) | (
                CheckPlanState::NotApplicable,
                CheckPlanReason::NoInputChanged
            )
        );
        assert!(allowed, "{:?} {:?}", out.state, out.reason);
        assert_eq!(
            out.needed_by.is_some(),
            out.reason == CheckPlanReason::Needed
        );
        if let Some(by) = &out.needed_by {
            let first = (decided.checks.iter())
                .filter(|d| d.state == CheckPlanState::Run && d.needs.contains(&out.name))
                .map(|d| &d.name)
                .min();
            assert_eq!(first, Some(by), "{:?}", out.name);
        }
        if out.state == CheckPlanState::Run {
            continue;
        }

        // 3. Not applicable: the target's definition, no widening, no changed input.
        assert!(!unreadable && changed.widened.is_none(), "{:?}", out.name);
        let check = new.checks.iter().find(|c| c.name == out.name).unwrap();
        let before = old.checks.iter().find(|c| c.name == out.name).unwrap();
        assert_eq!(check.definition_digest(), before.definition_digest());
        match stage {
            Some(stage) => assert!(before.is_of(stage)),
            None => assert_eq!(check.stages, before.stages),
        }
        let paths = changed.paths.as_deref().unwrap_or_default();
        let reads = inputs::parse(&check.inputs).unwrap();
        if check.inputs.is_empty() {
            assert!(paths.is_empty(), "{paths:?}");
        } else {
            assert!(!paths.iter().any(|path| reads.matches(path)), "{paths:?}");
        }
    }

    // 4. Removed: what the target defines of the stage and the candidate's file does not.
    let of_stage = |name: &String, checks: &[swarmops_ops::check::Check]| {
        checks
            .iter()
            .any(|c| &c.name == name && stage.is_none_or(|s| c.is_of(s)))
    };
    for name in &decided.removed {
        assert!(
            of_stage(name, &old.checks) && !of_stage(name, &new.checks),
            "{name}"
        );
    }
    if unreadable {
        assert!(decided.removed.is_empty(), "{:?}", decided.removed);
    }
});
