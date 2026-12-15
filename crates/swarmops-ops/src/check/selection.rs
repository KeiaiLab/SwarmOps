//! Shadow selection (M31-20): what a plan said of each check of a run that ran them all, and
//! whether it was right.
//!
//! ```text
//!   check run --shadow ─ the plan, once ─▶ per check: plan, plan_reason  (Shadow)
//!        each check runs whatever the plan said; its line and result record the plan
//!   is_miss(plan, outcome, not_started) ─▶ the run's `would_skip` and `misses`, and the same
//!        rule in `check runs --selection`'s Tally over the lines of shadow runs
//! ```
//!
//! A plan that said `not_applicable` and a check that ended `failed` or `timed_out`, or did not
//! start for its program or its directory, is a miss: the plan would have hidden a failure, or a
//! check that cannot start on this tree. A held host lock, a full disk, a stop and a need that
//! failed say nothing about whether the plan was right, so none is one. The words are the lines',
//! not the API's enums, so that a line a later release wrote still counts.

use std::collections::BTreeMap;

use swarmops_api::{
    CheckOutcome, CheckPlanErrorOut, CheckPlanReason, CheckPlanResp, CheckPlanState,
    CheckSelectionCheckOut, CheckSelectionOut, OpError,
};

use super::plan::Changed;
use crate::error;

// ── Variant expansion (M30-8) ─────────────────────────────────────────────────

/// A variant dimension: a key with an ordered list of possible values.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The dimension key (e.g. `"os"`).
    pub key: String,
    /// The declared values in expansion order.
    pub values: Vec<String>,
}

impl Variant {
    /// A new variant dimension from a key and its values.
    pub fn new(key: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            key: key.into(),
            values,
        }
    }
}

/// The variant expansion declaration for a check: the value lists to expand over, explicit
/// combinations to add, combinations to exclude, an optional cap and a stop-at-first-failure
/// switch.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VariantSpec {
    /// The value lists to expand (each becomes one dimension of the Cartesian product).
    pub variants: Vec<Variant>,
    /// Explicit combination keys to add beyond the Cartesian product.
    pub extra: Vec<String>,
    /// Combination keys to exclude from the result.
    pub exclude: Vec<String>,
    /// A hard cap on the total variant count; `None` means no limit.
    pub cap: Option<usize>,
    /// When true, the first failure stops expansion and later variants are skipped.
    pub stop_at_first_failure: bool,
}

impl VariantSpec {
    /// A new, empty variant spec.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a variant dimension.
    #[must_use]
    pub fn with_variant(mut self, variant: Variant) -> Self {
        self.variants.push(variant);
        self
    }

    /// Adds an extra combination key.
    #[must_use]
    pub fn with_extra(mut self, key: impl Into<String>) -> Self {
        self.extra.push(key.into());
        self
    }

    /// Adds an exclusion key.
    #[must_use]
    pub fn with_exclude(mut self, key: impl Into<String>) -> Self {
        self.exclude.push(key.into());
        self
    }

    /// Sets the cap on total variant count.
    #[must_use]
    pub fn with_cap(mut self, cap: usize) -> Self {
        self.cap = Some(cap);
        self
    }

    /// Enables or disables stop-at-first-failure.
    #[must_use]
    pub fn with_stop_at_first_failure(mut self, stop: bool) -> Self {
        self.stop_at_first_failure = stop;
        self
    }
}

/// One expanded variant: its name and its key-value assignments.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    /// The combination name, e.g. `"os=linux/arch=x86"`.
    pub name: String,
    /// The key-value assignments in variant order.
    pub values: Vec<(String, String)>,
}

