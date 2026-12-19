//! Strategies: what draws a test's values, and the ways to make one of another.

use super::test_runner::{Reason, Rng, TestRng};
use std::fmt::Debug;
use std::rc::Rc;

/// How often a filter draws again before it rejects the whole case.
const LOCAL_DRAWS: u32 = 64;

/// A way to draw values of one type.
pub trait Strategy {
    /// The type of the values.
    type Value: Debug;

    /// Draws a value from `rng`, or says why the bits drawn make none: the case is then
    /// rejected. The same generator gives the same value. This shim's own: proptest has
    /// `new_tree` here, whose tree also shrinks.
    fn generate(&self, rng: &mut TestRng) -> Result<Self::Value, Reason>;

    /// The strategy of `fun`'s results over this one's values.
    fn prop_map<O: Debug, F: Fn(Self::Value) -> O>(self, fun: F) -> Map<Self, F>
    where
        Self: Sized,
    {
        Map { source: self, fun }
    }

    /// The strategy of the values of this one that `fun` accepts. It draws again for a value
    /// refused, and after some draws rejects the case, for the reason `whence`.
    fn prop_filter<R: Into<Reason>, F: Fn(&Self::Value) -> bool>(
        self,
        whence: R,
        fun: F,
    ) -> Filter<Self, F>
    where
        Self: Sized,
    {
        Filter {
            source: self,
            whence: whence.into(),
            fun,
        }
    }

    /// The strategy of what `fun` makes of this one's values, where it makes something. It
    /// draws again for a `None`, and after some draws rejects the case, for the reason
    /// `whence`.
    fn prop_filter_map<R: Into<Reason>, O: Debug, F: Fn(Self::Value) -> Option<O>>(
        self,
        whence: R,
        fun: F,
    ) -> FilterMap<Self, F>
    where
        Self: Sized,
    {
        FilterMap {
            source: self,
            whence: whence.into(),
            fun,
        }
    }

    /// The strategy of values that nest: this one draws the leaves, and `recurse` makes, of
    /// the strategy of the values one level lower, the strategy of a value that holds some. No
    /// value nests deeper than `depth` levels above a leaf; at each level a leaf is as likely
    /// as another level. The two sizes, which tune proptest's choice, are not used.
    fn prop_recursive<R, F>(
        self,
        depth: u32,
        _desired_size: u32,
        _expected_branch_size: u32,
        recurse: F,
    ) -> BoxedStrategy<Self::Value>
    where
        Self: Sized + 'static,
        R: Strategy<Value = Self::Value> + 'static,
        F: Fn(BoxedStrategy<Self::Value>) -> R,
    {
        let leaf = self.boxed();
        let mut level = leaf.clone();
        for _ in 0..depth {
            let deeper = recurse(level).boxed();
            level = Union::new_weighted(vec![(1, leaf.clone()), (1, deeper)]).boxed();
        }
        level
    }

    /// This strategy behind a pointer, its own type forgotten.
    fn boxed(self) -> BoxedStrategy<Self::Value>
    where
        Self: Sized + 'static,
    {
        BoxedStrategy {
            inner: Rc::new(self),
        }
    }
}

/// The strategy with one value. `Just(value)` makes one, as proptest's struct of that name does.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Constant<T> {
    /// The strategy whose every draw is a clone of the value.
    Just(T),
}

pub use self::Constant::Just;

impl<T: Clone + Debug> Strategy for Constant<T> {
    type Value = T;

    fn generate(&self, _rng: &mut TestRng) -> Result<T, Reason> {
        let Just(value) = self;
        Ok(value.clone())
    }
}

/// What [`Strategy::prop_map`] returns.
pub struct Map<S, F> {
    source: S,
    fun: F,
}

impl<S: Strategy, O: Debug, F: Fn(S::Value) -> O> Strategy for Map<S, F> {
    type Value = O;

    fn generate(&self, rng: &mut TestRng) -> Result<O, Reason> {
        Ok((self.fun)(self.source.generate(rng)?))
    }
}

/// What [`Strategy::prop_filter`] returns.
pub struct Filter<S, F> {
    source: S,
    whence: Reason,
    fun: F,
}

