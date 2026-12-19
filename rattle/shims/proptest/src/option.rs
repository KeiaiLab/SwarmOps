//! Optional values.

use super::strategy::{Strategy, coin};
use super::test_runner::{Reason, TestRng};

/// What [`of`] returns.
pub struct OptionStrategy<S> {
    some: S,
}

/// The strategy of `None`, half of the time, and of `Some` of one of `some`'s values.
pub fn of<S: Strategy>(some: S) -> OptionStrategy<S> {
    OptionStrategy { some }
}

impl<S: Strategy> Strategy for OptionStrategy<S> {
    type Value = Option<S::Value>;

    fn generate(&self, rng: &mut TestRng) -> Result<Self::Value, Reason> {
        if coin(rng) {
            Ok(Some(self.some.generate(rng)?))
        } else {
            Ok(None)
        }
    }
}
