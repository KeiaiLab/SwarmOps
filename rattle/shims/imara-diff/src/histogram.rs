//! The histogram diff: it splits the input at the longest run of tokens that both sides share
//! and that contains the rarest token, then diffs the parts before and after the run.

use super::myers;

/// The number of occurrences of a token above which the token cannot anchor a split. The list
/// of occurrences of a token holds one entry more than this, and no more.
const MAX_CHAIN_LEN: usize = 63;

/// The number of block sizes of the pool: 4, 8, 16, 32 and 64 entries.
const NUM_SIZE_CLASSES: usize = 5;

/// The mark of an empty free list.
const NO_BLOCK: usize = usize::MAX;

/// Marks the tokens of before that are removed and the tokens of after that are added.
/// The number of every token is below num_tokens.
pub(super) fn diff(
    before: &[u32],
    after: &[u32],
    removed: &mut [bool],
    added: &mut [bool],
    num_tokens: usize,
) {
    let mut histogram = Histogram::new(num_tokens);
    histogram.run(before, after, removed, added);
}

/// A part of the two sides that is still to diff.
struct Region {
    /// The start of the part in the first side.
    before_start: usize,
    /// The end of the part in the first side.
    before_end: usize,
    /// The start of the part in the second side.
    after_start: usize,
    /// The end of the part in the second side.
    after_end: usize,
}

/// The positions at which each token occurs in the part of the first side under work.
struct Histogram {
    /// The list of positions of each token, indexed by the number of the token.
    token_occurrences: Vec<ListHandle>,
    /// The storage of the lists.
    pool: ListPool,
}

impl Histogram {
    /// Creates a histogram for tokens with numbers below num_buckets.
    fn new(num_buckets: usize) -> Histogram {
        Histogram {
            token_occurrences: vec![ListHandle::default(); num_buckets],
            pool: ListPool::new(2 * num_buckets),
        }
    }

    /// Forgets all positions.
    fn clear(&mut self) {
        self.pool.clear();
    }

    /// Returns the first positions of token, at most one more than MAX_CHAIN_LEN of them.
    fn token_occurrences(&self, token: u32) -> &[usize] {
        self.token_occurrences[token as usize].as_slice(&self.pool)
    }

    /// Returns the number of recorded positions of token.
    fn num_token_occurrences(&self, token: u32) -> usize {
        self.token_occurrences[token as usize].len(&self.pool)
    }

    /// Records the position of every token of file.
    fn populate(&mut self, file: &[u32]) {
        for (i, &token) in file.iter().enumerate() {
            self.token_occurrences[token as usize].push(i, &mut self.pool);
        }
    }

    /// Diffs the two sides. The part before a split waits on a stack while the part after it
    /// is worked on in the same order as a recursive call would take.
    fn run(&mut self, before: &[u32], after: &[u32], removed: &mut [bool], added: &mut [bool]) {
        let mut pending = vec![Region {
            before_start: 0,
            before_end: before.len(),
            after_start: 0,
            after_end: after.len(),
        }];
        while let Some(mut region) = pending.pop() {
            loop {
                let before_range = region.before_start..region.before_end;
                let after_range = region.after_start..region.after_end;
                if before_range.is_empty() {
                    added[after_range].fill(true);
                    break;
                } else if after_range.is_empty() {
                    removed[before_range].fill(true);
                    break;
                }

                let before_part = &before[before_range.clone()];
                let after_part = &after[after_range.clone()];
                self.populate(before_part);
                match find_lcs(before_part, after_part, self) {
                    // The two parts have no token in common.
                    Some(lcs) if lcs.len == 0 => {
                        added[after_range].fill(true);
                        removed[before_range].fill(true);
                        break;
                    }
                    Some(lcs) => {
                        // The part after the shared run waits, the part before it comes next.
                        pending.push(Region {
                            before_start: region.before_start + lcs.before_start + lcs.len,
                            before_end: region.before_end,
                            after_start: region.after_start + lcs.after_start + lcs.len,
                            after_end: region.after_end,
                        });
                        region.before_end = region.before_start + lcs.before_start;
                        region.after_end = region.after_start + lcs.after_start;
                    }
                    None => {
                        // Every shared token repeats too often, which is the quadratic worst
                        // case of the histogram diff. Myers keeps the run time bounded.
                        myers::diff(
                            before_part,
                            after_part,
                            &mut removed[before_range],
                            &mut added[after_range],
                            false,
                        );
                        break;
                    }
                }
            }
        }
    }
}

