//! The proptest shim against proptest 1.12 itself and the `regex` crate: the forms SwarmOps'
//! tests write compile and pass with both; over small domains both draw the same set of
//! values; and every string the shim draws for a regular expression is one the expression
//! matches.

use proptest::strategy::Strategy as Mine;
use proptest::test_runner::TestRng;
use real_proptest::strategy::{Strategy as Theirs, ValueTree};
use real_proptest::test_runner::TestRunner;
use std::collections::BTreeSet;
use std::fmt::Debug;

/// The forms, with the shim.
mod with_the_shim {
    use proptest as pt;
    use proptest::{
        prop_assert, prop_assert_eq, prop_assert_ne, prop_assume, prop_oneof, proptest,
    };
    include!("forms/block.rs");
}

/// The same forms, with proptest.
mod with_proptest {
    use real_proptest as pt;
    use real_proptest::{
        prop_assert, prop_assert_eq, prop_assert_ne, prop_assume, prop_oneof, proptest,
    };
    include!("forms/block.rs");
}

/// The regular expressions that SwarmOps' tests draw strings from.
const IN_USE: [&str; 14] = [
    "[a-z0-9._-]{1,8}",
    "[-.0aé]{1,3}",
    "[a-z][a-z0-9-]{0,10}",
    "[0-7]{1,7}",
    "[a-z./][ -~]{0,8}",
    "[ -~]{0,12}",
    "[a-z]{1,4}(/[a-z0-9_]{1,4}){0,2}",
    "[a-z]{1,3}(/([a-z]{1,3}|\\*)){0,2}(/\\*\\*)?",
    "[a-z0-9][a-z0-9_-]{0,10}",
    "[ -~]{0,40}",
    "\\PC{0,24}",
    "\\PC{0,8}",
    "\\PC{0,20}",
    "[a-z0-9/._-]{0,40}",
];

/// The distinct values among `count` of the shim's draws.
fn mine<S: Mine>(strategy: &S, count: usize) -> BTreeSet<S::Value>
where
    S::Value: Ord,
{
    let mut rng = TestRng::seeded(0x00c0_ffee);
    (0..count)
        .map(|_| {
            strategy
                .generate(&mut rng)
                .expect("the strategy rejects nothing")
        })
        .collect()
}

/// The distinct values among `count` of proptest's draws.
fn theirs<S: Theirs>(strategy: &S, count: usize) -> BTreeSet<S::Value>
where
    S::Value: Ord,
{
    let mut runner = TestRunner::deterministic();
    (0..count)
        .map(|_| {
            strategy
                .new_tree(&mut runner)
                .expect("the strategy rejects nothing")
                .current()
        })
        .collect()
}

/// Both draw the same set of values: every value of a small domain, and nothing outside it.
fn same<T: Ord + Debug>(
    what: &str,
    mine_is: &impl Mine<Value = T>,
    theirs_is: &impl Theirs<Value = T>,
) {
    let (got, want) = (mine(mine_is, 30_000), theirs(theirs_is, 30_000));
    assert!(
        got == want,
        "{what}: the shim alone drew {:?}, proptest alone {:?}",
        got.difference(&want).collect::<Vec<_>>(),
        want.difference(&got).collect::<Vec<_>>()
    );
}

#[test]
fn every_string_drawn_for_an_expression_in_use_matches_it() {
    for source in IN_USE {
        let whole = regex::Regex::new(&format!("\\A(?:{source})\\z")).unwrap();
        let drawn = mine(&source, 5000);
        assert!(
            drawn.len() > 100,
            "{source}: {} distinct strings",
            drawn.len()
        );
        for text in &drawn {
            assert!(whole.is_match(text), "{source} does not match {text:?}");
        }
        // The lengths drawn are the lengths proptest draws: the counts' bounds are read alike.
        let lengths = |texts: &BTreeSet<String>| -> BTreeSet<usize> {
            texts.iter().map(|text| text.chars().count()).collect()
        };
        assert_eq!(lengths(&drawn), lengths(&theirs(&source, 5000)), "{source}");
    }
}

