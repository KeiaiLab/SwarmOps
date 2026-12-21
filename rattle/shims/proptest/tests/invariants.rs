//! What the proptest shim promises of every form SwarmOps' tests use, checked on values it
//! draws: with this shim alone, so the file is also a test crate of the Rattle build, where a
//! panic ends the process: no test here catches one.

use proptest::collection::{SizeRange, btree_map, btree_set, vec};
use proptest::prelude::*;
use proptest::sample::{Index, select, subsequence};
use proptest::strategy::Union;
use proptest::test_runner::{
    Config, Reason, RngAlgorithm, TestRng, cases_from_env, check, failures_of, run, seed_of,
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};

/// `count` values of `strategy`, from one seed.
fn draws<S: Strategy>(strategy: &S, count: usize) -> Vec<S::Value> {
    let mut rng = TestRng::seeded(0x00c0_ffee);
    (0..count)
        .map(|_| {
            strategy
                .generate(&mut rng)
                .expect("the strategy rejects nothing")
        })
        .collect()
}

/// How many of `values` `wanted` holds of.
fn count_of<T>(values: &[T], wanted: impl Fn(&T) -> bool) -> usize {
    values.iter().filter(|value| wanted(value)).count()
}

macro_rules! integer_tests {
    ($($name:ident: $integer:ident, $low:expr, $high:expr;)+) => {$(
        #[test]
        fn $name() {
            let (low, high): ($integer, $integer) = ($low, $high);
            let exclusive = draws(&(low..high), 6000);
            assert!(exclusive.iter().all(|value| (low..high).contains(value)));
            assert!(exclusive.contains(&low));
            assert!(exclusive.contains(&(high - 1)));
            assert!(!exclusive.contains(&high));

            let inclusive = draws(&(low..=high), 6000);
            assert!(inclusive.iter().all(|value| (low..=high).contains(value)));
            // Both ends, and far more often than one value in the range's width would be.
            assert!(count_of(&inclusive, |value| *value == low) >= 100);
            assert!(count_of(&inclusive, |value| *value == high) >= 100);
            for edge in [0, 1] {
                if (low..=high).contains(&edge) {
                    assert!(inclusive.contains(&edge), "{edge} is in the range");
                }
            }
            // The middle of the range is drawn too, not the ends alone.
            assert!(count_of(&inclusive, |value| *value != low && *value != high) >= 3000);

            let whole = draws(&(<$integer>::MIN..=<$integer>::MAX), 6000);
            assert!(whole.contains(&<$integer>::MIN) && whole.contains(&<$integer>::MAX));

            let any = draws(&any::<$integer>(), 6000);
            for edge in [<$integer>::MIN, <$integer>::MAX, 0, 1] {
                assert!(any.contains(&edge), "any value: {edge} is drawn");
            }
            let distinct: BTreeSet<$integer> = any.iter().copied().collect();
            assert!(distinct.len() >= 200, "any value: {} distinct", distinct.len());
        }
    )+};
}

integer_tests! {
    ranges_of_u8: u8, 0, 200;
    ranges_of_u16: u16, 3, 1000;
    ranges_of_u32: u32, 0, 5000;
    ranges_of_u64: u64, 10, 1 << 40;
    ranges_of_usize: usize, 0, 400;
    ranges_of_i8: i8, -100, 100;
    ranges_of_i16: i16, -3, 3000;
    ranges_of_i32: i32, -50_400, 50_400;
    ranges_of_i64: i64, -(1 << 40), 5;
    ranges_of_isize: isize, -200, 200;
}

#[test]
fn a_range_with_a_sign_draws_minus_one_and_a_narrow_one_every_value() {
    let signed = draws(&(-50_400_i32..=50_400), 6000);
    assert!(signed.contains(&-1) && signed.contains(&0) && signed.contains(&1));
    let wide = draws(&any::<i64>(), 6000);
    assert!(wide.contains(&-1));
    assert!(
        wide.iter().any(|value| *value < -(1 << 40)) && wide.iter().any(|value| *value > 1 << 40)
    );
    assert!(wide.iter().any(|value| (2..1000).contains(value)));

    let narrow: BTreeSet<usize> = draws(&(0..4_usize), 2000).into_iter().collect();
    assert_eq!(narrow.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3]);
    let one: BTreeSet<u8> = draws(&(7..8_u8), 100).into_iter().collect();
    assert_eq!(one.into_iter().collect::<Vec<_>>(), [7]);
    let bytes: BTreeSet<u8> = draws(&(0..=u8::MAX), 20_000).into_iter().collect();
    assert_eq!(bytes.len(), 256);
    let any_bytes: BTreeSet<u8> = draws(&any::<u8>(), 20_000).into_iter().collect();
    assert_eq!(any_bytes.len(), 256);
}

#[test]
fn any_bool_array_and_index() {
    let flags = draws(&any::<bool>(), 400);
    assert!(count_of(&flags, |flag| *flag) >= 100 && count_of(&flags, |flag| !*flag) >= 100);

    let ids = draws(&any::<[u8; 32]>(), 300);
    let distinct: BTreeSet<[u8; 32]> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), ids.len());
    let short: Vec<[u8; 7]> = draws(&any::<[u8; 7]>(), 10);
    assert_eq!(short[0].len(), 7);
    let triples: BTreeSet<[bool; 3]> = draws(&any::<[bool; 3]>(), 400).into_iter().collect();
    assert_eq!(triples.len(), 8);

    let indexes = draws(&any::<Index>(), 4000);
    for size in [1_usize, 2, 3, 7, 300] {
        let positions: Vec<usize> = indexes.iter().map(|index| index.index(size)).collect();
        assert!(positions.iter().all(|position| *position < size));
        let distinct: BTreeSet<usize> = positions.iter().copied().collect();
        assert_eq!(distinct.len(), size, "every position below {size} is drawn");
        assert!(count_of(&positions, |position| *position == 0) >= 200);
        assert!(count_of(&positions, |position| *position == size - 1) >= 200);
    }
    let fours = draws(&any::<[Index; 4]>(), 50);
    assert!(fours.iter().any(|four| four[0] != four[1]));
}

