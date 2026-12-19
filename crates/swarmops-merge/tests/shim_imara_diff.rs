//! The imara-diff shim of the Rattle build (`rattle/shims/imara-diff`) against the `imara-diff`
//! crate it stands in for there: the same hunks for every pair of inputs tried.
//!
//! The tests that are not ignored are quick: the fixed cases and a reduced sweep of each kind of
//! random input that is cheap to diff. The ignored tests are the full sweep, with the large
//! files, that the slow suite runs.

#[path = "../../../rattle/shims/imara-diff/src/lib.rs"]
mod mine;

use std::ops::Range;

/// The hunks of a diff as pairs of a range of the first side and a range of the second side.
type Hunks = Vec<(Range<u32>, Range<u32>)>;

/// A file as a list of lines, each with its line ending.
type Lines = Vec<Vec<u8>>;

/// Splits bytes into lines that keep their line ending.
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|&b| b == b'\n')
}

/// The hunks that the crate gives, before and after postprocessing.
fn theirs(algorithm: imara_diff::Algorithm, before: &[u8], after: &[u8]) -> (Hunks, Hunks) {
    let mut input = imara_diff::InternedInput::<&[u8]>::default();
    input.update_before(lines(before));
    input.update_after(lines(after));
    let mut diff = imara_diff::Diff::compute(algorithm, &input);
    let raw = diff.hunks().map(|hunk| (hunk.before, hunk.after)).collect();
    diff.postprocess_no_heuristic(&input);
    let processed = diff
        .hunks()
        .map(|hunk: imara_diff::Hunk| (hunk.before, hunk.after))
        .collect();
    (raw, processed)
}

/// The hunks that the shim gives, before and after postprocessing.
fn ours(algorithm: mine::Algorithm, before: &[u8], after: &[u8]) -> (Hunks, Hunks) {
    let mut input = mine::InternedInput::<&[u8]>::default();
    input.update_before(lines(before));
    input.update_after(lines(after));
    let mut diff = mine::Diff::compute(algorithm, &input);
    let raw = diff.hunks().map(|hunk| (hunk.before, hunk.after)).collect();
    diff.postprocess_no_heuristic(&input);
    let processed = diff
        .hunks()
        .map(|hunk: mine::Hunk| (hunk.before, hunk.after))
        .collect();
    (raw, processed)
}

/// Shows an input in a failure message, unless it is too long to read.
fn show(bytes: &[u8]) -> String {
    if bytes.len() <= 2000 {
        format!("{:?}", String::from_utf8_lossy(bytes))
    } else {
        format!("({} bytes)", bytes.len())
    }
}

/// Fails unless the shim and the crate give the same hunks for the pair, with both algorithms,
/// before and after postprocessing.
fn check(label: &str, before: &[u8], after: &[u8]) {
    let algorithms = [
        (
            "histogram",
            mine::Algorithm::Histogram,
            imara_diff::Algorithm::Histogram,
        ),
        (
            "myers",
            mine::Algorithm::Myers,
            imara_diff::Algorithm::Myers,
        ),
    ];
    for (name, mine_algorithm, their_algorithm) in algorithms {
        let (our_raw, our_processed) = ours(mine_algorithm, before, after);
        let (their_raw, their_processed) = theirs(their_algorithm, before, after);
        assert!(
            our_raw == their_raw,
            "{label}: {name} hunks differ before postprocessing\nbefore: {}\nafter: {}\nshim:  {:?}\ncrate: {:?}",
            show(before),
            show(after),
            first_difference(&our_raw, &their_raw).0,
            first_difference(&our_raw, &their_raw).1,
        );
        assert!(
            our_processed == their_processed,
            "{label}: {name} hunks differ after postprocessing\nbefore: {}\nafter: {}\nshim:  {:?}\ncrate: {:?}",
            show(before),
            show(after),
            first_difference(&our_processed, &their_processed).0,
            first_difference(&our_processed, &their_processed).1,
        );
    }
}