#[test]
fn no_character_of_the_not_control_ranges_is_a_control_character() {
    let not_control = regex::Regex::new("\\A\\PC\\z").unwrap();
    let mut buffer = [0; 4];
    let mut checked = 0;
    for (first, last) in proptest::string::NOT_CONTROL
        .into_iter()
        .chain([(0x20, 0x7e)])
    {
        assert!(first <= last);
        for code in first..=last {
            let character = char::from_u32(code).expect("no surrogate in the ranges");
            assert!(
                not_control.is_match(character.encode_utf8(&mut buffer)),
                "U+{code:04X}"
            );
            checked += 1;
        }
    }
    assert!(checked > 80_000, "{checked} characters");
    // Every character of every range is drawn for the expression, given enough draws.
    let mut rng = TestRng::seeded(1);
    let drawn: BTreeSet<char> = (0..40_000)
        .flat_map(|_| {
            "\\PC{0,24}"
                .generate(&mut rng)
                .unwrap()
                .chars()
                .collect::<Vec<_>>()
        })
        .collect();
    for (first, last) in proptest::string::NOT_CONTROL {
        assert!(
            drawn
                .iter()
                .any(|c| (first..=last).contains(&u32::from(*c))),
            "U+{first:04X}.."
        );
    }
}

#[test]
fn small_domains_are_drawn_whole_and_alike() {
    use proptest::prelude as m;
    use real_proptest::prelude as t;

    same("a range", &(3..9_u8), &(3..9_u8));
    same("an inclusive range", &(-2..=2_i32), &(-2..=2_i32));
    same("a range of sizes", &(0..4_usize), &(0..4_usize));
    same("any bool", &m::any::<bool>(), &t::any::<bool>());
    same("any u8", &m::any::<u8>(), &t::any::<u8>());
    same("any array", &m::any::<[bool; 3]>(), &t::any::<[bool; 3]>());
    same("just", &m::Just(7_u8), &t::Just(7_u8));
    same(
        "an index",
        &Mine::prop_map(m::any::<proptest::sample::Index>(), |index| index.index(5)),
        &Theirs::prop_map(t::any::<real_proptest::sample::Index>(), |index| {
            index.index(5)
        }),
    );
    let options = vec!["a", "b", "a-c", "a.d"];
    same(
        "select",
        &proptest::sample::select(options.clone()),
        &real_proptest::sample::select(options.clone()),
    );
    same(
        "select from a slice",
        &proptest::sample::select(&[0x00_u8, 0x01, 0xff][..]),
        &real_proptest::sample::select(&[0x00_u8, 0x01, 0xff][..]),
    );
    same(
        "a subsequence",
        &proptest::sample::subsequence(vec![1_u8, 2, 3, 4], 1..3),
        &real_proptest::sample::subsequence(vec![1_u8, 2, 3, 4], 1..3),
    );
    same(
        "a whole subsequence",
        &proptest::sample::subsequence(vec![1_u8, 2, 3], 0..=3),
        &real_proptest::sample::subsequence(vec![1_u8, 2, 3], 0..=3),
    );
}

#[test]
fn small_collections_and_combinators_are_drawn_whole_and_alike() {
    use proptest::prelude as m;
    use real_proptest::prelude as t;

    let options = vec!["a", "b", "a-c", "a.d"];
    same(
        "a vec",
        &proptest::collection::vec(0..3_u8, 0..4),
        &real_proptest::collection::vec(0..3_u8, 0..4),
    );
    same(
        "a vec of one size",
        &proptest::collection::vec(0..3_u8, 2),
        &real_proptest::collection::vec(0..3_u8, 2),
    );
    same(
        "a vec of an inclusive size",
        &proptest::collection::vec(m::any::<bool>(), 1..=3),
        &real_proptest::collection::vec(t::any::<bool>(), 1..=3),
    );
    same(
        "a set",
        &proptest::collection::btree_set(proptest::sample::select(options.clone()), 0..3),
        &real_proptest::collection::btree_set(real_proptest::sample::select(options.clone()), 0..3),
    );
    same(
        "a set of every value",
        &proptest::collection::btree_set(0..3_u8, 1..=3),
        &real_proptest::collection::btree_set(0..3_u8, 1..=3),
    );
    same(
        "a map",
        &proptest::collection::btree_map(0..3_u8, m::any::<bool>(), 0..3),
        &real_proptest::collection::btree_map(0..3_u8, t::any::<bool>(), 0..3),
    );
    same(
        "an option",
        &proptest::option::of(0..3_u8),
        &real_proptest::option::of(0..3_u8),
    );
    same(
        "a tuple",
        &(
            0..2_u8,
            m::any::<bool>(),
            proptest::option::of(m::Just('x')),
        ),
        &(
            0..2_u8,
            t::any::<bool>(),
            real_proptest::option::of(t::Just('x')),
        ),
    );
    same(
        "a union",
        &proptest::prop_oneof![m::Just(1_u8), m::Just(2), 10..13_u8],
        &real_proptest::prop_oneof![t::Just(1_u8), t::Just(2), 10..13_u8],
    );
    same(
        "a weighted union",
        &proptest::prop_oneof![8 => Mine::prop_map(0..4_u8, Some), 1 => m::Just(None), 1 => m::Just(Some(9)),],
        &real_proptest::prop_oneof![8 => Theirs::prop_map(0..4_u8, Some), 1 => t::Just(None), 1 => t::Just(Some(9)),],
    );
    same(
        "a filter",
        &Mine::prop_filter(0..20_u8, "odd", |value| value % 2 == 1),
        &Theirs::prop_filter(0..20_u8, "odd", |value| value % 2 == 1),
    );
    same(
        "a filter and a map",
        &Mine::prop_filter_map(0..20_u8, "even", |value| {
            (value % 2 == 0).then_some(value / 2)
        }),
        &Theirs::prop_filter_map(0..20_u8, "even", |value| {
            (value % 2 == 0).then_some(value / 2)
        }),
    );
    same("an expression", &"[ab]{0,2}(/x|y)?", &"[ab]{0,2}(/x|y)?");
    same("an expression of a class", &"[-.0a]{1,2}", &"[-.0a]{1,2}");
    same(
        "an expression with escapes",
        &"a{2}(/\\*\\*)?[x-z]",
        &"a{2}(/\\*\\*)?[x-z]",
    );
}

