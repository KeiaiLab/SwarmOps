//! The linear space variant of the Myers diff, with the heuristics of git and GNU diff that
//! bound its run time.

use super::middle_snake::{MiddleSnakeSearch, SearchResult};
use super::preprocess::{PreprocessedFile, preprocess};
use super::util::{common_postfix, common_prefix, index, signed, sqrt};

/// The edit cost above which a good snake ends the search for a split early.
const HEUR_MIN_COST: i64 = 256;

/// The lowest value of the edit cost at which the search for a split gives up.
const MAX_COST_MIN: usize = 256;

/// Marks the tokens of before that are removed and the tokens of after that are added. With
/// minimal set, the heuristics that end a search early are off.
pub(super) fn diff(
    before: &[u32],
    after: &[u32],
    removed: &mut [bool],
    added: &mut [bool],
    minimal: bool,
) {
    // Tokens that do not occur in the other file are marked first and left out. The search
    // works on the tokens that are left, so their positions map back through indices.
    let (file1, file2) = preprocess(before, after, removed, added);
    Myers::new(file1.tokens.len(), file2.tokens.len()).run(&file1, &file2, removed, added, minimal);
}

/// The working memory of the diff.
struct Myers {
    /// The furthest positions of the forward search, by diagonal.
    kforward: Vec<i64>,
    /// The furthest positions of the backward search, by diagonal.
    kbackward: Vec<i64>,
    /// The place of diagonal zero in both vectors.
    origin: i64,
    /// The edit cost at which the search for a split gives up.
    max_cost: i64,
}

/// A part of the two preprocessed files that is still to diff.
struct Region {
    /// The start of the part in the first file.
    start1: usize,
    /// The end of the part in the first file.
    end1: usize,
    /// The start of the part in the second file.
    start2: usize,
    /// The end of the part in the second file.
    end2: usize,
    /// Whether the part needs a minimal edit sequence.
    need_min: bool,
}

/// The position at which a part is split in two.
struct Split {
    /// The token index in the first file.
    token_idx1: i64,
    /// The token index in the second file.
    token_idx2: i64,
    /// Whether the part before the split needs a minimal edit sequence.
    minimized_lo: bool,
    /// Whether the part after the split needs a minimal edit sequence.
    minimized_hi: bool,
}

impl Myers {
    /// Creates the working memory for files of len1 and len2 tokens.
    fn new(len1: usize, len2: usize) -> Self {
        let ndiags = len1 + len2 + 3;
        Self {
            kforward: vec![0; ndiags],
            kbackward: vec![0; ndiags],
            origin: signed(len2 + 1),
            max_cost: signed(sqrt(ndiags).max(MAX_COST_MIN)),
        }
    }

    /// Diffs the two files. The part after a split waits on a stack while the part before it
    /// is worked on, which is the order a recursive call would take.
    fn run(
        &mut self,
        file1: &PreprocessedFile,
        file2: &PreprocessedFile,
        removed: &mut [bool],
        added: &mut [bool],
        minimal: bool,
    ) {
        let mut pending = vec![Region {
            start1: 0,
            end1: file1.tokens.len(),
            start2: 0,
            end2: file2.tokens.len(),
            need_min: minimal,
        }];
        while let Some(mut region) = pending.pop() {
            loop {
                // The tokens that both parts start and end with are unchanged.
                let tokens1 = &file1.tokens[region.start1..region.end1];
                let tokens2 = &file2.tokens[region.start2..region.end2];
                let prefix = common_prefix(tokens1, tokens2);
                let postfix = common_postfix(&tokens1[prefix..], &tokens2[prefix..]);
                region.start1 += prefix;
                region.start2 += prefix;
                region.end1 -= postfix;
                region.end2 -= postfix;

                if region.start1 == region.end1 {
                    for &i in &file2.indices[region.start2..region.end2] {
                        added[i] = true;
                    }
                    break;
                } else if region.start2 == region.end2 {
                    for &i in &file1.indices[region.start1..region.end1] {
                        removed[i] = true;
                    }
                    break;
                }

                let tokens1 = &file1.tokens[region.start1..region.end1];
                let tokens2 = &file2.tokens[region.start2..region.end2];
                let split = self.split(tokens1, tokens2, region.need_min);
                let mid1 = region.start1 + index(split.token_idx1).min(tokens1.len());
                let mid2 = region.start2 + index(split.token_idx2).min(tokens2.len());
                pending.push(Region {
                    start1: mid1,
                    end1: region.end1,
                    start2: mid2,
                    end2: region.end2,
                    need_min: split.minimized_hi,
                });
                region.end1 = mid1;
                region.end2 = mid2;
                region.need_min = split.minimized_lo;
            }
        }
    }

    /// Finds a position to split two non-empty parts at. See "An O(ND) Difference Algorithm
    /// and its Variations" by Eugene Myers.
    ///
    /// A search runs forward from the start of both parts and another one backward from their
    /// end, one edit at a time, until they meet on a diagonal. Some inputs make that very slow,
    /// so the search also stops at a good enough position once the edit cost is high.
    fn split(&mut self, file1: &[u32], file2: &[u32], need_min: bool) -> Split {
        let mut forward_search =
            MiddleSnakeSearch::new(&mut self.kforward, self.origin, false, file1, file2);
        let mut backward_search =
            MiddleSnakeSearch::new(&mut self.kbackward, self.origin, true, file1, file2);

        let mut ec = 0;

        while ec <= self.max_cost {
            // The crate computes the parity of the difference of the lengths from the second
            // file alone, which is always even. So the forward round never looks for the
            // backward search, and the backward round always looks for the forward search.
            forward_search.next_d();
            let mut found_snake = forward_search.run(file1, file2, None).is_some();

            backward_search.next_d();
            match backward_search.run(file1, file2, Some(&forward_search)) {
                Some(SearchResult::Snake) => found_snake = true,
                Some(SearchResult::Found {
                    token_idx1,
                    token_idx2,
                }) => {
                    return Split {
                        token_idx1,
                        token_idx2,
                        minimized_lo: true,
                        minimized_hi: true,
                    };
                }
                None => {}
            }

            if need_min {
                continue;
            }

            // Once the edit cost is above the trigger and a round found a snake, a position
            // that is far from its corner compared with the cost is taken as the split.
            if found_snake && ec > HEUR_MIN_COST {
                if let Some((token_idx1, token_idx2)) = forward_search.found_snake(ec, file1, file2)
                {
                    return Split {
                        token_idx1,
                        token_idx2,
                        minimized_lo: true,
                        minimized_hi: false,
                    };
                }

                if let Some((token_idx1, token_idx2)) =
                    backward_search.found_snake(ec, file1, file2)
                {
                    return Split {
                        token_idx1,
                        token_idx2,
                        minimized_lo: false,
                        minimized_hi: true,
                    };
                }
            }

            ec += 1;
        }

        // The cost limit is reached: split at the furthest position of either search.
        let (distance_forward, token_idx1_forward) = forward_search.best_position(file1, file2);
        let (distance_backward, token_idx1_backward) = backward_search.best_position(file1, file2);
        if distance_forward > signed(file1.len()) + signed(file2.len()) - distance_backward {
            Split {
                token_idx1: token_idx1_forward,
                token_idx2: distance_forward - token_idx1_forward,
                minimized_lo: true,
                minimized_hi: false,
            }
        } else {
            Split {
                token_idx1: token_idx1_backward,
                token_idx2: distance_backward - token_idx1_backward,
                minimized_lo: false,
                minimized_hi: true,
            }
        }
    }
}
