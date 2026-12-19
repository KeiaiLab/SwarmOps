// The forms SwarmOps' tests write, in one piece of source that `against_real.rs` compiles twice:
// once with `pt` naming the shim, once with it naming proptest 1.12. What compiles and passes
// with both is written the same way for both.

use pt::prelude::*;
use pt::sample::Index;
use pt::test_runner::{RngAlgorithm, TestRng};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    File,
    Exec,
    Symlink,
}

#[derive(Clone, Debug)]
enum Edit {
    Insert(Index, Vec<u8>),
    Delete(Index),
}

#[derive(Clone, Debug)]
enum Node {
    Leaf(&'static str, Vec<u8>),
    Dir(BTreeMap<String, Node>),
}

impl Node {
    fn depth(&self) -> u32 {
        match self {
            Self::Leaf(mode, bytes) => u32::from(mode.is_empty() && bytes.len() > 6),
            Self::Dir(below) => 1 + below.values().map(Self::depth).max().unwrap_or(0),
        }
    }
}

fn line() -> impl Strategy<Value = Vec<u8>> {
    let contents = prop::sample::select(vec!["", "a", "b", "c", "}", "fn f() {", "    x += 1;"]);
    let ends = prop::sample::select(vec!["\n", "\r\n"]);
    (contents, ends).prop_map(|(content, end)| [content, end].concat().into_bytes())
}

fn content() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        3 => (prop::collection::vec(line(), 0..16), any::<bool>())
            .prop_map(|(lines, ends)| if ends { lines.concat() } else { Vec::new() }),
        1 => prop::collection::vec(any::<u8>(), 0..48),
    ]
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        (any::<Index>(), line()).prop_map(|(at, line)| Edit::Insert(at, line)),
        any::<Index>().prop_map(Edit::Delete),
    ]
}

fn name() -> impl Strategy<Value = String> {
    "[-.0aé]{1,3}".prop_filter("a path component", |name| name != "." && name != "..")
}

fn dir() -> impl Strategy<Value = BTreeMap<String, Node>> {
    let mode = prop_oneof![Just("100644"), Just("100755"), Just("120000")];
    let leaf = (mode, pt::collection::vec(any::<u8>(), 0..6))
        .prop_map(|(mode, bytes)| Node::Leaf(mode, bytes));
    let node = leaf.prop_recursive(4, 24, 4, |inner| {
        pt::collection::btree_map(name(), inner, 1..4).prop_map(Node::Dir)
    });
    pt::collection::btree_map(name(), node, 0..5)
}

fn key() -> impl Strategy<Value = [u8; 32]> {
    (
        prop::sample::select(&[0x00_u8, 0x0f, 0xa0, 0xab][..]),
        prop::sample::select(&[0x00_u8, 0x01, 0xff][..]),
        any::<[u8; 30]>(),
    )
        .prop_map(|(first, second, rest)| {
            let mut key = [0; 32];
            key[0] = first;
            key[1] = second;
            key[2..].copy_from_slice(&rest);
            key
        })
}

fn overlapping() -> impl Strategy<Value = (usize, usize)> {
    (
        (0..6_usize, 1..6_usize, 0..6_usize),
        (any::<Index>(), any::<[Index; 4]>()),
        (0..3_usize, 0..3_usize),
    )
        .prop_filter_map(
            "two deletions of the same lines are the same change",
            |((lead, window, _tail), (shared, ends), (ours, theirs))| {
                let shared = shared.index(window);
                if ours == 0 && theirs == 0 {
                    return None;
                }
                Some((lead + ends[0].index(shared + 1), lead + window))
            },
        )
}

type Written = (Vec<String>, String, u32, std::collections::BTreeSet<String>);

fn definition() -> impl Strategy<Value = Written> {
    let arg = "[ -~]{0,12}";
    let argv = ("[a-z./][ -~]{0,8}", pt::collection::vec(arg, 0..4)).prop_map(
        |(program, mut rest)| {
            rest.insert(0, program);
            rest
        },
    );
    let dir = prop_oneof![Just(".".to_owned()), "[a-z]{1,4}(/[a-z0-9_]{1,4}){0,2}",];
    let pattern = "[a-z]{1,3}(/([a-z]{1,3}|\\*)){0,2}(/\\*\\*)?";
    let inputs = pt::collection::btree_set(pattern, 0..4);
    (argv, dir, 1..=3600_u32, inputs)
}