/// The hunks of both lists from the first place at which they differ, a few of each.
fn first_difference<'a>(ours: &'a Hunks, theirs: &'a Hunks) -> (&'a [Hunk], &'a [Hunk]) {
    let same = ours
        .iter()
        .zip(theirs)
        .take_while(|(mine, their)| mine == their)
        .count();
    let our_end = ours.len().min(same + 4);
    let their_end = theirs.len().min(same + 4);
    (&ours[same..our_end], &theirs[same..their_end])
}

/// One hunk as a pair of ranges.
type Hunk = (Range<u32>, Range<u32>);

/// A small deterministic xorshift generator.
struct Rng(u64);

impl Rng {
    /// Returns the next 64 random bits.
    fn step(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Returns a random number below bound.
    fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).unwrap();
        usize::try_from(self.step() % bound).unwrap()
    }

    /// Returns a random number from low to high, both included.
    fn between(&mut self, low: usize, high: usize) -> usize {
        low + self.below(high - low + 1)
    }

    /// Returns true in percent of a hundred calls.
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

/// Joins lines into one file. With open_end, the last line loses its newline.
fn join(lines: &[Vec<u8>], open_end: bool) -> Vec<u8> {
    let mut bytes = lines.concat();
    if open_end && bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    bytes
}

/// Lines that real files repeat a lot.
const COMMON: [&str; 6] = [
    "\n",
    "}\n",
    "    }\n",
    "    return;\n",
    "{\n",
    "        break;\n",
];

/// Returns a line for a file: in common percent of the cases one of the lines that repeat a
/// lot, otherwise one of pool numbered lines.
fn line(rng: &mut Rng, pool: usize, common: usize) -> Vec<u8> {
    if rng.chance(common) {
        COMMON[rng.below(COMMON.len())].as_bytes().to_vec()
    } else {
        format!("line {}\n", rng.below(pool)).into_bytes()
    }
}

/// Returns a file of len lines.
fn file(rng: &mut Rng, len: usize, pool: usize, common: usize) -> Lines {
    (0..len).map(|_| line(rng, pool, common)).collect()
}

/// Returns base after a number of random edits: runs of up to max_run lines are inserted,
/// deleted, replaced, moved or copied.
fn edited(
    rng: &mut Rng,
    base: &[Vec<u8>],
    edits: usize,
    max_run: usize,
    pool: usize,
    common: usize,
) -> Lines {
    let mut lines = base.to_vec();
    for _ in 0..edits {
        let run = rng.between(1, max_run);
        let pos = rng.below(lines.len() + 1);
        let end = lines.len().min(pos + run);
        match rng.below(5) {
            0 => {
                let new = file(rng, run, pool, common);
                lines.splice(pos..pos, new);
            }
            1 => {
                lines.drain(pos..end);
            }
            2 => {
                let len = rng.between(1, max_run);
                let new = file(rng, len, pool, common);
                lines.splice(pos..end, new);
            }
            3 => {
                let moved: Lines = lines.drain(pos..end).collect();
                let target = rng.below(lines.len() + 1);
                lines.splice(target..target, moved);
            }
            _ => {
                let copied = lines[pos..end].to_vec();
                let target = rng.below(lines.len() + 1);
                lines.splice(target..target, copied);
            }
        }
    }
    lines
}

/// Checks a pair of files given as lines, with a random choice of open ends.
fn check_lines(label: &str, rng: &mut Rng, before: &[Vec<u8>], after: &[Vec<u8>]) {
    let before = join(before, rng.chance(10));
    let after = join(after, rng.chance(10));
    check(label, &before, &after);
}

/// The number of pairs of the quick sweep over tiny alphabets.
const TINY_QUICK: usize = 4000;

/// The number of pairs of the quick sweep over edited files.
const EDITED_QUICK: usize = 100;

