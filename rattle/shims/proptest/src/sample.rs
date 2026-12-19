//! Values picked from a list, and positions in lists not yet known.

use super::arbitrary::Arbitrary;
use super::collection::SizeRange;
use super::strategy::{Strategy, chance};
use super::test_runner::{Reason, Rng, TestRng};
use std::fmt::Debug;

/// A list of values to pick from: a `Vec`, or a slice that lives as long as the program. This
/// shim's own, where proptest takes what turns into a `Cow<'static, [T]>`.
pub trait IntoValues<T> {
    /// The values, owned.
    fn into_values(self) -> Vec<T>;
}

impl<T> IntoValues<T> for Vec<T> {
    fn into_values(self) -> Vec<T> {
        self
    }
}

impl<T: Clone> IntoValues<T> for &'static [T] {
    fn into_values(self) -> Vec<T> {
        self.to_vec()
    }
}

/// What [`select`] returns.
pub struct Select<T> {
    values: Vec<T>,
}

/// The strategy of one of `values`, each as likely as the others.
///
/// # Panics
///
/// If there is no value.
pub fn select<T: Clone + Debug, V: IntoValues<T>>(values: V) -> Select<T> {
    let values = values.into_values();
    assert!(
        !values.is_empty(),
        "proptest shim: select needs a value to pick"
    );
    Select { values }
}

impl<T: Clone + Debug> Strategy for Select<T> {
    type Value = T;

    fn generate(&self, rng: &mut TestRng) -> Result<T, Reason> {
        Ok(self.values[position_below(rng, self.values.len())].clone())
    }
}

/// A position below `length`, each as likely as the others.
fn position_below(rng: &mut TestRng, length: usize) -> usize {
    let bound = u64::try_from(length).expect("a length fits in 64 bits");
    usize::try_from(rng.below(bound)).expect("a position below a length fits a size")
}

/// What [`subsequence`] returns.
pub struct Subsequence<T> {
    values: Vec<T>,
    size: SizeRange,
}

/// The strategy of some of `values` in their order: as many as a size in `size`, every choice
/// of that many as likely as the others.
///
/// # Panics
///
/// If `size` allows more values than there are.
pub fn subsequence<T, V, R>(values: V, size: R) -> Subsequence<T>
where
    T: Clone + Debug,
    V: IntoValues<T>,
    R: Into<SizeRange>,
{
    let values = values.into_values();
    let size = size.into();
    assert!(
        size.most() <= values.len(),
        "proptest shim: a subsequence of up to {} of {} values",
        size.most(),
        values.len()
    );
    Subsequence { values, size }
}

impl<T: Clone + Debug> Strategy for Subsequence<T> {
    type Value = Vec<T>;

    fn generate(&self, rng: &mut TestRng) -> Result<Vec<T>, Reason> {
        let mut wanted = rng.size_between(self.size.least(), self.size.most());
        let mut left = self.values.len();
        let mut chosen = Vec::with_capacity(wanted);
        // Each value is kept with the chance that the values after it could not fill the rest.
        for value in &self.values {
            if position_below(rng, left) < wanted {
                chosen.push(value.clone());
                wanted -= 1;
            }
            left -= 1;
        }
        Ok(chosen)
    }
}

/// A position in a list whose length is known only later: drawn once, it gives a position
/// below any length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Index {
    raw: usize,
}

impl Index {
    /// The position below `size` this index stands for. The first and the last position are
    /// each drawn one time in eight.
    ///
    /// # Panics
    ///
    /// If `size` is 0.
    pub fn index(&self, size: usize) -> usize {
        assert!(size > 0, "proptest shim: no index is below 0");
        if self.raw == usize::MAX {
            size - 1
        } else {
            self.raw % size
        }
    }
}

impl Arbitrary for Index {
    fn arbitrary(rng: &mut TestRng) -> Self {
        let raw = if chance(rng, 8) {
            0
        } else if chance(rng, 7) {
            usize::MAX
        } else {
            let mut bytes = [0; std::mem::size_of::<usize>()];
            rng.fill_bytes(&mut bytes);
            usize::from_le_bytes(bytes)
        };
        Self { raw }
    }
}
