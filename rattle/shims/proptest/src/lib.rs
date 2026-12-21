//! Property testing: the part of the `proptest` crate's interface that SwarmOps' tests call, by
//! generation alone. A strategy draws values from a seeded generator, and a test runs its body
//! over a number of drawn cases.
//!
//! What is here, under the paths `proptest` has them at:
//!
//! - the macros [`proptest!`] (a block of `fn name(pattern in strategy, ..) { .. }` items, with or
//!   without `#![proptest_config(..)]`, and the closure form `proptest!(|(pattern in strategy, ..)|
//!   { .. })`), [`prop_assert!`], [`prop_assert_eq!`], [`prop_assert_ne!`], [`prop_assume!`] and
//!   [`prop_oneof!`] (with and without weights);
//! - [`strategy::Strategy`] with `prop_map`, `prop_filter`, `prop_filter_map`, `prop_recursive` and
//!   `boxed`; [`strategy::Just`], [`strategy::BoxedStrategy`], tuples of up to ten strategies;
//! - integer ranges (`a..b`, `a..=b`) of the eight integer types up to 64 bits and of `usize` and
//!   `isize`, and [`arbitrary::any`] for those types, `bool`, [`sample::Index`] and arrays of them;
//! - [`collection::vec`], [`collection::btree_map`], [`collection::btree_set`], [`option::of`],
//!   [`sample::select`], [`sample::subsequence`];
//! - a `&'static str` as the strategy of the strings a regular expression matches, for the
//!   expressions [`string`] names;
//! - [`test_runner::Config`] (`ProptestConfig`) with its case count, [`test_runner::TestCaseError`],
//!   [`test_runner::TestRng`] and the [`test_runner::Rng`] trait.
//!
//! How it differs from proptest:
//!
//! - **It does not shrink.** A failure reports the inputs as they were drawn, not a minimal
//!   failing input.
//! - The values have this shim's own distributions, and its own generator: no value and no
//!   sequence is the one proptest draws. A size is the least or the most of its range one time
//!   in eight each; an integer is an end of its range, 0, 1 or -1 one time in eight.
//! - A test's seed is a hash of its module path and name, so every run draws the same cases and
//!   a failure reproduces by running the test again. `PROPTEST_RNG_SEED`, a number, is mixed into
//!   every test's seed, for other cases. No failure is saved to a file, and a
//!   `proptest-regressions` file is not read.
//! - `PROPTEST_CASES` is read when a test runs, as the case count of a block without
//!   `#![proptest_config(..)]` and of `ProptestConfig::default()`; `ProptestConfig::with_cases`
//!   keeps its count, as in proptest. A value that is no number is an error, not a warning.
//! - A panic in a test's body is not caught. Where a panic unwinds, the case, the seed and the
//!   inputs are printed as it passes; where a panic aborts, they are lost.
//! - [`test_runner::failures_of`] gives the failures of the tests it runs as values, where
//!   they would have panicked: a test of a failure needs no panic caught, which a build whose
//!   panics end the process cannot do.
//! - [`strategy::Strategy::generate`] stands in for proptest's value trees, and
//!   [`arbitrary::Arbitrary`] draws a value itself. [`strategy::Just`] is a variant of an enum, not a
//!   struct. `prop_recursive` bounds the depth and ignores the two sizes it is given.
//! - Nothing else of proptest is here: no `prop_compose!`, `prop_flat_map`, `name: Type`
//!   parameters, floats, `char`s, hash collections or forking.
//!
//! The macros name this crate's items by `$crate`, so the shim has to be a crate's root.

pub mod arbitrary;
pub mod collection;
pub mod num;
pub mod option;
pub mod prelude;
pub mod sample;
pub mod strategy;
pub mod string;
pub mod test_runner;

