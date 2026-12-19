//! Collections of drawn values.
//!
//! A collection's size is the least or the most of its range one time in eight each, and
//! otherwise any size of the range, each as likely.

use super::strategy::Strategy;
use super::test_runner::{Reason, TestRng};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};

/// The sizes a collection may have: made of a `usize` (that size alone), an `a..b` or an
/// `a..=b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeRange {
    least: usize,
    most: usize,
}

impl SizeRange {
    /// The least size.
    pub fn least(&self) -> usize {
        self.least
    }

    /// The greatest size.
    pub fn most(&self) -> usize {
        self.most
    }

    /// A size of the range.
    fn draw(self, rng: &mut TestRng) -> usize {
        rng.size_between(self.least, self.most)
    }
}

impl From<usize> for SizeRange {
    fn from(exact: usize) -> Self {
        Self {
            least: exact,
            most: exact,
        }
    }
}

impl From<Range<usize>> for SizeRange {
    /// # Panics
    ///
    /// If the range is empty.
    fn from(range: Range<usize>) -> Self {
        assert!(
            range.start < range.end,
            "proptest shim: the size range {range:?} is empty"
        );
        Self {
            least: range.start,
            most: range.end - 1,
        }
    }
}

impl From<RangeInclusive<usize>> for SizeRange {
    /// # Panics
    ///
    /// If the range is empty.
    fn from(range: RangeInclusive<usize>) -> Self {
        assert!(
            range.start() <= range.end(),
            "proptest shim: the size range {range:?} is empty"
        );
        Self {
            least: *range.start(),
            most: *range.end(),
        }
    }
}

/// What [`vec()`] returns.
pub struct VecStrategy<S> {
    element: S,
    size: SizeRange,
}

/// The strategy of vectors of `element`'s values, of a length in `size`.
pub fn vec<S: Strategy, R: Into<SizeRange>>(element: S, size: R) -> VecStrategy<S> {
    VecStrategy {
        element,
        size: size.into(),
    }
}

impl<S: Strategy> Strategy for VecStrategy<S> {
    type Value = Vec<S::Value>;

    fn generate(&self, rng: &mut TestRng) -> Result<Self::Value, Reason> {
        let length = self.size.draw(rng);
        let mut values = Vec::with_capacity(length);
        for _ in 0..length {
            values.push(self.element.generate(rng)?);
        }
        Ok(values)
    }
}

/// How many draws a map or a set of `size` distinct keys may take.
fn draws_for(size: usize) -> usize {
    size.saturating_mul(8).saturating_add(16)
}

/// The reason of a case rejected because the keys drawn were too few.
fn too_few(what: &'static str) -> Reason {
    Reason::from(what)
}

/// What [`btree_map`] returns.
pub struct BTreeMapStrategy<K, V> {
    key: K,
    value: V,
    size: SizeRange,
}

/// The strategy of maps from `key`'s values to `value`'s, of a size in `size`. It draws keys
/// until the map has the size drawn, and settles for a smaller map of the range where equal
/// keys keep coming; where they leave the map below the range, the case is rejected.
pub fn btree_map<K, V, R>(key: K, value: V, size: R) -> BTreeMapStrategy<K, V>
where
    K: Strategy,
    K::Value: Ord,
    V: Strategy,
    R: Into<SizeRange>,
{
    BTreeMapStrategy {
        key,
        value,
        size: size.into(),
    }
}

impl<K, V> Strategy for BTreeMapStrategy<K, V>
where
    K: Strategy,
    K::Value: Ord,
    V: Strategy,
{
    type Value = BTreeMap<K::Value, V::Value>;

    fn generate(&self, rng: &mut TestRng) -> Result<Self::Value, Reason> {
        let size = self.size.draw(rng);
        let mut map = BTreeMap::new();
        let mut draws = draws_for(size);
        while map.len() < size && draws > 0 {
            draws -= 1;
            let key = self.key.generate(rng)?;
            let value = self.value.generate(rng)?;
            map.insert(key, value);
        }
        if map.len() < self.size.least {
            return Err(too_few(
                "btree_map: too few distinct keys for the least size",
            ));
        }
        Ok(map)
    }
}

/// What [`btree_set`] returns.
pub struct BTreeSetStrategy<S> {
    element: S,
    size: SizeRange,
}

/// The strategy of sets of `element`'s values, of a size in `size`, drawn as [`btree_map`]'s
/// keys are.
pub fn btree_set<S, R>(element: S, size: R) -> BTreeSetStrategy<S>
where
    S: Strategy,
    S::Value: Ord,
    R: Into<SizeRange>,
{
    BTreeSetStrategy {
        element,
        size: size.into(),
    }
}

impl<S> Strategy for BTreeSetStrategy<S>
where
    S: Strategy,
    S::Value: Ord,
{
    type Value = BTreeSet<S::Value>;

    fn generate(&self, rng: &mut TestRng) -> Result<Self::Value, Reason> {
        let size = self.size.draw(rng);
        let mut set = BTreeSet::new();
        let mut draws = draws_for(size);
        while set.len() < size && draws > 0 {
            draws -= 1;
            set.insert(self.element.generate(rng)?);
        }
        if set.len() < self.size.least {
            return Err(too_few(
                "btree_set: too few distinct values for the least size",
            ));
        }
        Ok(set)
    }
}
