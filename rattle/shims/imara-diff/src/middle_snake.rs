//! One direction of the search for the middle snake of the Myers diff.
//!
//! A position is a pair of a token index in the first file and one in the second file.
//! Diagonal k holds the positions whose first index minus second index is k. For every diagonal
//! in reach, the search keeps the first index of the furthest position it got to.

use super::util::{common_postfix, common_prefix, index, signed};

/// The length above which a run of equal tokens counts as a snake.
const SNAKE_CNT: usize = 20;

/// The factor by which the score of a snake must exceed the edit cost to end the search early.
const K_HEUR: i64 = 4;

/// What one round of a search found.
pub(super) enum SearchResult {
    /// A run of more than SNAKE_CNT equal tokens.
    Snake,
    /// A position at which this search met the search from the other end.
    Found {
        /// The token index in the first file.
        token_idx1: i64,
        /// The token index in the second file.
        token_idx2: i64,
    },
}

/// A search from the start of both files forward, or from the end of both files backward.
pub(super) struct MiddleSnakeSearch<'a> {
    /// The first index of the furthest position on each diagonal. Diagonal k is at origin + k.
    kvec: &'a mut [i64],
    /// The place of diagonal zero in kvec.
    origin: i64,
    /// Whether the search runs backward.
    back: bool,
    /// The lowest diagonal in reach.
    kmin: i64,
    /// The highest diagonal in reach.
    kmax: i64,
    /// The lowest diagonal of the files.
    dmin: i64,
    /// The highest diagonal of the files.
    dmax: i64,
}

impl<'a> MiddleSnakeSearch<'a> {
    /// Starts a search over file1 and file2. kvec must have room for the diagonals from one
    /// below the lowest to one above the highest, around origin.
    pub(super) fn new(
        kvec: &'a mut [i64],
        origin: i64,
        back: bool,
        file1: &[u32],
        file2: &[u32],
    ) -> Self {
        let dmin = -signed(file2.len());
        let dmax = signed(file1.len());
        let kmid = if back { dmin + dmax } else { 0 };
        let mut search = Self {
            kvec,
            origin,
            back,
            kmin: kmid,
            kmax: kmid,
            dmin,
            dmax,
        };
        let init = if back { dmax } else { 0 };
        search.write_x_pos_at_diagonal(kmid, init);
        search
    }

    /// Tells whether diagonal k is in reach.
    pub(super) fn contains(&self, k: i64) -> bool {
        (self.kmin..=self.kmax).contains(&k)
    }

    /// Stores the first index of the furthest position on diagonal k.
    fn write_x_pos_at_diagonal(&mut self, k: i64, token_idx1: i64) {
        self.kvec[index(self.origin + k)] = token_idx1;
    }

    /// Returns the first index of the furthest position on diagonal k.
    pub(super) fn x_pos_at_diagonal(&self, k: i64) -> i64 {
        self.kvec[index(self.origin + k)]
    }

    /// Widens the reach by one diagonal on each side. A side that is at the edge of the files
    /// shrinks instead, which keeps the diagonals of one parity. The diagonal just outside
    /// each new edge gets a value that always loses the comparison in run.
    pub(super) fn next_d(&mut self) {
        let init_val = if self.back {
            i64::from(i32::MAX)
        } else {
            i64::from(i32::MIN)
        };

        if self.kmin > self.dmin {
            self.kmin -= 1;
            self.write_x_pos_at_diagonal(self.kmin - 1, init_val);
        } else {
            self.kmin += 1;
        }

        if self.kmax < self.dmax {
            self.kmax += 1;
            self.write_x_pos_at_diagonal(self.kmax + 1, init_val);
        } else {
            self.kmax -= 1;
        }
    }

