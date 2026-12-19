//! What a test file imports whole: `use proptest::prelude::*`.

pub use super::arbitrary::{Arbitrary, any};
pub use super::strategy::{BoxedStrategy, Just, Strategy};
pub use super::test_runner::{Config as ProptestConfig, Rng, TestCaseError};
pub use super::{prop_assert, prop_assert_eq, prop_assert_ne, prop_assume, prop_oneof, proptest};

/// The crate's modules under one short name, as in `prop::collection::vec`.
pub mod prop {
    pub use super::super::{
        arbitrary, collection, num, option, sample, strategy, string, test_runner,
    };
}
