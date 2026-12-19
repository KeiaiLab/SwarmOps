//! Any value of a type: `any::<T>()`.

use super::strategy::{Strategy, coin};
use super::test_runner::{Reason, TestRng};
use std::fmt::Debug;
use std::marker::PhantomData;

/// A type with a strategy of its own, which [`any`] names. The integer types have theirs in
/// [`num`](super::num), and [`Index`](super::sample::Index) in [`sample`](super::sample).
pub trait Arbitrary: Debug + Sized {
    /// Draws a value. This shim's own: proptest's trait names a strategy type instead.
    fn arbitrary(rng: &mut TestRng) -> Self;
}

/// What [`any`] returns.
pub struct Any<T> {
    of: PhantomData<fn() -> T>,
}

/// The strategy of any value of `T`.
pub fn any<T: Arbitrary>() -> Any<T> {
    Any { of: PhantomData }
}

impl<T: Arbitrary> Strategy for Any<T> {
    type Value = T;

    fn generate(&self, rng: &mut TestRng) -> Result<T, Reason> {
        Ok(T::arbitrary(rng))
    }
}

impl Arbitrary for bool {
    fn arbitrary(rng: &mut TestRng) -> Self {
        coin(rng)
    }
}

/// Each element is any value of its type.
impl<T: Arbitrary, const N: usize> Arbitrary for [T; N] {
    fn arbitrary(rng: &mut TestRng) -> Self {
        std::array::from_fn(|_| T::arbitrary(rng))
    }
}