impl<S: Strategy, F: Fn(&S::Value) -> bool> Strategy for Filter<S, F> {
    type Value = S::Value;

    fn generate(&self, rng: &mut TestRng) -> Result<S::Value, Reason> {
        for _ in 0..LOCAL_DRAWS {
            let value = self.source.generate(rng)?;
            if (self.fun)(&value) {
                return Ok(value);
            }
        }
        Err(self.whence.clone())
    }
}

/// What [`Strategy::prop_filter_map`] returns.
pub struct FilterMap<S, F> {
    source: S,
    whence: Reason,
    fun: F,
}

impl<S: Strategy, O: Debug, F: Fn(S::Value) -> Option<O>> Strategy for FilterMap<S, F> {
    type Value = O;

    fn generate(&self, rng: &mut TestRng) -> Result<O, Reason> {
        for _ in 0..LOCAL_DRAWS {
            if let Some(value) = (self.fun)(self.source.generate(rng)?) {
                return Ok(value);
            }
        }
        Err(self.whence.clone())
    }
}

/// A strategy behind a shared pointer: what [`Strategy::boxed`] returns. A clone is the same
/// strategy.
pub struct BoxedStrategy<T> {
    inner: Rc<dyn Strategy<Value = T>>,
}

impl<T> Clone for BoxedStrategy<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: Debug> Strategy for BoxedStrategy<T> {
    type Value = T;

    fn generate(&self, rng: &mut TestRng) -> Result<T, Reason> {
        self.inner.generate(rng)
    }

    fn boxed(self) -> BoxedStrategy<T>
    where
        Self: Sized + 'static,
    {
        self
    }
}

/// The strategy that draws from one of several, each as often as its weight's share of the
/// weights' sum: what [`prop_oneof!`](super::prop_oneof) makes.
pub struct Union<T> {
    arms: Vec<(u32, BoxedStrategy<T>)>,
    total: u64,
}

impl<T: Debug> Union<T> {
    /// The union of these strategies, each with its weight.
    ///
    /// # Panics
    ///
    /// If there is no strategy, or the weights are all 0.
    pub fn new_weighted(arms: Vec<(u32, BoxedStrategy<T>)>) -> Self {
        let total = arms.iter().map(|(weight, _)| u64::from(*weight)).sum();
        assert!(
            total > 0,
            "proptest shim: a union needs a strategy of a weight above 0"
        );
        Self { arms, total }
    }
}

impl<T: Debug> Strategy for Union<T> {
    type Value = T;

    fn generate(&self, rng: &mut TestRng) -> Result<T, Reason> {
        let mut pick = rng.below(self.total);
        for (weight, arm) in &self.arms {
            let weight = u64::from(*weight);
            if pick < weight {
                return arm.generate(rng);
            }
            pick -= weight;
        }
        unreachable!("the pick is below the weights' sum")
    }
}

/// A tuple of strategies is the strategy of the tuples of their values, drawn in order.
macro_rules! tuples {
    ($(($($strategy:ident $value:ident),+))+) => {$(
        impl<$($strategy: Strategy),+> Strategy for ($($strategy,)+) {
            type Value = ($($strategy::Value,)+);

            fn generate(&self, rng: &mut TestRng) -> Result<Self::Value, Reason> {
                let ($($value,)+) = self;
                Ok(($($value.generate(rng)?,)+))
            }
        }
    )+};
}

tuples! {
    (A a)
    (A a, B b)
    (A a, B b, C c)
    (A a, B b, C c, D d)
    (A a, B b, C c, D d, E e)
    (A a, B b, C c, D d, E e, F f)
    (A a, B b, C c, D d, E e, F f, G g)
    (A a, B b, C c, D d, E e, F f, G g, H h)
    (A a, B b, C c, D d, E e, F f, G g, H h, I i)
    (A a, B b, C c, D d, E e, F f, G g, H h, I i, J j)
}

/// Whether one draw in `one_in` is this one.
pub(super) fn chance(rng: &mut TestRng, one_in: u64) -> bool {
    rng.below(one_in) == 0
}

/// A fair coin.
pub(super) fn coin(rng: &mut TestRng) -> bool {
    rng.next_u64() >> 63 == 1
}