#[test]
fn fixed_cases() {
    let cases: [(&str, &str); 24] = [
        ("", ""),
        ("", "a\n"),
        ("a\n", ""),
        ("", "a\nb\nc\n"),
        ("a\nb\nc\n", ""),
        ("a\n", "a\n"),
        ("a\nb\nc\n", "a\nb\nc\n"),
        ("a\nb\nc", "a\nb\nc"),
        ("a\nb\nc\n", "a\nb\nc"),
        ("a\nb\nc", "a\nb\nc\n"),
        ("a\nb\nc", "a\nb\nc\nd"),
        ("a\r\nb\r\nc\r\n", "a\nb\nc\n"),
        ("a\nb\nc\n", "a\r\nb\nc\r\n"),
        ("a\r\nb\r\n", "a\r\nb\r\nc\r\n"),
        ("a\nb\nc\n", "a\nc\n"),
        ("a\nc\n", "a\nb\nc\n"),
        ("a\nb\nc\n", "b\nc\n"),
        ("a\nb\nc\n", "a\nb\n"),
        ("a\nb\nc\n", "x\ny\nz\n"),
        ("a\na\na\n", "a\na\n"),
        ("a\na\n", "a\na\na\na\n"),
        ("\n\n\n", "\n\n"),
        ("a\nb\na\nb\na\n", "b\na\nb\na\nb\n"),
        ("x\na\nb\ny\n", "a\nb\nx\ny\na\nb\n"),
    ];
    for (i, (before, after)) in cases.iter().enumerate() {
        check(&format!("fixed {i}"), before.as_bytes(), after.as_bytes());
    }
    println!("fixed_cases: {} pairs", cases.len());
}

/// Checks the given number of pairs of short files over two to four distinct lines.
fn tiny_alphabets_sweep(count: usize) {
    let alphabet: [&[u8]; 4] = [b"a\n", b"b\n", b"c\n", b"\n"];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut pairs = 0;
    for i in 0..count {
        let distinct = rng.between(2, 4);
        let before_len = rng.below(61);
        let before: Lines = (0..before_len)
            .map(|_| alphabet[rng.below(distinct)].to_vec())
            .collect();
        // Half of the pairs are unrelated, half differ by a few small edits, which leaves long
        // runs of equal lines for hunks to slide along.
        let after: Lines = if i % 2 == 0 {
            let after_len = rng.below(61);
            (0..after_len)
                .map(|_| alphabet[rng.below(distinct)].to_vec())
                .collect()
        } else {
            let mut after = before.clone();
            for _ in 0..rng.between(1, 4) {
                let pos = rng.below(after.len() + 1);
                if rng.chance(50) || pos == after.len() {
                    after.insert(pos, alphabet[rng.below(distinct)].to_vec());
                } else {
                    after.remove(pos);
                }
            }
            after
        };
        check_lines(&format!("tiny {i}"), &mut rng, &before, &after);
        pairs += 1;
    }
    println!("tiny_alphabets: {pairs} pairs");
}

#[test]
fn tiny_alphabets() {
    tiny_alphabets_sweep(TINY_QUICK);
}

#[test]
#[ignore = "slow: the full sweep against the imara-diff crate"]
fn tiny_alphabets_full() {
    tiny_alphabets_sweep(12_000);
}

/// Checks the given number of pairs made by randomly editing a file of 50 to 2000 lines.
fn edited_files_sweep(count: usize) {
    let mut rng = Rng(0x0123_4567_89AB_CDEF);
    let mut pairs = 0;
    for i in 0..count {
        let len = rng.between(50, 2000);
        // A small pool makes numbered lines repeat, a large one makes most of them unique.
        let pool = [len / 10 + 1, len, len * 20][rng.below(3)];
        let common = [0, 10, 30, 60][rng.below(4)];
        let base = file(&mut rng, len, pool, common);
        let edits = rng.between(1, 25);
        let max_run = [3, 20, 150][rng.below(3)];
        let after = edited(&mut rng, &base, edits, max_run, pool, common);
        check_lines(&format!("edited {i}"), &mut rng, &base, &after);
        pairs += 1;
    }
    println!("edited_files: {pairs} pairs");
}

#[test]
fn edited_files() {
    edited_files_sweep(EDITED_QUICK);
}

#[test]
#[ignore = "slow: the full sweep against the imara-diff crate"]
fn edited_files_full() {
    edited_files_sweep(500);
}