/// The sizes `lengths` holds, each with how often.
fn histogram(lengths: impl IntoIterator<Item = usize>) -> BTreeMap<usize, usize> {
    let mut counts = BTreeMap::new();
    for length in lengths {
        *counts.entry(length).or_insert(0) += 1;
    }
    counts
}

#[test]
fn a_vec_has_a_size_of_each_form_of_range() {
    let exclusive = histogram(draws(&vec(any::<u8>(), 0..12), 3000).iter().map(Vec::len));
    assert_eq!(
        exclusive.keys().copied().collect::<Vec<_>>(),
        (0..12).collect::<Vec<_>>()
    );
    // Both ends come more often than the sizes between them.
    assert!(exclusive[&0] >= 400 && exclusive[&11] >= 400);
    assert!(exclusive[&5] >= 100 && exclusive[&5] < 400);

    let inclusive = histogram(
        draws(&vec(any::<bool>(), 1..=16), 3000)
            .iter()
            .map(Vec::len),
    );
    assert_eq!(
        inclusive.keys().copied().collect::<Vec<_>>(),
        (1..=16).collect::<Vec<_>>()
    );

    let exact = histogram(draws(&vec(0..3_u8, 5), 100).iter().map(Vec::len));
    assert_eq!(exact.keys().copied().collect::<Vec<_>>(), [5]);

    let large = draws(&vec(any::<u8>(), 0..2048), 300);
    assert!(large.iter().all(|bytes| bytes.len() < 2048));
    assert!(large.iter().any(Vec::is_empty) && large.iter().any(|bytes| bytes.len() == 2047));

    let range = SizeRange::from(3..9);
    assert_eq!((range.least(), range.most()), (3, 8));
    let nested = draws(&vec(vec(any::<u8>(), 1..5), 0..3), 500);
    assert!(
        nested
            .iter()
            .flatten()
            .all(|inner| (1..5).contains(&inner.len()))
    );
}