impl Expansion {
    /// Looks up the value of dimension `key`.
    pub fn value_of(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// Expands `spec` into its named variants.
///
/// The declared value lists are expanded via Cartesian product; exclusion keys remove
/// matching combinations; extra keys add combinations beyond the product; a `cap` on the
/// total count is enforced, returning an error when exceeded.
///
/// When `stop_at_first_failure` is set on the spec the flag is carried into the result so
/// that a caller can stop processing variants after the first failure.
pub fn expand(spec: &VariantSpec) -> Result<Vec<Expansion>, String> {
    // 1. Cartesian product of the value lists.
    let mut product: Vec<Vec<(String, String)>> = vec![vec![]];
    for variant in &spec.variants {
        let mut next = Vec::new();
        for prefix in &product {
            for value in &variant.values {
                let mut row = prefix.clone();
                row.push((variant.key.clone(), value.clone()));
                next.push(row);
            }
        }
        product = next;
    }

    // 2. Drop excluded combinations.
    let exclusion_set: std::collections::HashSet<&str> =
        spec.exclude.iter().map(String::as_str).collect();
    let mut product: Vec<Vec<(String, String)>> = product
        .into_iter()
        .filter(|row| {
            let key = variant_key(row);
            !exclusion_set.contains(key.as_str())
        })
        .collect();

    // 3. Add extra combinations.
    for extra in &spec.extra {
        let row: Vec<(String, String)> = extra
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                (k.to_owned(), v.to_owned())
            })
            .collect();
        product.push(row);
    }

    // 4. Enforce the cap.
    if let Some(cap) = spec.cap
        && product.len() > cap
    {
        return Err(format!(
            "variant expansion exceeds cap of {cap}: {} variants",
            product.len()
        ));
    }

    // 5. Build named expansions.
    Ok(product
        .into_iter()
        .map(|row| {
            let name = variant_key(&row);
            Expansion { name, values: row }
        })
        .collect())
}

/// Joins `k=v` pairs with `/` into one combination key string.
fn variant_key(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("/")
}

/// The most check names `check runs --selection` lists, the smallest bytewise: the lines of the
/// others are counted in `checks_omitted`.
pub const MAX_SELECTION_CHECKS: usize = 1_000;

/// The word of a plan that would have skipped a check.
const NOT_APPLICABLE: &str = "not_applicable";

/// The reasons a `not_started` check counts as a miss: its program or its directory is missing.
const MISSING: [&str; 2] = ["program", "dir"];

/// Whether the plan would have skipped the check: its `plan` word is `not_applicable`, whatever
/// became of the check. Any other word, a word a later release wrote among them, is no skip.
pub fn would_skip(plan: Option<&str>) -> bool {
    plan == Some(NOT_APPLICABLE)
}

/// Whether the check, which the plan would have skipped, shows the plan was wrong: it `failed` or
/// `timed_out`, or did not start because of its program or its directory (`not_started` with that
/// reason). Never one the plan would not have skipped; never a check a held group, a log that
/// could not be written, a stop (`cancelled`, `not_run`) or a failed need (`skipped`) kept from
/// passing, nor a `not_started` reason this build does not know.
pub fn is_miss(plan: Option<&str>, outcome: CheckOutcome, not_started: Option<&str>) -> bool {
    if !would_skip(plan) {
        return false;
    }
    match outcome {
        CheckOutcome::Failed | CheckOutcome::TimedOut => true,
        CheckOutcome::NotStarted => not_started.is_some_and(|why| MISSING.contains(&why)),
        _ => false,
    }
}

/// What the plan of a shadow run says: each selected check's state and reason, the error that
/// kept a plan from being made, and the changed paths the plan was made from.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Shadow {
    /// Each check's state and reason, by name. A check the map lacks runs, `widened`.
    pub plan: BTreeMap<String, (CheckPlanState, CheckPlanReason)>,
    /// Why no plan was made, in the code and one line of the error: every check then runs.
    pub error: Option<CheckPlanErrorOut>,
    /// The changed paths: known only when the plan was made from a list.
    pub changed: Changed,
}