/// Returns a file in which one line repeats the given number of times, with other lines
/// between the repeats in other percent of the gaps.
fn repeating(rng: &mut Rng, repeats: usize, other: usize, pool: usize) -> Lines {
    let mut lines = Lines::new();
    for _ in 0..repeats {
        lines.push(b"again\n".to_vec());
        while rng.chance(other) {
            lines.push(line(rng, pool, 20));
        }
    }
    lines
}

/// Checks files in which lines repeat more often than the histogram allows: for each number in
/// repeats, rounds pairs in which one line repeats that often, then all_repeated pairs in
/// which every line does, then blocks pairs in which only stretches of the file do.
fn repeated_lines_sweep(repeats: &[usize], rounds: usize, all_repeated: usize, blocks: usize) {
    let mut rng = Rng(0xDEAD_BEEF_CAFE_F00D);
    let mut pairs = 0;

    // One line repeats around the occurrence limit of the histogram and far above it, alone
    // or between other lines.
    for (i, &count) in repeats.iter().enumerate() {
        for round in 0..rounds {
            let other = [0, 5, 30, 60][round % 4];
            let pool = [5, 200, 100_000][rng.below(3)];
            let base = repeating(&mut rng, count, other, pool);
            let after = if round % 3 == 0 {
                let count = count + rng.below(5);
                repeating(&mut rng, count, other, pool)
            } else {
                let edits = rng.between(1, 15);
                edited(&mut rng, &base, edits, 30, pool, 20)
            };
            let label = format!("repeated {i}/{round}");
            check_lines(&label, &mut rng, &base, &after);
            pairs += 1;
        }
    }

    // Every line repeats above the limit, so the whole diff falls back on Myers.
    for i in 0..all_repeated {
        let distinct = rng.between(1, 4);
        let before_len = rng.between(65, 1500);
        let after_len = rng.between(65, 1500);
        let before = file(&mut rng, before_len, distinct, 0);
        let after = if i % 2 == 0 {
            file(&mut rng, after_len, distinct, 0)
        } else {
            let edits = rng.between(1, 40);
            edited(&mut rng, &before, edits, 10, distinct, 0)
        };
        check_lines(&format!("all repeated {i}"), &mut rng, &before, &after);
        pairs += 1;
    }

    // Blocks of unique lines between long runs of lines that repeat above the limit, so the
    // fallback runs on parts of the input.
    for i in 0..blocks {
        let mut before = Lines::new();
        for _ in 0..rng.between(2, 6) {
            let unique = rng.between(1, 40);
            before.extend(file(&mut rng, unique, 1_000_000, 0));
            let heavy = rng.between(70, 600);
            before.extend(file(&mut rng, heavy, 3, 0));
        }
        let edits = rng.between(1, 30);
        let after = edited(&mut rng, &before, edits, 40, 3, 0);
        check_lines(&format!("blocks {i}"), &mut rng, &before, &after);
        pairs += 1;
    }
    println!("repeated_lines: {pairs} pairs");
}

#[test]
fn repeated_lines() {
    repeated_lines_sweep(&[62, 63, 64, 65, 66, 129, 300, 1001], 4, 60, 15);
}

#[test]
#[ignore = "slow: the full sweep against the imara-diff crate"]
fn repeated_lines_full() {
    let repeats = [
        60, 62, 63, 64, 65, 66, 70, 100, 127, 128, 129, 300, 1001, 1500, 3000,
    ];
    repeated_lines_sweep(&repeats, 12, 300, 60);
}

