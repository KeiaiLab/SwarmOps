//! The part of imara-diff 0.2.0 that SwarmOps calls, ported to safe Rust without dependencies.
//!
//! imara-diff is Copyright its authors and licensed under Apache-2.0.
//!
//! The port keeps the algorithms of the crate unchanged: the histogram diff, the Myers diff it
//! falls back on for tokens that occur too often, and the postprocessing that slides and merges
//! hunks. `crates/swarmops-merge/tests/shim_imara_diff.rs` holds it to the crate: the same hunks for
//! every pair of inputs tried there.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::slice;

use self::util::{common_postfix, common_prefix, to_u32};

mod histogram;
mod middle_snake;
mod myers;
mod postprocess;
mod preprocess;
mod util;

/// The algorithm that computes the edit sequence of a diff.
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
#[non_exhaustive]
pub enum Algorithm {
    /// A variant of the patience diff that uses a histogram to find the least common run of
    /// tokens the two sides share. It falls back on Myers for parts where every shared token
    /// occurs 64 times or more.
    #[default]
    Histogram,
    /// The linear space variant of the Myers algorithm, with the preprocessing and the
    /// heuristics that git and GNU diff use.
    Myers,
}

/// Two lists of interned tokens that a diff is computed from.
///
/// Every distinct token gets a number in the order of its first appearance, so the algorithms
/// compare numbers instead of token data.
pub struct InternedInput<T> {
    /// The numbers of the tokens of the first side.
    before: Vec<u32>,
    /// The numbers of the tokens of the second side.
    after: Vec<u32>,
    /// The number of every token seen so far.
    interner: HashMap<T, u32>,
}

impl<T> Default for InternedInput<T> {
    fn default() -> Self {
        Self {
            before: Vec::new(),
            after: Vec::new(),
            interner: HashMap::new(),
        }
    }
}

impl<T: Eq + Hash> InternedInput<T> {
    /// Replaces the first side with the interned tokens that input yields.
    pub fn update_before(&mut self, input: impl Iterator<Item = T>) {
        self.before.clear();
        for token in input {
            let interned = intern(&mut self.interner, token);
            self.before.push(interned);
        }
    }

    /// Replaces the second side with the interned tokens that input yields.
    pub fn update_after(&mut self, input: impl Iterator<Item = T>) {
        self.after.clear();
        for token in input {
            let interned = intern(&mut self.interner, token);
            self.after.push(interned);
        }
    }
}

/// Returns the number of token, giving it the next free number when it is new.
fn intern<T: Eq + Hash>(interner: &mut HashMap<T, u32>, token: T) -> u32 {
    let next = to_u32(interner.len());
    *interner.entry(token).or_insert(next)
}

/// The edit sequence that turns the first side of an input into the second side.
#[derive(Default)]
pub struct Diff {
    /// Whether each token of the first side is removed.
    removed: Vec<bool>,
    /// Whether each token of the second side is added.
    added: Vec<bool>,
}

impl Diff {
    /// Computes the edit sequence that turns input.before into input.after with algorithm.
    pub fn compute<T>(algorithm: Algorithm, input: &InternedInput<T>) -> Diff {
        let mut diff = Diff {
            removed: vec![false; input.before.len()],
            added: vec![false; input.after.len()],
        };
        // The tokens both sides start and end with are unchanged, so only the middle is diffed.
        let prefix = common_prefix(&input.before, &input.after);
        let postfix = common_postfix(&input.before[prefix..], &input.after[prefix..]);
        let before_end = input.before.len() - postfix;
        let after_end = input.after.len() - postfix;
        let before = &input.before[prefix..before_end];
        let after = &input.after[prefix..after_end];
        let removed = &mut diff.removed[prefix..before_end];
        let added = &mut diff.added[prefix..after_end];
        match algorithm {
            Algorithm::Histogram => {
                histogram::diff(before, after, removed, added, input.interner.len());
            }
            Algorithm::Myers => myers::diff(before, after, removed, added, false),
        }
        diff
    }

    /// Makes the diff easier to read without changing its size.
    ///
    /// A hunk that can move up or down, because the token it loses at one end equals the token
    /// it gains at the other, is merged with the hunks it reaches, aligned with a removal to
    /// form a single modification where possible, and otherwise moved as far down as it goes.
    pub fn postprocess_no_heuristic<T>(&mut self, input: &InternedInput<T>) {
        postprocess::run(&mut self.added, &self.removed, &input.after);
        postprocess::run(&mut self.removed, &self.added, &input.before);
    }

    /// Returns an iterator over the changed hunks of the diff, in the order of the input.
    pub fn hunks(&self) -> HunkIter<'_> {
        HunkIter {
            removed: self.removed.iter(),
            added: self.added.iter(),
            pos_before: 0,
            pos_after: 0,
        }
    }
}

/// A single change: a range of tokens of the first side that a range of tokens of the second
/// side replaces. Either range can be empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Hunk {
    /// The removed tokens, as positions in the first side.
    pub before: Range<u32>,
    /// The added tokens, as positions in the second side.
    pub after: Range<u32>,
}

/// Yields the hunks of a diff in increasing order of position.
pub struct HunkIter<'diff> {
    /// The removal flags not yet visited.
    removed: slice::Iter<'diff, bool>,
    /// The addition flags not yet visited.
    added: slice::Iter<'diff, bool>,
    /// The position in the first side of the next flag in removed.
    pos_before: usize,
    /// The position in the second side of the next flag in added.
    pos_after: usize,
}

impl Iterator for HunkIter<'_> {
    type Item = Hunk;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // Each count also consumes the unchanged token that ends the run, if there is one.
            let removed = self
                .removed
                .by_ref()
                .take_while(|&&removed| removed)
                .count();
            let added = self.added.by_ref().take_while(|&&added| added).count();
            if removed != 0 || added != 0 {
                let start_before = self.pos_before;
                let start_after = self.pos_after;
                self.pos_before += removed;
                self.pos_after += added;
                let hunk = Hunk {
                    before: to_u32(start_before)..to_u32(self.pos_before),
                    after: to_u32(start_after)..to_u32(self.pos_after),
                };
                self.pos_before += 1;
                self.pos_after += 1;
                return Some(hunk);
            } else if self.removed.as_slice().is_empty() && self.added.as_slice().is_empty() {
                return None;
            }
            self.pos_before += 1;
            self.pos_after += 1;
        }
    }
}