#[test]
fn a_map_and_a_set_reach_every_size_of_their_range() {
    let maps = draws(
        &btree_map("[a-z0-9._-]{1,8}", vec(any::<u8>(), 0..8), 0..3),
        2000,
    );
    let sizes = histogram(maps.iter().map(BTreeMap::len));
    assert_eq!(sizes.keys().copied().collect::<Vec<_>>(), [0, 1, 2]);

    let large = histogram(
        draws(&btree_map(any::<u64>(), 0..3_u8, 0..24), 3000)
            .iter()
            .map(BTreeMap::len),
    );
    assert_eq!(
        large.keys().copied().collect::<Vec<_>>(),
        (0..24).collect::<Vec<_>>()
    );

    // Four values to pick from: every size the range and the values allow.
    let few = select(vec!["docs/**", "src/*", "Cargo.toml", "**"]);
    let sets = draws(&btree_set(few, 0..3), 2000);
    assert_eq!(
        histogram(sets.iter().map(BTreeSet::len))
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    let all = draws(&btree_set(select(vec![1_u8, 2, 3, 4]), 1..=4), 2000);
    assert_eq!(
        histogram(all.iter().map(BTreeSet::len))
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert!(all.iter().flatten().all(|value| (1..=4).contains(value)));

    // Too few distinct values for the least size: the case is rejected, not short.
    let mut rng = TestRng::seeded(1);
    let rejected = btree_set(Just(1_u8), 2..4)
        .generate(&mut rng)
        .expect_err("one value");
    assert!(rejected.message().contains("btree_set"), "{rejected}");
    let rejected = btree_map(Just(1_u8), Just(()), 2..4)
        .generate(&mut rng)
        .expect_err("one key");
    assert!(rejected.message().contains("btree_map"), "{rejected}");
    // Fewer than the size drawn, within the range: the smaller collection.
    let short = draws(&btree_set(0..2_u8, 1..=5), 500);
    assert!(short.iter().all(|set| (1..=2).contains(&set.len())));
}

#[test]
fn select_draws_each_of_its_values_and_nothing_else() {
    let options = vec!["", "a", "b", "c", "}", "fn f() {", "    x += 1;"];
    let picked = draws(&select(options.clone()), 7000);
    assert!(picked.iter().all(|value| options.contains(value)));
    for option in &options {
        let times = count_of(&picked, |value| value == option);
        assert!(
            (700..1300).contains(&times),
            "{option:?} drawn {times} times of 7000"
        );
    }
    let from_slice = draws(&select(&[0x00_u8, 0x0f, 0xa0, 0xab][..]), 400);
    let distinct: BTreeSet<u8> = from_slice.into_iter().collect();
    assert_eq!(
        distinct.into_iter().collect::<Vec<_>>(),
        [0x00, 0x0f, 0xa0, 0xab]
    );
}

#[test]
fn a_subsequence_keeps_the_order_and_the_size() {
    let all = vec![10_u8, 20, 30, 40, 50];
    let chosen = draws(&subsequence(all.clone(), 1..3), 3000);
    for some in &chosen {
        assert!((1..3).contains(&some.len()));
        assert!(
            some.windows(2).all(|pair| pair[0] < pair[1]),
            "{some:?} is in order"
        );
        assert!(some.iter().all(|value| all.contains(value)));
    }
    assert_eq!(
        histogram(chosen.iter().map(Vec::len))
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [1, 2]
    );
    // Every choice of two of the five, about as often as the others.
    let pairs = histogram(
        (chosen.iter().filter(|some| some.len() == 2))
            .map(|some| usize::from(some[0]) * 100 + usize::from(some[1])),
    );
    assert_eq!(pairs.len(), 10);
    let (least, most) = (pairs.values().min().unwrap(), pairs.values().max().unwrap());
    assert!(most < &(least * 2), "{pairs:?}");

    let whole = draws(&subsequence(all.clone(), 0..=5), 2000);
    assert_eq!(histogram(whole.iter().map(Vec::len)).len(), 6);
    assert!(whole.contains(&all));
}

#[test]
fn an_option_is_either() {
    let values = draws(&proptest::option::of(0..3_u8), 1000);
    let none = count_of(&values, Option::is_none);
    assert!((300..700).contains(&none), "{none} of 1000 are None");
    let some: BTreeSet<u8> = values.into_iter().flatten().collect();
    assert_eq!(some.into_iter().collect::<Vec<_>>(), [0, 1, 2]);
}

#[test]
fn map_and_the_filters_keep_what_they_promise() {
    assert_eq!(draws(&Just("x"), 3), ["x", "x", "x"]);
    let doubled = draws(&(0..50_u32).prop_map(|value| value * 2), 500);
    assert!(doubled.iter().all(|value| value % 2 == 0 && *value < 100));

    let names = draws(
        &"[a-z0-9._-]{1,8}".prop_filter("no dot components", |name| name != "." && name != ".."),
        5000,
    );
    assert!(names.iter().all(|name| name != "." && name != ".."));
    let odd = draws(&(0..100_u8).prop_filter("odd", |value| value % 2 == 1), 500);
    assert!(odd.iter().all(|value| value % 2 == 1));

    let halves = draws(
        &(0..100_u8).prop_filter_map("even", |value| (value % 2 == 0).then_some(value / 2)),
        500,
    );
    assert!(halves.iter().all(|value| *value < 50));
    assert!(halves.contains(&0) && halves.contains(&49));

    // A filter nothing passes rejects the case, with its reason.
    let mut rng = TestRng::seeded(5);
    let never = (0..10_u8).prop_filter("never holds", |_| false);
    assert_eq!(never.generate(&mut rng), Err(Reason::from("never holds")));
    let nothing = (0..10_u8).prop_filter_map("makes nothing", |_| None::<u8>);
    assert_eq!(
        nothing.generate(&mut rng),
        Err(Reason::from("makes nothing"))
    );
    // A rejection inside a collection or a tuple rejects the whole value.
    let inside = vec((0..10_u8).prop_filter("never holds", |_| false), 1..3);
    assert_eq!(inside.generate(&mut rng), Err(Reason::from("never holds")));
}

#[test]
fn a_union_honours_its_weights() {
    let even = draws(
        &prop_oneof![Just(1_u8), Just(2), Just(4), 100..=255_u8],
        4000,
    );
    for value in [1, 2, 4] {
        let times = count_of(&even, |drawn| *drawn == value);
        assert!(
            (800..1200).contains(&times),
            "{value} drawn {times} times of 4000"
        );
    }
    assert!((800..1200).contains(&count_of(&even, |drawn| *drawn >= 100)));

    let weighted = draws(&prop_oneof![3 => Just('a'), 1 => Just('b'),], 4000);
    let often = count_of(&weighted, |drawn| *drawn == 'a');
    assert!(
        (2800..3200).contains(&often),
        "weight 3 of 4 drawn {often} times of 4000"
    );

    let ops = draws(
        &prop_oneof![8 => (0..4_u8).prop_map(Some), 1 => Just(None), 0 => Just(Some(9)), 1 => Just(Some(8))],
        5000,
    );
    assert!((3700..4300).contains(&count_of(&ops, |op| op.is_some_and(|n| n < 4))));
    assert!((350..650).contains(&count_of(&ops, Option::is_none)));
    assert!(!ops.contains(&Some(9)), "a weight of 0 is never drawn");
    assert!(ops.contains(&Some(8)));

    // Strategies of different types, a string's among them.
    let mixed = draws(
        &prop_oneof![Just(".".to_owned()), "[a-z]{1,4}(/[a-z0-9_]{1,4}){0,2}",],
        400,
    );
    assert!(mixed.iter().any(|text| text == ".") && mixed.iter().any(|text| text != "."));

    let boxed: BoxedStrategy<u8> = (0..3_u8).boxed();
    let again = boxed.clone();
    let both = draws(
        &Union::new_weighted(vec![(1, boxed), (1, again.boxed())]),
        100,
    );
    assert!(both.iter().all(|value| *value < 3));
}

/// A value that nests.
#[derive(Clone, Debug)]
enum Nested {
    Leaf(u8),
    Branch(Vec<Nested>),
}

impl Nested {
    fn depth(&self) -> u32 {
        match self {
            Self::Leaf(_) => 0,
            Self::Branch(below) => 1 + below.iter().map(Self::depth).max().unwrap_or(0),
        }
    }

    fn leaves(&self) -> usize {
        match self {
            Self::Leaf(byte) => usize::from(*byte > 0).max(1),
            Self::Branch(below) => below.iter().map(Self::leaves).sum(),
        }
    }
}

#[test]
fn recursion_is_no_deeper_than_its_bound() {
    for bound in [0, 1, 4] {
        let nested = any::<u8>()
            .prop_map(Nested::Leaf)
            .prop_recursive(bound, 24, 4, |inner| {
                vec(inner, 1..4).prop_map(Nested::Branch)
            });
        let values = draws(&nested, 3000);
        let depths: BTreeSet<u32> = values.iter().map(Nested::depth).collect();
        assert_eq!(
            depths.into_iter().collect::<Vec<_>>(),
            (0..=bound).collect::<Vec<_>>(),
            "every depth up to {bound}, and none above"
        );
        let most = values.iter().map(Nested::leaves).max().unwrap();
        assert!(
            most <= 3_usize.pow(bound),
            "{most} leaves under a depth of {bound}"
        );
    }
}

#[test]
fn a_tuple_draws_each_of_its_strategies() {
    let (one,) = (Just(1_u8),).generate(&mut TestRng::seeded(0)).unwrap();
    assert_eq!(one, 1);
    let ten = (
        Just(0_u8),
        Just(1_u16),
        Just(2_u32),
        Just(3_u64),
        Just(4_usize),
        Just(5_i8),
        Just(6_i16),
        Just(7_i32),
        Just(8_i64),
        Just("nine"),
    );
    assert_eq!(draws(&ten, 1), [(0, 1, 2, 3, 4, 5, 6, 7, 8, "nine")]);
    let nested = draws(
        &(
            (0..6_usize, 1..4_usize),
            (any::<Index>(), any::<[Index; 4]>()),
            any::<bool>(),
        ),
        200,
    );
    assert!(
        nested
            .iter()
            .all(|((lead, gap), _, _)| *lead < 6 && (1..4).contains(gap))
    );
}

/// Whether `text` is from `least` to `most` characters, each one `allowed` holds of.
fn is_of(text: &str, least: usize, most: usize, allowed: impl Fn(char) -> bool) -> bool {
    (least..=most).contains(&text.chars().count()) && text.chars().all(allowed)
}

#[test]
fn a_regular_expression_draws_strings_it_matches() {
    let name = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
    let names = draws(&"[a-z0-9._-]{1,8}", 4000);
    assert!(names.iter().all(|text| is_of(text, 1, 8, name)));
    assert_eq!(histogram(names.iter().map(String::len)).len(), 8);
    let alphabet: BTreeSet<char> = names.iter().flat_map(|text| text.chars()).collect();
    assert_eq!(alphabet.len(), 26 + 10 + 3);

    let accented = draws(&"[-.0aé]{1,3}", 2000);
    assert!(
        accented
            .iter()
            .all(|text| is_of(text, 1, 3, |c| "-.0aé".contains(c)))
    );
    assert!(accented.iter().any(|text| text == ".") && accented.iter().any(|text| text == ".."));
    assert!(accented.iter().any(|text| text.contains('é')));

    for key in draws(&"[a-z][a-z0-9-]{0,10}", 2000) {
        assert!(key.starts_with(|c: char| c.is_ascii_lowercase()), "{key:?}");
        assert!(is_of(&key, 1, 11, |c| c.is_ascii_lowercase()
            || c.is_ascii_digit()
            || c == '-'));
    }
    assert!(
        draws(&"[0-7]{1,7}", 2000)
            .iter()
            .all(|text| is_of(text, 1, 7, |c| ('0'..='7').contains(&c)))
    );
    assert!(
        draws(&"[a-z0-9/._-]{0,40}", 2000)
            .iter()
            .all(|text| is_of(text, 0, 40, |c| name(c) || c == '/'))
    );

    let printable = draws(&"[ -~]{0,40}", 3000);
    assert!(
        printable
            .iter()
            .all(|text| is_of(text, 0, 40, |c| (' '..='~').contains(&c)))
    );
    let drawn: BTreeSet<char> = printable.iter().flat_map(|text| text.chars()).collect();
    assert_eq!(drawn.len(), 95, "every printable ASCII character");
    assert!(
        printable.iter().any(String::is_empty) && printable.iter().any(|text| text.len() == 40)
    );
    for program in draws(&"[a-z./][ -~]{0,8}", 1000) {
        assert!(program.starts_with(|c: char| c.is_ascii_lowercase() || c == '.' || c == '/'));
        assert!((1..=9).contains(&program.len()));
    }

    let component =
        |part: &str, most: usize, allowed: &dyn Fn(char) -> bool| is_of(part, 1, most, allowed);
    for dir in draws(&"[a-z]{1,4}(/[a-z0-9_]{1,4}){0,2}", 3000) {
        let parts: Vec<&str> = dir.split('/').collect();
        assert!((1..=3).contains(&parts.len()), "{dir:?}");
        assert!(
            component(parts[0], 4, &|c| c.is_ascii_lowercase()),
            "{dir:?}"
        );
        let rest = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        assert!(
            parts[1..].iter().all(|part| component(part, 4, &rest)),
            "{dir:?}"
        );
    }
    let patterns = draws(&"[a-z]{1,3}(/([a-z]{1,3}|\\*)){0,2}(/\\*\\*)?", 4000);
    for pattern in &patterns {
        let body = pattern.strip_suffix("/**").unwrap_or(pattern);
        let parts: Vec<&str> = body.split('/').collect();
        assert!((1..=3).contains(&parts.len()), "{pattern:?}");
        assert!(
            component(parts[0], 3, &|c| c.is_ascii_lowercase()),
            "{pattern:?}"
        );
        let rest = |part: &&str| *part == "*" || component(part, 3, &|c| c.is_ascii_lowercase());
        assert!(parts[1..].iter().all(rest), "{pattern:?}");
    }
    assert!(patterns.iter().any(|pattern| pattern.ends_with("/**")));
    assert!(patterns.iter().any(|pattern| pattern.contains("/*/")));
    assert!(patterns.iter().any(|pattern| !pattern.contains('/')));

    let wide = draws(&"\\PC{0,24}", 4000);
    assert!(
        wide.iter()
            .all(|text| is_of(text, 0, 24, |c| !c.is_control()))
    );
    let characters: Vec<char> = wide.iter().flat_map(|text| text.chars()).collect();
    assert!(characters.contains(&'"') && characters.contains(&'\\') && characters.contains(&' '));
    assert!(
        characters
            .iter()
            .any(|c| !c.is_ascii() && c.len_utf16() == 1)
    );
    assert!(
        characters.iter().any(|c| c.len_utf16() == 2),
        "characters past the first plane"
    );
    assert!(count_of(&characters, char::is_ascii) * 3 > characters.len());

    let exact = draws(&"ab{3}(c|de)?", 300);
    let distinct: BTreeSet<String> = exact.into_iter().collect();
    assert_eq!(
        distinct.into_iter().collect::<Vec<_>>(),
        ["abbb", "abbbc", "abbbde"]
    );
}

#[test]
fn the_same_seed_draws_the_same_values() {
    let strategy = (
        vec((any::<Index>(), "[ -~]{0,12}"), 0..8),
        btree_map(any::<[u8; 4]>(), proptest::option::of(-5..5_i32), 0..6),
        prop_oneof![3 => subsequence(vec![1, 2, 3], 0..=3), 1 => vec(0..9, 2)],
    );
    let (mut first, mut second, mut other) = (
        TestRng::seeded(42),
        TestRng::seeded(42),
        TestRng::seeded(43),
    );
    let mut differs = false;
    for _ in 0..200 {
        let value = strategy.generate(&mut first).unwrap();
        assert_eq!(value, strategy.generate(&mut second).unwrap());
        differs |= value != strategy.generate(&mut other).unwrap();
    }
    assert!(differs, "another seed draws other values");
    assert_eq!(first, second);

    // A test's seed is its name's alone, and stays what it is from one build to the next.
    assert_eq!(seed_of("", None), 0xcbf2_9ce4_8422_2325);
    assert_eq!(seed_of("a", None), 0xaf63_dc4c_8601_ec8c);
    assert_ne!(seed_of("tests::a", None), seed_of("tests::b", None));
    assert_ne!(seed_of("tests::a", Some("1")), seed_of("tests::a", None));
    assert_ne!(
        seed_of("tests::a", Some("1")),
        seed_of("tests::a", Some("2"))
    );
    assert_eq!(
        seed_of("tests::a", Some("1")),
        seed_of("tests::a", Some("1"))
    );

    let mut bytes = (vec![0_u8; 100], vec![0_u8; 100]);
    TestRng::deterministic_rng(RngAlgorithm::ChaCha).fill_bytes(&mut bytes.0);
    TestRng::deterministic_rng(RngAlgorithm::ChaCha).fill_bytes(&mut bytes.1);
    assert_eq!(bytes.0, bytes.1);
    let distinct: BTreeSet<u8> = bytes.0.iter().copied().collect();
    assert!(distinct.len() > 50, "the bytes are not a pattern");
    let mut rng = TestRng::seeded(9);
    assert!((0..1000).all(|_| rng.below(3) < 3));
    assert_ne!(rng.next_u32(), rng.next_u32());
}

#[test]
fn the_case_count_is_the_variables_or_256() {
    assert_eq!(cases_from_env(None), 256);
    assert_eq!(cases_from_env(Some("2000")), 2000);
    assert_eq!(cases_from_env(Some("1")), 1);
    assert_eq!(ProptestConfig::with_cases(24).cases, 24);
    // Whatever the variable holds as this runs, the default settings follow it.
    let variable = std::env::var("PROPTEST_CASES").ok();
    assert_eq!(Config::default().cases, cases_from_env(variable.as_deref()));
    assert_eq!(Config::default().max_global_rejects, 1024);
}

/// How many cases of [`counted`] and [`counted_by_default`] have run.
static COUNTED: AtomicU32 = AtomicU32::new(0);
static COUNTED_BY_DEFAULT: AtomicU32 = AtomicU32::new(0);

/// A check that a body calls with `?`.
fn below_200(value: u8) -> Result<(), TestCaseError> {
    prop_assert!(value < 200, "{} is not below 200", value);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// A block with settings: a pattern left of `in`, a `mut` one, a comma after the last.
    #[test]
    fn a_block_with_settings_runs_its_tests(
        (low, high) in (0..10_u8, 10..20_u8),
        mut bytes in vec(any::<u8>(), 0..4),
    ) {
        bytes.push(low);
        below_200(low + high)?;
        prop_assert!(low < high);
        prop_assert_ne!(bytes.len(), 0);
        prop_assert_eq!(bytes.last(), Some(&low), "the last of {:?}", bytes);
    }

    #[test]
    #[should_panic(expected = "Test failed: 7 is drawn")]
    fn a_false_property_panics(value in 0..10_u8) {
        prop_assert!(value != 7, "{} is drawn", value);
    }

    #[test]
    #[should_panic(expected = "assertion failed: `(left == right)`")]
    fn unequal_values_panic(value in 0..10_u8) {
        prop_assert_eq!(value, value + 1);
    }

    fn counted(value in any::<u8>()) {
        COUNTED.fetch_add(1, Ordering::Relaxed);
        below_200(value / 2)?;
    }
}

proptest! {
    #[test]
    fn a_block_without_settings_runs_its_tests(text in "[a-z]{1,3}", pick in 0usize..4) {
        prop_assert!(!text.is_empty() && pick < 4, "{} {}", text, pick);
    }

    fn counted_by_default(_value in any::<u64>()) {
        COUNTED_BY_DEFAULT.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn a_test_runs_as_many_cases_as_its_settings_say() {
    counted();
    assert_eq!(COUNTED.load(Ordering::Relaxed), 40);
    counted_by_default();
    assert_eq!(
        COUNTED_BY_DEFAULT.load(Ordering::Relaxed),
        Config::default().cases
    );
}

#[test]
fn the_closure_form_runs_where_it_stands() {
    let (cases, sum) = (Cell::new(0_u32), Cell::new(0_u64));
    let limit = 10_u8;
    proptest!(|((low, high) in (0..limit, limit..20), flag in any::<bool>())| {
        cases.set(cases.get() + 1);
        sum.set(sum.get() + u64::from(low) + u64::from(flag));
        prop_assert!(low < high);
        below_200(high)?;
    });
    assert_eq!(cases.get(), Config::default().cases);
    assert!(sum.get() > 0);
}

/// A property that fails of one value in sixteen, checked in one place.
fn not_13_of_16(value: u8) -> Result<(), TestCaseError> {
    prop_assert!(value % 16 != 13, "{} is 13 above a multiple of 16", value);
    Ok(())
}

#[test]
fn a_failure_names_the_case_the_seed_and_the_inputs() {
    let seen = Cell::new(None);
    let runs = Cell::new(0_u32);
    let outcome = check(
        &Config::with_cases(1000),
        "invariants::a_false_property",
        "value, flag",
        &(0..100_u8, any::<bool>()),
        |(value, flag)| {
            runs.set(runs.get() + 1);
            seen.set(Some((value, flag)));
            not_13_of_16(value)
        },
    );
    let failure = outcome.expect_err("one value in sixteen fails").to_string();
    let (value, flag) = seen.get().expect("the failing case ran last");
    assert_eq!(value % 16, 13, "{failure}");
    assert!(runs.get() > 1, "the first case passes: {failure}");
    let start = format!("Test failed: {value} is 13 above a multiple of 16 at ");
    assert!(failure.starts_with(&start), "{failure}");
    assert!(failure.contains("invariants.rs:"), "{failure}");
    assert!(
        failure.contains(&format!("failed in case {}", runs.get())),
        "{failure}"
    );
    let own = seed_of(
        "invariants::a_false_property",
        std::env::var("PROPTEST_RNG_SEED").ok().as_deref(),
    );
    assert!(failure.contains(&format!("(seed {own:#018x}")), "{failure}");
    assert!(
        failure.contains(&format!("after {} passed", runs.get() - 1)),
        "{failure}"
    );
    assert!(failure.contains("not shrunk"), "{failure}");
    let inputs = format!("(value, flag) = {:#?}", (value, flag));
    assert!(failure.ends_with(&inputs), "{failure}\nlacks\n{inputs}");

    // The same test fails in the same case with the same inputs.
    let again = check(
        &Config::with_cases(1000),
        "invariants::a_false_property",
        "value, flag",
        &(0..100_u8, any::<bool>()),
        |(value, _)| not_13_of_16(value),
    );
    assert_eq!(again.unwrap_err().to_string(), failure);

    // An error passed up by `?` fails the case as an assertion does.
    let passed_up = check(
        &Config::with_cases(300),
        "invariants::passed_up",
        "byte",
        &(any::<u8>(),),
        |(byte,)| {
            below_200(byte)?;
            Ok(())
        },
    );
    let text = passed_up.unwrap_err().to_string();
    assert!(
        text.contains("is not below 200") && text.contains("(byte) = ("),
        "{text}"
    );
    let made = check(
        &Config::with_cases(3),
        "invariants::made",
        "byte",
        &(any::<u8>(),),
        |_| Err(TestCaseError::fail("made by hand".to_owned())),
    );
    assert!(
        made.unwrap_err()
            .message()
            .starts_with("Test failed: made by hand.")
    );
    assert_eq!(TestCaseError::fail("a").to_string(), "Case failed: a");
    assert_eq!(
        TestCaseError::reject("b").to_string(),
        "Input rejected at b"
    );
}

#[test]
fn an_assumption_rejects_its_case_and_another_is_drawn() {
    let (runs, passed) = (Cell::new(0_u32), Cell::new(0_u32));
    let outcome = check(
        &Config::with_cases(200),
        "invariants::assumed",
        "value",
        &(0..100_u8,),
        |(value,)| {
            runs.set(runs.get() + 1);
            prop_assume!(value % 2 == 0);
            passed.set(passed.get() + 1);
            prop_assert!(value % 2 == 0);
            Ok(())
        },
    );
    assert_eq!(outcome, Ok(()));
    assert_eq!(passed.get(), 200, "as many cases pass as the settings ask");
    assert!(
        runs.get() > 300 && runs.get() < 600,
        "{} cases drawn",
        runs.get()
    );

    // Too many rejected cases fail the test, whether a body or a strategy rejects them.
    let never = check(
        &Config::with_cases(10),
        "invariants::never",
        "value",
        &(0..100_u8,),
        |(value,)| {
            prop_assume!(value > 100, "{} is too small", value);
            Ok(())
        },
    );
    let text = never.unwrap_err().to_string();
    assert!(
        text.starts_with("Test aborted: invariants::never rejected 1025 cases"),
        "{text}"
    );
    assert!(text.contains("is too small"), "{text}");
    let filtered = (0..100_u8).prop_filter("above the range", |value| *value > 100);
    let runs = Cell::new(0_u32);
    let never = check(
        &Config::with_cases(10),
        "invariants::filtered",
        "value",
        &(filtered,),
        |_| {
            runs.set(runs.get() + 1);
            Ok(())
        },
    );
    let text = never.unwrap_err().to_string();
    assert!(
        text.contains("rejected 1025 cases") && text.ends_with("above the range"),
        "{text}"
    );
    assert_eq!(runs.get(), 0);

    // A filter that passes one value in four costs draws, not cases.
    let rare = (0..100_u8).prop_filter("a multiple of four", |value| value % 4 == 0);
    let runs = Cell::new(0_u32);
    let outcome = check(
        &Config::with_cases(300),
        "invariants::rare",
        "value",
        &(rare,),
        |(value,)| {
            runs.set(runs.get() + 1);
            prop_assert_eq!(value % 4, 0);
            Ok(())
        },
    );
    assert_eq!((outcome, runs.get()), (Ok(()), 300));
}

/// A test that does not pass, and what the shim refuses: each ends in a panic. No test here
/// catches one, so they run where a panic ends the process too. A failure is read as the value
/// [`failures_of`] gives. A panic is held to its message twice: by `#[should_panic]`, which
/// looks for a text in the message, and by [`the_panic_is`], which takes no other message.
mod failures {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;
    use std::ops::RangeInclusive;
    use std::panic::{set_hook, take_hook};
    use std::sync::Once;

    thread_local! {
        /// The message that the next panic of this thread has to have ([`the_panic_is`]).
        static THE_PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// The exit status of a test binary that a panic with another message than
    /// [`the_panic_is`] named has ended: neither a test's that passed nor one's that panicked.
    const ANOTHER_PANIC: i32 = 86;

    /// Holds the next panic of this thread to `message`, all of it and no more, which
    /// `#[should_panic]` cannot ask for. A hook reads the message before the panic unwinds or
    /// ends the process; a test cannot fail from inside a hook, so one with another message ends
    /// the whole process, with [`ANOTHER_PANIC`], after saying on stderr what it was.
    fn the_panic_is(message: &str) {
        static HOOKED: Once = Once::new();

        HOOKED.call_once(|| {
            let before = take_hook();
            set_hook(Box::new(move |info| {
                let wanted = THE_PANIC.with(|wanted| wanted.borrow_mut().take());
                if let Some(wanted) = wanted
                    && info.payload_as_str() != Some(wanted.as_str())
                {
                    // Not `eprintln!`, which Cargo's harness keeps to itself.
                    let _ = writeln!(
                        std::io::stderr(),
                        "the panic of {:?} is not the one it is to be.\n--- it is ---\n{}\n\
                         --- it is to be ---\n{wanted}",
                        std::thread::current().name(),
                        info.payload_as_str().unwrap_or("(no text)"),
                    );
                    std::process::exit(ANOTHER_PANIC);
                }
                before(info);
            }));
        });
        THE_PANIC.with(|wanted| *wanted.borrow_mut() = Some(message.to_owned()));
    }

    proptest! {
        fn a_false_property(value in 0..100_u8, name in "[a-z]{1,3}") {
            prop_assert!(value < 50, "{} is too large for {}", value, name);
        }

        fn a_true_property(value in 0..100_u8) {
            prop_assert!(value < 100);
        }
    }

    /// The failure that `test`, a function `proptest!` made, panics with.
    fn failure_of(test: fn()) -> String {
        let mut failures = failures_of(test);
        assert_eq!(failures.len(), 1, "{failures:?}");
        failures.remove(0).to_string()
    }

    /// The same for a test that is to panic with it, and so may not panic here: an assertion's
    /// message would hold the report, which is the text `#[should_panic]` looks for. A test
    /// with no failure, or more than one, gives a text that no panic has.
    fn the_one_failure_of(test: fn()) -> String {
        match failures_of(test).as_slice() {
            [failure] => failure.to_string(),
            failures => format!("{} failures, not one", failures.len()),
        }
    }

    #[test]
    fn a_false_property_is_reported_with_its_inputs() {
        let text = failure_of(a_false_property);
        let after = text.strip_prefix("Test failed: ").expect(&text);
        let value: u8 = after.split(' ').next().unwrap().parse().expect(&text);
        assert!(value >= 50, "{text}");
        let name = after
            .split(" at ")
            .next()
            .unwrap()
            .rsplit(' ')
            .next()
            .unwrap();
        // The test's name starts with the crate's, which each build names itself.
        assert!(
            text.contains(concat!(
                "\n",
                module_path!(),
                "::a_false_property failed in case "
            )),
            "{text}"
        );
        assert!(
            text.contains("::failures::a_false_property failed in case "),
            "{text}"
        );
        assert!(text.contains("(seed 0x"), "{text}");
        let inputs = format!("(value, name) = {:#?}", (value, name.to_owned()));
        assert!(text.ends_with(&inputs), "{text}\nlacks\n{inputs}");
        // The same failure again: nothing but the name seeds the test.
        assert_eq!(failure_of(a_false_property), text);
    }

    /// The function itself, outside `failures_of`: it panics, with the report read above and
    /// no more.
    #[test]
    #[should_panic(expected = "::failures::a_false_property failed in case ")]
    fn a_false_property_panics_with_its_report() {
        the_panic_is(&the_one_failure_of(a_false_property));
        a_false_property();
    }

    /// The name [`a_fixed_failure`] runs under: the seed's source, so the report is the same in
    /// every build.
    const FIXED: &str = "invariants::a_fixed_failure";

    /// A test whose first case fails, as `proptest!` would have made it: every part of its
    /// report but the seed is fixed text.
    fn a_fixed_failure() {
        run(
            &Config::with_cases(3),
            FIXED,
            "value",
            &(Just(7_u8),),
            |(_value,)| Err(TestCaseError::fail("no")),
        );
    }

    #[test]
    fn what_failures_of_keeps_is_the_whole_report() {
        // The first case draws from the seed itself.
        let seed = seed_of(FIXED, std::env::var("PROPTEST_RNG_SEED").ok().as_deref());
        let report = format!(
            "Test failed: no.\ninvariants::a_fixed_failure failed in case 1 (seed {seed:#018x}, \
             the case's own {seed:#018x}), after 0 passed.\nInputs, as drawn and not shrunk:\n\
             (value) = (\n    7,\n)"
        );
        assert_eq!(failure_of(a_fixed_failure), report);

        // Each failure is kept, in order; a test that passes leaves none, and so does nothing.
        let texts: Vec<String> = failures_of(|| {
            a_fixed_failure();
            a_true_property();
            a_false_property();
        })
        .iter()
        .map(ToString::to_string)
        .collect();
        assert_eq!(texts, [report, failure_of(a_false_property)]);
        assert_eq!(failures_of(a_true_property), Vec::new());

        // One call inside another keeps its own, and the outer one goes on keeping after it.
        let outer = failures_of(|| {
            a_fixed_failure();
            assert_eq!(failures_of(a_fixed_failure).len(), 1);
            a_fixed_failure();
        });
        assert_eq!(outer.len(), 2);
    }

    /// The panic is the report that `failures_of` keeps, to the letter: here its start, up to
    /// the seed, which `PROPTEST_RNG_SEED` changes.
    #[test]
    #[should_panic(
        expected = "Test failed: no.\ninvariants::a_fixed_failure failed in case 1 (seed 0x"
    )]
    fn a_failure_panics_with_the_start_of_its_report() {
        the_panic_is(&the_one_failure_of(a_fixed_failure));
        a_fixed_failure();
    }

    /// And its end, from the seed on.
    #[test]
    #[should_panic(
        expected = "), after 0 passed.\nInputs, as drawn and not shrunk:\n(value) = (\n    7,\n)"
    )]
    fn a_failure_panics_with_the_end_of_its_report() {
        the_panic_is(&the_one_failure_of(a_fixed_failure));
        a_fixed_failure();
    }

    /// A test of each `name: call => "message"`: the call panics, with that message and no
    /// more.
    macro_rules! refused {
        ($($name:ident: $call:expr => $message:literal;)+) => {
            $(
                #[test]
                #[should_panic(expected = $message)]
                fn $name() {
                    the_panic_is($message);
                    let _ = $call;
                }
            )+
        };
    }

    /// A regular expression outside the subset is refused, with what it has and where.
    mod a_regular_expression_with {
        use super::*;

        refused! {
            any_character: ".".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \".\" has `.` where a character is read at character 1, which this shim does not generate (see the module's documentation)";
            a_star: "a*".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a*\" has a repetition with no upper bound at character 2, which this shim does not generate (see the module's documentation)";
            a_plus: "a+".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a+\" has a repetition with no upper bound at character 2, which this shim does not generate (see the module's documentation)";
            a_count_with_no_most: "a{2,}".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a{2,}\" has a repetition with no upper bound at character 5, which this shim does not generate (see the module's documentation)";
            a_negated_class: "[^a]".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"[^a]\" has a negated class at character 2, which this shim does not generate (see the module's documentation)";
            a_digit_escape: "\\d".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"\\\\d\" has a `\\` escape other than `\\PC` and punctuation at character 2, which this shim does not generate (see the module's documentation)";
            a_word_escape: "\\w+".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"\\\\w+\" has a `\\` escape other than `\\PC` and punctuation at character 2, which this shim does not generate (see the module's documentation)";
            a_property_class: "\\pL".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"\\\\pL\" has a `\\` escape other than `\\PC` and punctuation at character 2, which this shim does not generate (see the module's documentation)";
            a_negated_property_class: "\\PL".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"\\\\PL\" has a `\\P` class other than `\\PC` at character 3, which this shim does not generate (see the module's documentation)";
            an_anchor_at_the_start: "^a".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"^a\" has `^` where a character is read at character 1, which this shim does not generate (see the module's documentation)";
            an_anchor_at_the_end: "a$".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a$\" has `$` where a character is read at character 2, which this shim does not generate (see the module's documentation)";
            a_flag_group: "(?i)a".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"(?i)a\" has a group that starts with `?` at character 2, which this shim does not generate (see the module's documentation)";
            a_lazy_count: "a{1,2}?".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a{1,2}?\" has a repetition of a repetition, or a lazy one at character 7, which this shim does not generate (see the module's documentation)";
            a_lazy_option: "a??".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a??\" has a repetition of a repetition, or a lazy one at character 3, which this shim does not generate (see the module's documentation)";
            a_class_in_a_class: "[a-[b]]".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"[a-[b]]\" has a class inside a class at character 4, which this shim does not generate (see the module's documentation)";
            a_range_out_of_order: "[z-a]".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"[z-a]\" has a range whose ends are out of order at character 4, which this shim does not generate (see the module's documentation)";
            a_count_out_of_order: "a{3,2}".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a{3,2}\" has a count whose bounds are out of order at character 6, which this shim does not generate (see the module's documentation)";
            an_open_group: "(a".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"(a\" has a group with no `)` at character 2, which this shim does not generate (see the module's documentation)";
            a_close_with_no_group: "a)".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a)\" has a `)` with no group at character 2, which this shim does not generate (see the module's documentation)";
            an_open_class: "[a".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"[a\" has a class with no `]` at character 2, which this shim does not generate (see the module's documentation)";
            a_count_that_is_no_number: "a{x}".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a{x}\" has a count that is no number at character 2, which this shim does not generate (see the module's documentation)";
            an_empty_class: "[]".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"[]\" has an empty class at character 2, which this shim does not generate (see the module's documentation)";
            a_backslash_at_the_end: "a\\".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a\\\\\" has a `\\` escape other than `\\PC` and punctuation at character 2, which this shim does not generate (see the module's documentation)";
            a_newline_escape: "\\n".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"\\\\n\" has a `\\` escape other than `\\PC` and punctuation at character 2, which this shim does not generate (see the module's documentation)";
            a_newline_escape_in_a_class: "[\\n]".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"[\\\\n]\" has a `\\` escape other than punctuation, in a class at character 3, which this shim does not generate (see the module's documentation)";
            a_count_of_nothing: "{2}".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"{2}\" has `{` where a character is read at character 1, which this shim does not generate (see the module's documentation)";
            a_star_of_nothing: "a|*".generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the regular expression \"a|*\" has `*` where a character is read at character 3, which this shim does not generate (see the module's documentation)";
        }
    }

    /// What cannot be drawn is refused.
    mod what_cannot_be_drawn {
        use super::*;

        refused! {
            an_empty_range: (5..5_u8).generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the range 5..5 is empty";
            an_empty_inclusive_range: RangeInclusive::new(5, 4_i32).generate(&mut TestRng::seeded(0)) =>
                "proptest shim: the range 5..=4 is empty";
            an_empty_size_range: vec(Just(String::new()), 3..3) =>
                "proptest shim: the size range 3..3 is empty";
            a_selection_of_nothing: select(Vec::<String>::new()) =>
                "proptest shim: select needs a value to pick";
            a_subsequence_longer_than_the_values: subsequence(vec![String::new()], 1..3) =>
                "proptest shim: a subsequence of up to 2 of 1 values";
            a_union_of_nothing: Union::<u8>::new_weighted(Vec::new()) =>
                "proptest shim: a union needs a strategy of a weight above 0";
            a_case_count_that_is_no_number: cases_from_env(Some("many")) =>
                "proptest shim: PROPTEST_CASES holds \"many\", which is no case count";
            a_seed_that_is_no_number: seed_of("a", Some("x")) =>
                "proptest shim: PROPTEST_RNG_SEED holds \"x\", which is no seed";
            an_index_below_0: Index::arbitrary(&mut TestRng::seeded(0)).index(0) =>
                "proptest shim: no index is below 0";
            a_number_below_0: TestRng::seeded(0).below(0) =>
                "proptest shim: no number is below 0";
        }
    }
}