#[test]
#[ignore = "slow: the full sweep against the imara-diff crate"]
fn large_files() {
    let mut rng = Rng(0x0F1E_2D3C_4B5A_6978);
    let mut pairs = 0;

    // Mostly unique lines with many small edits.
    let base = file(&mut rng, 40_000, 2_000_000, 15);
    let after = edited(&mut rng, &base, 600, 12, 2_000_000, 15);
    check_lines("large unique", &mut rng, &base, &after);
    pairs += 1;

    // Mostly unique lines with a few big edits.
    let base = file(&mut rng, 25_000, 1_000_000, 30);
    let after = edited(&mut rng, &base, 40, 2000, 1_000_000, 30);
    check_lines("large runs", &mut rng, &base, &after);
    pairs += 1;

    // Unrelated files over two lines: Myers alone, far past its cost limit.
    let before = file(&mut rng, 20_000, 2, 0);
    let after = file(&mut rng, 21_000, 2, 0);
    check_lines("large two lines", &mut rng, &before, &after);
    pairs += 1;

    // Unrelated files over 150 lines, each above the limit of the histogram.
    let before = file(&mut rng, 22_000, 150, 0);
    let after = file(&mut rng, 20_500, 150, 0);
    check_lines("large 150 lines", &mut rng, &before, &after);
    pairs += 1;

    // Lines that repeat above the limit with edits that move long runs.
    let base = file(&mut rng, 30_000, 300, 20);
    let after = edited(&mut rng, &base, 200, 400, 300, 20);
    check_lines("large repeated", &mut rng, &base, &after);
    pairs += 1;

    // One line on every other row, the rest unique, with edits.
    let base = repeating(&mut rng, 15_000, 50, 5_000_000);
    let after = edited(&mut rng, &base, 300, 50, 5_000_000, 5);
    check_lines("large one heavy line", &mut rng, &base, &after);
    pairs += 1;

    // Files with nothing in common.
    let before = file(&mut rng, 20_000, 1_000_000, 0);
    let after: Lines = (0..20_000)
        .map(|i| format!("other {i}\n").into_bytes())
        .collect();
    check_lines("large disjoint", &mut rng, &before, &after);
    pairs += 1;

    println!("large_files: {pairs} pairs");
}

#[test]
#[ignore = "slow: the full sweep against the imara-diff crate"]
fn myers_snake_heuristic() {
    // The heuristic that ends the search for a split at a good snake only runs once the edit
    // cost is above 256, and the cost limit is that low unless the two files have more than
    // 130 thousand lines together. Every line occurs too often for the histogram, but not
    // often enough to count as common, so all of these lines reach the search.
    let mut rng = Rng(0x1357_9BDF_0246_8ACE);
    let mut pairs = 0;
    for (i, pool) in [400, 500].into_iter().enumerate() {
        let len = rng.between(68_000, 75_000);
        let base = file(&mut rng, len, pool, 0);
        let edits = rng.between(150, 400);
        let max_run = [3000, 1200][i];
        let after = edited(&mut rng, &base, edits, max_run, pool, 0);
        check_lines(&format!("snake heuristic {i}"), &mut rng, &base, &after);
        pairs += 1;
    }

    // Long stretches that are equal on both sides make the files large at little cost. Between
    // them sit parts that take more than 256 edits: stretches with many small edits, which
    // leave snakes behind, next to stretches that have nothing to do with each other, which
    // keep the two searches from meeting early.
    let pool = 1000;
    for i in 0..24 {
        let mut before = vec![b"first before\n".to_vec()];
        let mut after = vec![b"first after\n".to_vec()];
        let parts = rng.between(6, 14);
        for _ in 0..parts {
            for _ in 0..rng.between(1, 3) {
                if rng.chance(55) {
                    let len = rng.between(100, 2500);
                    let stretch = file(&mut rng, len, pool, 0);
                    let edits = rng.between(20, 220);
                    let max_run = rng.between(1, 3);
                    after.extend(edited(&mut rng, &stretch, edits, max_run, pool, 0));
                    before.extend(stretch);
                } else {
                    let before_len = rng.below(900);
                    before.extend(file(&mut rng, before_len, pool, 0));
                    let after_len = rng.below(900);
                    after.extend(file(&mut rng, after_len, pool, 0));
                }
            }
            let filler = file(&mut rng, 140_000 / parts, pool, 0);
            before.extend(filler.iter().cloned());
            after.extend(filler);
        }
        before.push(b"last before\n".to_vec());
        after.push(b"last after\n".to_vec());
        check_lines(&format!("snake parts {i}"), &mut rng, &before, &after);
        pairs += 1;
    }
    println!("myers_snake_heuristic: {pairs} pairs");
}
