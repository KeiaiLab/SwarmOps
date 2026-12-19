//! The diffy shim of the Rattle build (`rattle/shims/diffy`) against the `diffy` crate it stands in
//! for there: the same merge, or the same text with its conflicts marked, byte for byte, for
//! every triple of texts tried.
//!
//! The tests that are not ignored are quick: the fixed cases and a reduced sweep of each kind of
//! random triple. The ignored test is the full sweep, which the slow suite runs.

#[path = "../../../rattle/shims/diffy/src/lib.rs"]
mod mine;

/// A source of numbers that gives the same ones in every run.
struct Rng(u64);

impl Rng {
    /// The next number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number below `limit`.
    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(limit).unwrap()).unwrap()
    }

    /// One line of `alphabet` different contents, most often ended by `\n`.
    fn line(&mut self, alphabet: usize) -> String {
        const CONTENTS: [&str; 8] = ["a", "b", "", "}", "    x += 1;", "c", "é ☃", "<<<<<<< ours"];
        let content = CONTENTS[self.below(alphabet)];
        let end = if self.below(12) == 0 { "\r\n" } else { "\n" };
        [content, end].concat()
    }

    /// Up to `most` lines of `alphabet` different contents.
    fn lines(&mut self, most: usize, alphabet: usize) -> Vec<String> {
        (0..self.below(most + 1))
            .map(|_| self.line(alphabet))
            .collect()
    }

    /// `lines` after up to `most` edits: a line or a block of lines added, dropped, replaced
    /// or said twice.
    fn edited(&mut self, lines: &[String], most: usize, alphabet: usize) -> Vec<String> {
        let mut lines = lines.to_vec();
        for _ in 0..self.below(most + 1) {
            let at = self.below(lines.len() + 1);
            let len = self.below(3).min(lines.len() - at);
            match self.below(4) {
                0 => {
                    let added = self.lines(3, alphabet);
                    lines.splice(at..at, added);
                }
                1 => {
                    lines.drain(at..at + len);
                }
                2 => {
                    let with = self.lines(2, alphabet);
                    lines.splice(at..at + len, with);
                }
                _ => {
                    let again = lines[at..at + len].to_vec();
                    lines.splice(at..at, again);
                }
            }
        }
        lines
    }

    /// The text of `lines`; one time in five without its last line end.
    fn text(&mut self, lines: &[String]) -> String {
        let mut text = lines.concat();
        if self.below(5) == 0 && text.ends_with('\n') {
            text.pop();
        }
        text
    }
}

/// Holds the shim's merge of the three texts to the crate's, and says whether they merge clean.
fn compare(ancestor: &str, ours: &str, theirs: &str) -> bool {
    let merged = mine::merge(ancestor, ours, theirs);
    assert_eq!(
        merged,
        diffy::merge(ancestor, ours, theirs),
        "ancestor {ancestor:?}\nours {ours:?}\ntheirs {theirs:?}"
    );
    merged.is_ok()
}

/// `rounds` triples of each kind from `seed`: two sides edited from one ancestor, and three
/// texts that have nothing to do with each other but their few lines.
fn sweep(seed: u64, rounds: usize) {
    let mut rng = Rng(seed);
    let mut clean = 0;
    for _ in 0..rounds {
        let alphabet = 2 + rng.below(7);
        let most = [4, 12, 40][rng.below(3)];
        let base = rng.lines(most, alphabet);
        let ours = rng.edited(&base, 4, alphabet);
        let theirs = rng.edited(&base, 4, alphabet);
        clean += usize::from(compare(
            &rng.text(&base),
            &rng.text(&ours),
            &rng.text(&theirs),
        ));

        let (a, b, c) = (
            rng.lines(10, alphabet),
            rng.lines(10, alphabet),
            rng.lines(10, alphabet),
        );
        clean += usize::from(compare(&rng.text(&a), &rng.text(&b), &rng.text(&c)));
    }
    // Both outcomes are tried, a fifth of the triples each at the least.
    let triples = 2 * rounds;
    assert!(
        5 * clean >= triples && 5 * (triples - clean) >= triples,
        "{clean} of {triples} merge clean"
    );
}

#[test]
fn the_shim_merges_as_the_crate_on_fixed_cases() {
    let cases = [
        ("", "", ""),
        ("", "a\n", ""),
        ("", "a\n", "a\n"),
        ("", "a\n", "b\n"),
        ("a\n", "", ""),
        ("a\n", "", "b\n"),
        ("a\nb\nc\n", "a\nB\nc\n", "a\nb\nC\n"),
        ("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"),
        ("a\nb\nc\n", "a\nb\nc\nd\n", "0\na\nb\nc\n"),
        ("a\nb\nc\n", "a\nx\nc\n", "a\ny\nc\n"),
        ("a\nb\nc\n", "a\nx\nc\n", "a\nx\nc\n"),
        ("a\nb\nc", "a\nb\nc\n", "a\nb\nc"),
        ("a\nb\nc", "a\nb\nx", "a\nb\ny"),
        ("a\r\nb\r\n", "a\nb\r\n", "a\r\nb\n"),
        ("a\na\na\n", "a\na\n", "a\na\na\na\n"),
        ("a\nb\na\nb\n", "b\na\nb\na\n", "a\nb\nb\na\n"),
    ];
    for (ancestor, ours, theirs) in cases {
        compare(ancestor, ours, theirs);
        compare(ancestor, theirs, ours);
    }
}

#[test]
fn the_shim_merges_as_the_crate_on_random_texts() {
    sweep(0x2545_f491_4f6c_dd1d, 4_000);
}

#[test]
#[ignore = "slow: the full sweep against the diffy crate"]
fn the_shim_merges_as_the_crate_on_the_full_sweep() {
    for seed in 1..=8_u64 {
        sweep(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15), 50_000);
    }
}
