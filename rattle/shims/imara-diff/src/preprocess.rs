//! The preprocessing of the Myers diff: tokens that cannot match anything are marked as changed
//! up front and left out of the search.

use super::util::sqrt;

/// The largest limit above which a token counts as common.
const MAX_EQLIMIT: usize = 1024;

/// The number of tokens around a common token that decide whether it is left out.
const WINDOW_SIZE: usize = 100;

/// A file without the tokens that were marked as changed up front.
pub(super) struct PreprocessedFile {
    /// The position in the original file of each token that is kept.
    pub(super) indices: Vec<usize>,
    /// The tokens that are kept.
    pub(super) tokens: Vec<u32>,
}

/// Marks the tokens of each side that cannot match as changed and returns what is left of
/// both sides.
pub(super) fn preprocess(
    before: &[u32],
    after: &[u32],
    removed: &mut [bool],
    added: &mut [bool],
) -> (PreprocessedFile, PreprocessedFile) {
    let (occurrences_before, occurrences_after) = token_occurrences(before, after);
    let file1 = prune_unmatched_tokens(before, &occurrences_before, removed);
    let file2 = prune_unmatched_tokens(after, &occurrences_after, added);
    (file1, file2)
}

/// How often a token of one file occurs in the other file.
#[derive(Clone, Copy)]
enum Occurrences {
    /// The token does not occur in the other file.
    None,
    /// The token occurs in the other file.
    Some,
    /// The token occurs very often in the other file. Such tokens are usually empty lines or
    /// braces and say little about how the files line up.
    Common,
}

impl Occurrences {
    /// Classifies a token that occurs occurrences times in the other file.
    fn from_occurrences(occurrences: usize, eqlimit: usize) -> Occurrences {
        if occurrences == 0 {
            Occurrences::None
        } else if occurrences >= eqlimit {
            Occurrences::Common
        } else {
            Occurrences::Some
        }
    }
}

/// Classifies every token of both files by how often it occurs in the other file.
fn token_occurrences(file1: &[u32], file2: &[u32]) -> (Vec<Occurrences>, Vec<Occurrences>) {
    // The limit above which a token counts as common grows with the size of the file.
    let eqlimit1 = sqrt(file1.len()).min(MAX_EQLIMIT);
    let eqlimit2 = sqrt(file2.len()).min(MAX_EQLIMIT);

    // Count how often each token occurs in the first file.
    let mut occurrences1: Vec<usize> = Vec::new();
    for &token in file1 {
        let bucket = token as usize;
        if bucket >= occurrences1.len() {
            occurrences1.resize(bucket + 1, 0);
        }
        occurrences1[bucket] += 1;
    }

    // Count the same for the second file and classify its tokens on the way.
    let mut occurrences2: Vec<usize> = Vec::new();
    let mut token_occurrences2 = Vec::with_capacity(file2.len());
    for &token in file2 {
        let bucket = token as usize;
        if bucket >= occurrences2.len() {
            occurrences2.resize(bucket + 1, 0);
        }
        occurrences2[bucket] += 1;
        let occurrences1 = occurrences1.get(bucket).copied().unwrap_or(0);
        token_occurrences2.push(Occurrences::from_occurrences(occurrences1, eqlimit2));
    }

    let mut token_occurrences1 = Vec::with_capacity(file1.len());
    for &token in file1 {
        let occurrences2 = occurrences2.get(token as usize).copied().unwrap_or(0);
        token_occurrences1.push(Occurrences::from_occurrences(occurrences2, eqlimit1));
    }

    (token_occurrences1, token_occurrences2)
}

/// Marks the tokens of file that cannot match as changed and returns the other tokens with
/// their positions.
fn prune_unmatched_tokens(
    file: &[u32],
    token_status: &[Occurrences],
    changed: &mut [bool],
) -> PreprocessedFile {
    let mut tokens = Vec::new();
    let mut indices = Vec::new();
    for (i, (&token, &status)) in file.iter().zip(token_status).enumerate() {
        let prune = match status {
            Occurrences::None => true,
            Occurrences::Some => false,
            Occurrences::Common => should_prune_common_line(token_status, i),
        };
        if prune {
            changed[i] = true;
        } else {
            tokens.push(token);
            indices.push(i);
        }
    }
    PreprocessedFile { indices, tokens }
}

/// Tells whether the common token at pos is left out: it is when it sits in a stretch of
/// unmatched and common tokens in which the unmatched ones are more than three times the
/// common ones.
fn should_prune_common_line(token_status: &[Occurrences], pos: usize) -> bool {
    let mut unmatched_before = 0;
    let mut common_before = 0;

    // As in the crate, the scan upward stops at the first matched token or at position
    // WINDOW_SIZE of the file, not WINDOW_SIZE tokens above pos.
    let start = if pos > WINDOW_SIZE { WINDOW_SIZE } else { 0 };
    for status in token_status[start..pos].iter().rev() {
        match status {
            Occurrences::None => unmatched_before += 1,
            Occurrences::Common => common_before += 1,
            Occurrences::Some => break,
        }
    }

    if unmatched_before == 0 {
        return false;
    }

    // The scan downward starts at the token itself, so the token counts as common here.
    let end = token_status.len().min(pos + WINDOW_SIZE);
    let mut unmatched_after = 0;
    let mut common_after = 0;
    for status in &token_status[pos..end] {
        match status {
            Occurrences::None => unmatched_after += 1,
            Occurrences::Common => common_after += 1,
            Occurrences::Some => break,
        }
    }

    if unmatched_after == 0 {
        return false;
    }

    let common = common_before + common_after;
    let unmatched = unmatched_before + unmatched_after;

    unmatched > 3 * common
}