impl Shadow {
    /// The state and reason of check `name`: the plan's, or `run` and `widened` for a check it
    /// does not name or a plan that was not made.
    pub fn of(&self, name: &str) -> (CheckPlanState, CheckPlanReason) {
        (self.plan.get(name).copied()).unwrap_or((CheckPlanState::Run, CheckPlanReason::Widened))
    }
}

/// Whether this variant spec stops at the first failure.
pub fn should_stop_at_first_failure(spec: &VariantSpec) -> bool {
    spec.stop_at_first_failure
}

/// The shadow of a run of `selected` check names, from `planned`: the plan and the changed paths
/// it was made from, or the error that kept it from being made. A plan never stops a shadow run:
/// an error is recorded, every check runs, and the changed paths are unknown.
pub fn shadow_of(
    planned: Result<(CheckPlanResp, Changed), OpError>,
    selected: &[String],
) -> Shadow {
    match planned {
        Ok((resp, changed)) => {
            let plan = (resp.checks.into_iter())
                .filter(|check| selected.contains(&check.name))
                .map(|check| (check.name, (check.state, check.reason)))
                .collect();
            Shadow {
                plan,
                error: None,
                changed,
            }
        }
        Err(e) => Shadow {
            plan: BTreeMap::new(),
            error: Some(CheckPlanErrorOut::new(e.code, error::one_line(e.message))),
            changed: Changed::unknown(),
        },
    }
}

/// The counts of the shadow lines of a listing, by check: the figures `check runs --selection`
/// gives, whatever the page, in memory of at most [`MAX_SELECTION_CHECKS`] names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// The shadow lines counted.
    lines: u64,
    /// Those whose plan would have skipped the check.
    would_skip: u64,
    /// Those that were misses.
    misses: u64,
    /// The smallest names and their counts: `(lines, would_skip, misses)`.
    checks: BTreeMap<String, (u64, u64, u64)>,
    /// The lines of the names the map does not hold.
    omitted: u64,
}

impl Tally {
    /// An empty tally.
    pub fn new() -> Tally {
        Tally::default()
    }

    /// Counts the line of check `name` whose words are `plan`, `outcome` and `not_started`. The
    /// map keeps the smallest names: past the bound the greatest is dropped, its lines and each
    /// later line of a greater name going to the count of those left out, so that the same lines
    /// in any order give the same tally.
    pub fn add(
        &mut self,
        name: &str,
        plan: Option<&str>,
        outcome: CheckOutcome,
        not_started: Option<&str>,
    ) {
        let (skip, miss) = (
            u64::from(would_skip(plan)),
            u64::from(is_miss(plan, outcome, not_started)),
        );
        self.lines += 1;
        self.would_skip += skip;
        self.misses += miss;
        if let Some(counts) = self.checks.get_mut(name) {
            counts.0 += 1;
            counts.1 += skip;
            counts.2 += miss;
            return;
        }
        if self.checks.len() >= MAX_SELECTION_CHECKS {
            let greatest = self.checks.last_key_value().map(|(key, _)| key.clone());
            match greatest {
                Some(greatest) if name < greatest.as_str() => {
                    if let Some((lines, _, _)) = self.checks.remove(&greatest) {
                        self.omitted += lines;
                    }
                }
                _ => {
                    self.omitted += 1;
                    return;
                }
            }
        }
        self.checks.insert(name.to_owned(), (1, skip, miss));
    }

    /// The answer: the counts, the checks sorted by name, the lines left out.
    pub fn out(&self) -> CheckSelectionOut {
        let mut out = CheckSelectionOut::new(self.lines, self.would_skip, self.misses);
        out.checks = (self.checks.iter())
            .map(|(name, (lines, would_skip, misses))| {
                CheckSelectionCheckOut::new(name.as_str(), *lines, *would_skip, *misses)
            })
            .collect();
        out.checks_omitted = self.omitted;
        out
    }
}

#[cfg(test)]
mod tests;