fn checked(index: usize, size: usize) -> Result<(), TestCaseError> {
    prop_assert_eq!(index.min(size), index, "{} is below {}", index, size);
    Ok(())
}

fn parsed(text: &str) -> Result<u8, std::num::ParseIntError> {
    text.parse()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// A doc comment, a pattern on the left of `in`, a comma after the last parameter.
    #[test]
    fn a_block_with_settings(
        (base, side) in (content(), content()),
        edits in prop::collection::vec(edit(), 0..5),
        stage in pt::option::of(pt::sample::select(vec![Kind::File, Kind::Exec, Kind::Symlink])),
    ) {
        for edit in &edits {
            let (at, added) = match edit {
                Edit::Insert(at, line) => (at, line.len()),
                Edit::Delete(at) => (at, 0),
            };
            checked(at.index(base.len() + 1), base.len() + 1 + added)?;
        }
        prop_assert!(side.len() < 16 * 13, "{:?}", side);
        prop_assert_ne!(edits.len(), 5, "{:?}", stage);
    }

    #[test]
    fn nested_values(dir in dir(), keys in prop::collection::vec((key(), 1..=16_usize), 0..16)) {
        let depth = dir.values().map(Node::depth).max().unwrap_or(0);
        prop_assert!(depth <= 4, "a depth of {}", depth);
        for (key, nibbles) in &keys {
            prop_assert!([0x00, 0x0f, 0xa0, 0xab].contains(&key[0]) && (1..=16).contains(nibbles));
        }
    }
}

proptest! {
    #[test]
    fn a_block_without_settings(
        defs in pt::collection::btree_map("[a-z0-9][a-z0-9_-]{0,10}", definition(), 0..6)
    ) {
        for (name, (argv, dir, timeout_s, inputs)) in &defs {
            prop_assert!(!name.is_empty() && !argv.is_empty() && !dir.is_empty());
            prop_assert!((1..=3600).contains(timeout_s) && inputs.len() < 4, "{}", name);
        }
    }

    #[test]
    fn strings_and_numbers(text in "\\PC{0,24}", n in any::<i64>(), key in "\\PC{0,8}", pick in 0usize..4) {
        prop_assume!(n != 0);
        let digits = parsed(&pick.to_string()).map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(usize::from(digits), pick);
        prop_assert!(text.chars().count() <= 24 && key.chars().count() <= 8);
    }

    #[test]
    fn samples(
        (lead, window) in overlapping(),
        stages in pt::sample::subsequence(vec![Kind::File, Kind::Exec, Kind::Symlink], 1..3),
        bytes in pt::collection::vec(prop_oneof![Just(b'\n'), any::<u8>()], 0..64),
        kind in prop_oneof![Just(1_u8), Just(2), Just(4), any::<u8>()],
        picks in prop::collection::vec(any::<prop::sample::Index>(), 0..16),
        offset in -50_400i32..=50_400,
        (flag, generation, id) in (any::<bool>(), any::<u64>(), any::<[u8; 20]>()),
    ) {
        prop_assert!(lead <= window + 6);
        prop_assert!(stages.windows(2).all(|pair| pair[0] < pair[1]) && (1..3).contains(&stages.len()));
        prop_assert!(bytes.len() < 64 && picks.len() < 16);
        prop_assert!((-50_400..=50_400).contains(&offset));
        prop_assert_eq!(id.len() + usize::from(flag) - usize::from(flag), 20, "{} {}", kind, generation);
    }
}

#[test]
fn the_closure_form() {
    let most = 12;
    let seen = std::cell::Cell::new(0_u32);
    proptest!(|((b, x) in (0..most, 0..most), a in pt::collection::vec(0..3_u8, 0..most))| {
        seen.set(seen.get() + 1);
        prop_assert!(b < most && x < most);
        prop_assert_eq!(a.len().min(most), a.len());
    });
    assert!(seen.get() > 0);
}

#[test]
fn deterministic_bytes() {
    use pt::prelude::Rng;
    let mut out = (vec![0; 64], vec![0; 64]);
    TestRng::deterministic_rng(RngAlgorithm::ChaCha).fill_bytes(&mut out.0);
    TestRng::deterministic_rng(RngAlgorithm::ChaCha).fill_bytes(&mut out.1);
    assert_eq!(out.0, out.1);
    assert!(out.0.iter().any(|byte| *byte != 0));
}