/// A list that nests: the shape of each of a recursive strategy's values.
fn shapes(depth: u32) -> (impl Mine<Value = String>, impl Theirs<Value = String>) {
    let mine = Mine::prop_recursive(
        proptest::prelude::Just("x".to_owned()),
        depth,
        8,
        2,
        |inner| {
            Mine::prop_map(proptest::collection::vec(inner, 1..3), |below| {
                format!("({})", below.concat())
            })
        },
    );
    let theirs = Theirs::prop_recursive(
        real_proptest::prelude::Just("x".to_owned()),
        depth,
        8,
        2,
        |inner| {
            Theirs::prop_map(real_proptest::collection::vec(inner, 1..3), |below| {
                format!("({})", below.concat())
            })
        },
    );
    (mine, theirs)
}

#[test]
fn recursion_reaches_the_shapes_proptest_reaches_and_no_deeper() {
    let depth_of = |shape: &String| {
        let (mut depth, mut most) = (0_u32, 0_u32);
        for c in shape.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            most = most.max(depth);
        }
        most
    };
    for bound in [0, 1, 2] {
        let (mine_is, theirs_is) = shapes(bound);
        same("a recursive strategy", &mine_is, &theirs_is);
    }
    let (mine_is, theirs_is) = shapes(5);
    let (got, want) = (mine(&mine_is, 20_000), theirs(&theirs_is, 20_000));
    let deepest = |shapes: &BTreeSet<String>| shapes.iter().map(depth_of).max().unwrap();
    assert_eq!((deepest(&got), deepest(&want)), (5, 5));
}

#[test]
fn weights_are_honoured_as_proptest_honours_them() {
    let share = |values: Vec<u16>| values.iter().filter(|value| **value == 1).count();
    let mut rng = TestRng::seeded(3);
    let mine_is =
        proptest::prop_oneof![3 => proptest::prelude::Just(1_u16), 1 => proptest::prelude::Just(2)];
    let got = share(
        (0..8000)
            .map(|_| mine_is.generate(&mut rng).unwrap())
            .collect(),
    );
    let mut runner = TestRunner::deterministic();
    let theirs_is = real_proptest::prop_oneof![3 => real_proptest::prelude::Just(1_u16), 1 => real_proptest::prelude::Just(2)];
    let want = share(
        (0..8000)
            .map(|_| theirs_is.new_tree(&mut runner).unwrap().current())
            .collect(),
    );
    assert!(
        (5700..6300).contains(&got) && (5700..6300).contains(&want),
        "{got} and {want} of 8000"
    );
}

#[test]
fn the_settings_read_alike() {
    assert_eq!(
        proptest::prelude::ProptestConfig::with_cases(24).cases,
        real_proptest::prelude::ProptestConfig::with_cases(24).cases
    );
    // Both read PROPTEST_CASES for the default, whatever it holds as this runs.
    assert_eq!(
        proptest::prelude::ProptestConfig::default().cases,
        real_proptest::prelude::ProptestConfig::default().cases
    );
    assert_eq!(
        proptest::prelude::ProptestConfig::default().max_global_rejects,
        real_proptest::prelude::ProptestConfig::default().max_global_rejects
    );
    assert_eq!(
        proptest::prelude::TestCaseError::fail("a reason").to_string(),
        real_proptest::prelude::TestCaseError::fail("a reason").to_string()
    );
    assert_eq!(
        proptest::prelude::TestCaseError::reject("a reason").to_string(),
        real_proptest::prelude::TestCaseError::reject("a reason").to_string()
    );
}