/// A run of tokens that both sides share.
#[derive(Default)]
struct Lcs {
    /// The start of the run in the first side.
    before_start: usize,
    /// The start of the run in the second side.
    after_start: usize,
    /// The number of tokens in the run.
    len: usize,
}

/// The state of the search for the run to split at.
struct LcsSearch {
    /// The best run found so far.
    lcs: Lcs,
    /// The number of occurrences of the rarest token of the best run.
    min_occurrences: usize,
    /// Whether the two sides share any token.
    found_cs: bool,
}

/// Finds the run to split before and after at, and clears histogram. The run has length zero
/// when the sides share no token. The result is None when every shared token occurs more than
/// MAX_CHAIN_LEN times.
fn find_lcs(before: &[u32], after: &[u32], histogram: &mut Histogram) -> Option<Lcs> {
    let mut search = LcsSearch {
        lcs: Lcs::default(),
        min_occurrences: MAX_CHAIN_LEN + 1,
        found_cs: false,
    };
    search.run(before, after, histogram);
    if search.success() {
        Some(search.lcs)
    } else {
        None
    }
}

impl LcsSearch {
    /// Visits every token of after that is rare enough in before and grows runs around it.
    fn run(&mut self, before: &[u32], after: &[u32], histogram: &mut Histogram) {
        let mut pos = 0;
        while let Some(&token) = after.get(pos) {
            let occurrences = histogram.num_token_occurrences(token);
            if occurrences != 0 {
                self.found_cs = true;
                if occurrences <= self.min_occurrences {
                    pos = self.update_lcs(pos, token, histogram, before, after);
                    continue;
                }
            }

            pos += 1;
        }

        histogram.clear();
    }

    /// Tells whether the search gave a usable answer.
    fn success(&self) -> bool {
        !self.found_cs || self.min_occurrences <= MAX_CHAIN_LEN
    }

    /// Grows a run around each occurrence of token in before that pairs with after_pos, and
    /// keeps the run when it is longer than the best one or holds a rarer token. Returns the
    /// position in after at which the search goes on.
    fn update_lcs(
        &mut self,
        after_pos: usize,
        token: u32,
        histogram: &Histogram,
        before: &[u32],
        after: &[u32],
    ) -> usize {
        let mut next_token_idx2 = after_pos + 1;
        let mut occurrences_iter = histogram.token_occurrences(token).iter().copied();
        let Some(mut token_idx1) = occurrences_iter.next() else {
            return next_token_idx2;
        };

        loop {
            let mut occurrences = histogram.num_token_occurrences(token);
            let mut start1 = token_idx1;
            let mut start2 = after_pos;
            while start1 > 0 && start2 > 0 && before[start1 - 1] == after[start2 - 1] {
                start1 -= 1;
                start2 -= 1;
                occurrences = occurrences.min(histogram.num_token_occurrences(before[start1]));
            }

            let mut end1 = token_idx1 + 1;
            let mut end2 = after_pos + 1;
            while end1 < before.len() && end2 < after.len() && before[end1] == after[end2] {
                occurrences = occurrences.min(histogram.num_token_occurrences(before[end1]));
                end1 += 1;
                end2 += 1;
            }

            if next_token_idx2 < end2 {
                next_token_idx2 = end2;
            }

            let len = end2 - start2;
            if self.lcs.len < len || self.min_occurrences > occurrences {
                self.min_occurrences = occurrences;
                self.lcs = Lcs {
                    before_start: start1,
                    after_start: start2,
                    len,
                };
            }

            // The next occurrence to try is the first one past the end of the run. As in the
            // crate, the position in before is compared with the end of the run in after.
            loop {
                match occurrences_iter.next() {
                    Some(next_token_idx) if next_token_idx > end2 => {
                        token_idx1 = next_token_idx;
                        break;
                    }
                    Some(_) => {}
                    None => return next_token_idx2,
                }
            }
        }
    }
}

