//! The postprocessing of a diff: hunks that can move are merged with their neighbours, aligned
//! with a change on the other side, or moved down as far as they go.

use std::ops::Range;

/// Slides the hunks of one side. added holds the flags of that side and tokens its tokens;
/// removed holds the flags of the other side, which stay as they are.
pub(super) fn run(added: &mut [bool], removed: &[bool], tokens: &[u32]) {
    let mut postprocessor = Postprocessor {
        added,
        removed,
        tokens,
        before: 0..0,
        after: 0..0,
    };
    postprocessor.run();
}

/// The state of one pass over the hunks of one side.
struct Postprocessor<'a> {
    /// The change flags of the side whose hunks move.
    added: &'a mut [bool],
    /// The change flags of the other side.
    removed: &'a [bool],
    /// The tokens of the side whose hunks move.
    tokens: &'a [u32],
    /// The changed range of the other side that lines up with the current hunk.
    before: Range<usize>,
    /// The current hunk.
    after: Range<usize>,
}

impl Postprocessor<'_> {
    /// Visits every hunk and moves it to its final place.
    fn run(&mut self) {
        while self.next_hunk() {
            let mut earliest_end;
            let mut is_modification;
            loop {
                // Move the hunk up as far as possible, which merges it with the hunks it
                // reaches and shows whether it has other possible places.
                while self.slide_up() {}
                earliest_end = self.after.end;
                is_modification = self.before.start != self.before.end;

                let hunk_size_unexpanded = self.after.len();
                // Move the hunk down as far as possible, again merging on the way.
                while self.slide_down() {
                    is_modification |= self.before.start != self.before.end;
                }
                // A hunk that grew on the way down may be able to move further up.
                if hunk_size_unexpanded == self.after.len() {
                    break;
                }
            }

            if self.after.end == earliest_end {
                continue;
            }
            if is_modification {
                // The hunk can move and the other side has a change in the same stretch: move
                // the hunk up until the two line up as a single modification.
                while self.before.start == self.before.end {
                    if !self.slide_up() {
                        break;
                    }
                }
            }
            // Otherwise the hunk stays at the lowest place it can take.
        }
    }

    /// Moves to the next hunk and finds the range of the other side that lines up with it.
    /// Returns false when there is no hunk left.
    fn next_hunk(&mut self) -> bool {
        let Some(off) = find_next_change(self.added, self.after.end) else {
            return false;
        };
        // Walk the other side over the same number of unchanged tokens.
        let mut off_before = 0;
        loop {
            let unchanged_tokens = find_next_change(self.removed, self.before.end)
                .unwrap_or(self.removed.len().saturating_sub(self.before.end));
            if off_before + unchanged_tokens > off {
                self.before.start = self.before.end + (off - off_before);
                self.before.end = self.before.start;
                break;
            }
            off_before += unchanged_tokens;
            self.before.start = self.before.end + unchanged_tokens;
            self.before.end = find_hunk_end(self.removed, self.before.end + unchanged_tokens);
            if off_before == off {
                break;
            }
        }
        self.after.start = self.after.end + off;
        self.after.end = find_hunk_end(self.added, self.after.start);
        true
    }

    /// Moves the hunk down by one token, which merges it with a hunk that follows directly.
    /// Returns false when the hunk cannot move.
    fn slide_down(&mut self) -> bool {
        let Some(&next_token) = self.tokens.get(self.after.end) else {
            return false;
        };
        if self.tokens[self.after.start] != next_token {
            return false;
        }
        self.added[self.after.start] = false;
        self.added[self.after.end] = true;
        self.after.start += 1;
        self.after.end = find_hunk_end(self.added, self.after.end);
        // The range of the other side moves past one unchanged token to stay lined up.
        self.before.start = self.before.end + 1;
        self.before.end = find_hunk_end(self.removed, self.before.start);
        true
    }

    /// Moves the hunk up by one token, which merges it with a hunk that ends directly above.
    /// Returns false when the hunk cannot move.
    fn slide_up(&mut self) -> bool {
        if self.after.start == 0 {
            return false;
        }
        if self.tokens[self.after.start - 1] != self.tokens[self.after.end - 1] {
            return false;
        }
        self.added[self.after.start - 1] = true;
        self.added[self.after.end - 1] = false;
        self.after.end -= 1;
        self.after.start = find_hunk_start(self.added, self.after.start - 1);
        // The range of the other side moves past one unchanged token to stay lined up.
        self.before.end = self.before.start - 1;
        self.before.start = find_hunk_start(self.removed, self.before.start - 1);
        true
    }
}

/// Returns the distance from pos to the next changed token at or after pos.
fn find_next_change(changes: &[bool], pos: usize) -> Option<usize> {
    changes.get(pos..)?.iter().position(|&changed| changed)
}

/// Returns the end of the run of changed tokens that starts at pos.
fn find_hunk_end(changes: &[bool], pos: usize) -> usize {
    let rest = changes.get(pos..).unwrap_or(&[]);
    pos + rest.iter().take_while(|&&changed| changed).count()
}

/// Returns the start of the run of changed tokens that ends at pos.
fn find_hunk_start(changes: &[bool], pos: usize) -> usize {
    pos - changes[..pos]
        .iter()
        .rev()
        .take_while(|&&changed| changed)
        .count()
}