/// Makes a test of each `fn name(pattern in strategy, ..) { body }` it holds: a function of no
/// argument that draws the patterns' values and runs the body over them, case after case, and
/// panics on the first case that fails. The body returns early with an error from
/// [`prop_assert!`] and the like, or by `?` on a `Result` whose error is a
/// [`test_runner::TestCaseError`]. Each function keeps its attributes, `#[test]` among them.
///
/// `#![proptest_config(config)]` at the top gives the block's [`test_runner::Config`]. The closure
/// form, `proptest!(|(pattern in strategy, ..)| { body })`, runs the cases where it stands.
#[macro_export]
macro_rules! proptest {
    (
        #![proptest_config($config:expr)]
        $(
            $(#[$meta:meta])*
            fn $name:ident($($parm:pat in $strategy:expr),+ $(,)?) $body:block
        )*
    ) => {
        $(
            $(#[$meta])*
            fn $name() {
                $crate::test_runner::run(
                    &$config,
                    concat!(module_path!(), "::", stringify!($name)),
                    stringify!($($parm),+),
                    &($($strategy,)+),
                    |($($parm,)+)| -> ::std::result::Result<(), $crate::test_runner::TestCaseError> {
                        let _: () = $body;
                        ::std::result::Result::Ok(())
                    },
                );
            }
        )*
    };
    (
        $(
            $(#[$meta:meta])*
            fn $name:ident($($parm:pat in $strategy:expr),+ $(,)?) $body:block
        )*
    ) => {
        $crate::proptest! {
            #![proptest_config($crate::test_runner::Config::default())]
            $(
                $(#[$meta])*
                fn $name($($parm in $strategy),+) $body
            )*
        }
    };
    (|($($parm:pat in $strategy:expr),+ $(,)?)| $body:expr) => {
        $crate::test_runner::run(
            &$crate::test_runner::Config::default(),
            concat!(module_path!(), "::{closure at line ", line!(), "}"),
            stringify!($($parm),+),
            &($($strategy,)+),
            |($($parm,)+)| -> ::std::result::Result<(), $crate::test_runner::TestCaseError> {
                let _: () = $body;
                ::std::result::Result::Ok(())
            },
        )
    };
}

/// Fails the case unless the condition holds: returns an error that says so, or the formatted
/// message given after the condition, from the test's body.
#[macro_export]
macro_rules! prop_assert {
    ($cond:expr $(,)?) => {
        if !$cond {
            return ::std::result::Result::Err($crate::test_runner::TestCaseError::fail(
                ::std::format!(
                    "assertion failed: {} at {}:{}",
                    stringify!($cond),
                    file!(),
                    line!()
                ),
            ));
        }
    };
    ($cond:expr, $($fmt:tt)+) => {
        if !$cond {
            return ::std::result::Result::Err($crate::test_runner::TestCaseError::fail(
                ::std::format!("{} at {}:{}", ::std::format!($($fmt)+), file!(), line!()),
            ));
        }
    };
}

/// Fails the case unless the two values are equal, with both in the error; a formatted message
/// may follow them.
#[macro_export]
macro_rules! prop_assert_eq {
    ($left:expr, $right:expr $(,)?) => {{
        let left = $left;
        let right = $right;
        $crate::prop_assert!(
            left == right,
            "assertion failed: `(left == right)`\n  left: `{:?}`,\n right: `{:?}`",
            left,
            right
        );
    }};
    ($left:expr, $right:expr, $($fmt:tt)+) => {{
        let left = $left;
        let right = $right;
        $crate::prop_assert!(
            left == right,
            "assertion failed: `(left == right)`\n  left: `{:?}`,\n right: `{:?}`: {}",
            left,
            right,
            ::std::format!($($fmt)+)
        );
    }};
}

/// Fails the case if the two values are equal, with both in the error; a formatted message may
/// follow them.
#[macro_export]
macro_rules! prop_assert_ne {
    ($left:expr, $right:expr $(,)?) => {{
        let left = $left;
        let right = $right;
        $crate::prop_assert!(
            left != right,
            "assertion failed: `(left != right)`\n  left: `{:?}`,\n right: `{:?}`",
            left,
            right
        );
    }};
    ($left:expr, $right:expr, $($fmt:tt)+) => {{
        let left = $left;
        let right = $right;
        $crate::prop_assert!(
            left != right,
            "assertion failed: `(left != right)`\n  left: `{:?}`,\n right: `{:?}`: {}",
            left,
            right,
            ::std::format!($($fmt)+)
        );
    }};
}

/// Rejects the case unless the condition holds: the runner draws another in its place, and gives
/// up once too many are rejected.
#[macro_export]
macro_rules! prop_assume {
    ($cond:expr $(,)?) => {
        if !$cond {
            return ::std::result::Result::Err($crate::test_runner::TestCaseError::reject(
                ::std::format!("{} at {}:{}", stringify!($cond), file!(), line!()),
            ));
        }
    };
    ($cond:expr, $($fmt:tt)+) => {
        if !$cond {
            return ::std::result::Result::Err($crate::test_runner::TestCaseError::reject(
                ::std::format!("{} at {}:{}", ::std::format!($($fmt)+), file!(), line!()),
            ));
        }
    };
}

/// The strategy that draws from one of the strategies listed, which give values of one type:
/// each as often as the others, or with `weight => strategy` items, as often as its weight's
/// share of the weights' sum.
#[macro_export]
macro_rules! prop_oneof {
    ($($item:expr),+ $(,)?) => {
        $crate::strategy::Union::new_weighted(::std::vec![
            $((1, $crate::strategy::Strategy::boxed($item))),+
        ])
    };
    ($($weight:expr => $item:expr),+ $(,)?) => {
        $crate::strategy::Union::new_weighted(::std::vec![
            $(($weight, $crate::strategy::Strategy::boxed($item))),+
        ])
    };
}