    /// Moves one edit further on every diagonal in reach and follows the equal tokens after
    /// it. When forward is given, the round ends at the first diagonal on which this backward
    /// search is at or behind the position that the forward search reached.
    pub(super) fn run(
        &mut self,
        file1: &[u32],
        file2: &[u32],
        forward: Option<&MiddleSnakeSearch<'_>>,
    ) -> Option<SearchResult> {
        let len1 = signed(file1.len());
        let len2 = signed(file2.len());
        let mut res = None;
        let mut k = self.kmax;
        while k >= self.kmin {
            let below = self.x_pos_at_diagonal(k - 1);
            let above = self.x_pos_at_diagonal(k + 1);
            let mut token_idx1 = if self.back {
                if below < above { below } else { above - 1 }
            } else if below >= above {
                below + 1
            } else {
                above
            };

            let mut token_idx2 = token_idx1 - k;
            let off = if self.back {
                if token_idx1 > 0 && token_idx2 > 0 {
                    let tokens1 = &file1[..index(token_idx1)];
                    let tokens2 = &file2[..index(token_idx2)];
                    common_postfix(tokens1, tokens2)
                } else {
                    0
                }
            } else if token_idx1 < len1 && token_idx2 < len2 {
                let tokens1 = &file1[index(token_idx1)..];
                let tokens2 = &file2[index(token_idx2)..];
                common_prefix(tokens1, tokens2)
            } else {
                0
            };

            if off > SNAKE_CNT {
                res = Some(SearchResult::Snake);
            }

            if self.back {
                token_idx1 -= signed(off);
                token_idx2 -= signed(off);
            } else {
                token_idx1 += signed(off);
                token_idx2 += signed(off);
            }
            self.write_x_pos_at_diagonal(k, token_idx1);

            if let Some(forward) = forward
                && forward.contains(k)
                && token_idx1 <= forward.x_pos_at_diagonal(k)
            {
                return Some(SearchResult::Found {
                    token_idx1,
                    token_idx2,
                });
            }

            k -= 2;
        }

        res
    }

    /// Returns the furthest position in reach, as the sum of its two indices and its first
    /// index. It is where the files are split when the search gives up.
    pub(super) fn best_position(&self, file1: &[u32], file2: &[u32]) -> (i64, i64) {
        let len1 = signed(file1.len());
        let len2 = signed(file2.len());
        let mut best_distance = if self.back { i64::MAX } else { -1 };
        let mut best_token_idx1 = if self.back { i64::from(i32::MAX) } else { -1 };
        let mut k = self.kmax;
        while k >= self.kmin {
            let mut token_idx1 = self.x_pos_at_diagonal(k);
            if self.back {
                token_idx1 = token_idx1.max(0);
            } else {
                token_idx1 = token_idx1.min(len1);
            }
            let mut token_idx2 = token_idx1 - k;
            if self.back {
                if token_idx2 < 0 {
                    token_idx1 = k;
                    token_idx2 = 0;
                }
            } else if token_idx2 > len2 {
                token_idx1 = len2 + k;
                token_idx2 = len2;
            }

            let distance = token_idx1 + token_idx2;
            if (self.back && distance < best_distance) || (!self.back && distance > best_distance) {
                best_distance = distance;
                best_token_idx1 = token_idx1;
            }

            k -= 2;
        }
        (best_distance, best_token_idx1)
    }

    /// Looks for a position in reach that is far from the corner the search started at, for
    /// the edit cost ec spent so far, and that has SNAKE_CNT equal tokens behind it. Returns
    /// the best such position.
    pub(super) fn found_snake(&self, ec: i64, file1: &[u32], file2: &[u32]) -> Option<(i64, i64)> {
        let len1 = signed(file1.len());
        let len2 = signed(file2.len());
        let snake_cnt = signed(SNAKE_CNT);
        let mut best_score = 0;
        let mut best_token_idx1 = 0;
        let mut best_token_idx2 = 0;
        let mut k = self.kmax;
        while k >= self.kmin {
            let token_idx1 = self.x_pos_at_diagonal(k);
            let token_idx2 = token_idx1 - k;
            let in_range = if self.back {
                (0..len1 - snake_cnt).contains(&token_idx1)
                    && (0..len2 - snake_cnt).contains(&token_idx2)
            } else {
                (snake_cnt..len1).contains(&token_idx1) && (snake_cnt..len2).contains(&token_idx2)
            };
            if in_range {
                let distance = if self.back {
                    (len1 - token_idx1) + (len2 - token_idx2)
                } else {
                    token_idx1 + token_idx2
                };
                let score = distance + k.abs();
                if score > K_HEUR * ec && score > best_score {
                    // As in the crate, the forward check pairs the tokens from the end of the
                    // shorter of the two prefixes.
                    let is_snake = if self.back {
                        file1[index(token_idx1)..]
                            .iter()
                            .zip(&file2[index(token_idx2)..])
                            .take(SNAKE_CNT)
                            .all(|(token1, token2)| token1 == token2)
                    } else {
                        file1[..index(token_idx1)]
                            .iter()
                            .zip(&file2[..index(token_idx2)])
                            .rev()
                            .take(SNAKE_CNT)
                            .all(|(token1, token2)| token1 == token2)
                    };
                    if is_snake {
                        best_token_idx1 = token_idx1;
                        best_token_idx2 = token_idx2;
                        best_score = score;
                    }
                }
            }

            k -= 2;
        }

        (best_score > 0).then_some((best_token_idx1, best_token_idx2))
    }
}