/// A short list of positions whose entries live in a ListPool.
///
/// An empty list and a list of one entry use no storage in the pool: the single entry is kept
/// in index. A list made before the last clearing of the pool counts as empty.
#[derive(Clone, Default)]
struct ListHandle {
    /// The single entry of a list of length one, otherwise the start of the block in the pool.
    index: usize,
    /// The generation of the pool in which the list was filled.
    generation: u64,
    /// The number of entries.
    len: usize,
}

/// The storage for the entries of many lists. Blocks have a size that is a power of two, and a
/// freed block is reused for the next list that needs its size.
struct ListPool {
    /// The blocks of all lists, one after the other.
    data: Vec<usize>,
    /// The first free block of each size class. A free block holds the next one in its first
    /// entry.
    free: [usize; NUM_SIZE_CLASSES],
    /// The number of times the pool was cleared, plus one.
    generation: u64,
}

/// Returns the number of entries of a block of size class sclass.
const fn sclass_size(sclass: usize) -> usize {
    4 << sclass
}

/// Returns the size class of the smallest block with room for more than len entries.
const fn sclass_for_length(len: usize) -> usize {
    ((len | 3).ilog2() - 1) as usize
}

/// Tells whether a list of len entries fills its block.
const fn is_sclass_max_length(len: usize) -> bool {
    len > 3 && len.is_power_of_two()
}

impl ListPool {
    /// Creates a pool with room for capacity entries.
    fn new(capacity: usize) -> Self {
        Self {
            data: Vec::with_capacity(capacity),
            free: [NO_BLOCK; NUM_SIZE_CLASSES],
            generation: 1,
        }
    }

    /// Empties the pool, which makes every list that uses it empty. The memory is kept.
    fn clear(&mut self) {
        self.data.clear();
        self.free.fill(NO_BLOCK);
        self.generation += 1;
    }

    /// Returns the start of an unused block of size class sclass.
    fn alloc(&mut self, sclass: usize) -> usize {
        let freelist_head = self.free[sclass];
        if freelist_head == NO_BLOCK {
            let offset = self.data.len();
            self.data.resize(offset + sclass_size(sclass), NO_BLOCK);
            offset
        } else {
            self.free[sclass] = self.data[freelist_head];
            freelist_head
        }
    }

    /// Puts the block at block, of size class sclass, on the free list of its class.
    fn free(&mut self, block: usize, sclass: usize) {
        self.data[block] = self.free[sclass];
        self.free[sclass] = block;
    }

    /// Moves the first elems_to_copy entries of a block to a new block of another size class,
    /// frees the old block and returns the start of the new one.
    fn realloc(
        &mut self,
        block: usize,
        from_sclass: usize,
        to_sclass: usize,
        elems_to_copy: usize,
    ) -> usize {
        let new_block = self.alloc(to_sclass);
        self.data
            .copy_within(block..block + elems_to_copy, new_block);
        self.free(block, from_sclass);
        new_block
    }
}

impl ListHandle {
    /// Returns the number of entries of the list.
    fn len(&self, pool: &ListPool) -> usize {
        if self.generation == pool.generation {
            self.len
        } else {
            0
        }
    }

    /// Returns the entries of the list.
    fn as_slice<'a>(&'a self, pool: &'a ListPool) -> &'a [usize] {
        match self.len(pool) {
            0 => &[],
            1 => std::slice::from_ref(&self.index),
            len => &pool.data[self.index..self.index + len],
        }
    }

    /// Appends element to the list, unless the list already holds one entry more than
    /// MAX_CHAIN_LEN. A token that occurs that often never anchors a split, so its further
    /// positions are not needed.
    fn push(&mut self, element: usize, pool: &mut ListPool) {
        let len = self.len(pool);
        match len {
            0 => {
                self.generation = pool.generation;
                self.index = element;
                self.len = 1;
            }
            1 => {
                let block = pool.alloc(0);
                pool.data[block] = self.index;
                pool.data[block + 1] = element;
                self.index = block;
                self.len = 2;
            }
            2..=MAX_CHAIN_LEN => {
                if is_sclass_max_length(len) {
                    // The block is full: the entries move to a block of twice the size.
                    let sclass = sclass_for_length(len);
                    self.index = pool.realloc(self.index, sclass - 1, sclass, len);
                }
                pool.data[self.index + len] = element;
                self.len += 1;
            }
            _ => {}
        }
    }
}
