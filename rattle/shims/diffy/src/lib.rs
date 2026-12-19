//! The part of diffy 0.5.2 that SwarmOps' tests call: the three-way merge of three texts, with
//! the crate's default settings.
//!
//! diffy is Copyright its authors and licensed under MIT OR Apache-2.0 (`LICENSE-MIT` beside
//! this crate is the notice of the first).
//!
//! The tests of `swarmops-merge` hold SwarmOps' own merge to diffy's, so this has to give what
//! the crate gives, byte for byte, and for that it keeps the crate's algorithms unchanged: the
//! Myers diff in linear space with the crate's own choice among equal paths, the pass that
//! slides and joins the edits, the walk over the two diffs and the rule that settles a conflict
//! whose sides agree. It is written for line numbers where the crate has ranges over a slice.
//! `crates/swarmops-merge/tests/shim_diffy.rs` holds it to the crate: the same result for
//! every triple tried there.
//!
//! What it leaves out: the options (marker length, conflict style, the style of a hunk that
//! ends without a newline), the merge of bytes, and every patch.

use std::collections::BTreeMap;

/// A run of lines of one text: `len` lines from line `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    /// The first line.
    start: usize,
    /// How many lines.
    len: usize,
}

impl Span {
    /// The run of no line that the crate uses where a side has nothing.
    const EMPTY: Self = Self { start: 0, len: 0 };

    /// The lines of `ids` the run covers.
    fn of<'a>(&self, ids: &'a [usize]) -> &'a [usize] {
        &ids[self.start..self.start + self.len]
    }

    /// The first `len` lines of the run.
    fn head(self, len: usize) -> Self {
        assert!(len <= self.len, "a head no longer than the run");
        Self {
            start: self.start,
            len,
        }
    }

    /// The last `len` lines of the run.
    fn tail(self, len: usize) -> Self {
        Self {
            start: self.start + self.len - len,
            len,
        }
    }
}

/// One step of a diff from an old text to a new one.
#[derive(Clone, Copy, Debug)]
enum Edit {
    /// Lines both texts have: the run in the old text and the run in the new one.
    Keep(Span, Span),
    /// Lines of the old text that the new one lacks.
    Remove(Span),
    /// Lines of the new text that the old one lacks.
    Add(Span),
}

impl Edit {
    /// Calls `change` with each run of the step.
    fn each(&mut self, change: impl Fn(&mut Span)) {
        match self {
            Edit::Keep(old, new) => {
                change(old);
                change(new);
            }
            Edit::Remove(span) | Edit::Add(span) => change(span),
        }
    }

    /// How many lines the step covers.
    fn len(&self) -> usize {
        match self {
            Edit::Keep(span, _) | Edit::Remove(span) | Edit::Add(span) => span.len,
        }
    }

    /// Whether the step covers no line.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Starts `by` lines earlier and ends where it did.
    fn grow_up(&mut self, by: usize) {
        self.each(|span| {
            span.start -= by;
            span.len += by;
        });
    }

    /// Ends `by` lines later.
    fn grow_down(&mut self, by: usize) {
        self.each(|span| span.len += by);
    }

    /// Starts `by` lines later and ends where it did.
    fn shrink_front(&mut self, by: usize) {
        self.each(|span| {
            span.start += by;
            span.len -= by;
        });
    }

    /// Ends `by` lines earlier.
    fn shrink_back(&mut self, by: usize) {
        self.each(|span| span.len -= by);
    }

    /// Moves `by` lines towards the start.
    fn shift_up(&mut self, by: usize) {
        self.each(|span| span.start -= by);
    }

    /// Moves `by` lines towards the end.
    fn shift_down(&mut self, by: usize) {
        self.each(|span| span.start += by);
    }
}

/// How many items `a` and `b` start with in common.
fn common_prefix(a: &[usize], b: &[usize]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// How many items `a` and `b` end with in common.
fn common_suffix(a: &[usize], b: &[usize]) -> usize {
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

/// The furthest point reached on each diagonal of the edit graph, by the searches from its two
/// corners: diagonal `k` is at index `k + middle`.
struct Reach {
    /// The search from the start of both texts.
    forward: Vec<usize>,
    /// The search from the end of both texts.
    backward: Vec<usize>,
    /// The index of diagonal 0.
    middle: usize,
}

/// How many steps a search over texts of `old` and `new` lines may take, which is also the
/// index of diagonal 0.
fn most_steps(old: usize, new: usize) -> usize {
    (old + new).div_ceil(2) + 1
}

/// The next point on the diagonal at `index` in step `step` of a search, before its run of
/// equal lines: `turn` counts the diagonals of the step from the highest one.
fn next_point(reach: &[usize], index: usize, turn: usize, step: usize) -> usize {
    if turn == step || (turn != 0 && reach[index - 1] < reach[index + 1]) {
        reach[index + 1]
    } else {
        reach[index - 1] + 1
    }
}

/// Where the middle run of equal lines of a shortest path from `old` to `new` starts, as
/// lines of the two. Neither is empty, and they neither start nor end with the same line.
fn middle_snake(old: &[usize], new: &[usize], reach: &mut Reach) -> (usize, usize) {
    let (n, m) = (old.len(), new.len());
    let middle = reach.middle;
    // The two searches meet on diagonals that differ by the difference of the lengths, and
    // after the forward step exactly when that difference is odd.
    let odd = (n + m) % 2 == 1;
    reach.forward[middle + 1] = 0;
    reach.backward[middle + 1] = 0;
    // The diagonal of the other search that crosses the one at `index`, if it is one that the
    // other search has reached within `steps` steps.
    let facing = |index: usize, steps: usize| {
        (2 * middle + n)
            .checked_sub(m + index)
            .filter(|facing| facing.abs_diff(middle) <= steps)
    };

    for step in 0..most_steps(n, m) {
        for turn in 0..=step {
            let index = middle + step - 2 * turn;
            let mut x = next_point(&reach.forward, index, turn, step);
            let y = x + middle - index;
            let start = (x, y);
            if let (Some(rest_of_old), Some(rest_of_new)) = (old.get(x..), new.get(y..)) {
                x += common_prefix(rest_of_old, rest_of_new);
            }
            reach.forward[index] = x;
            if odd
                && step > 0
                && facing(index, step - 1).is_some_and(|facing| x + reach.backward[facing] >= n)
            {
                return start;
            }
        }

        for turn in 0..=step {
            let index = middle + step - 2 * turn;
            let mut x = next_point(&reach.backward, index, turn, step);
            let mut y = x + middle - index;
            if x < n && y < m {
                let run = common_suffix(&old[..n - x], &new[..m - y]);
                x += run;
                y += run;
            }
            reach.backward[index] = x;
            if !odd && facing(index, step).is_some_and(|facing| x + reach.forward[facing] >= n) {
                return (n - x, m - y);
            }
        }
    }
    unreachable!("two searches over the whole graph meet")
}

/// A diff under way, from the lines `old` to the lines `new`.
struct Script<'a> {
    /// The old text, a number for each line: equal lines have the same number.
    old: &'a [usize],
    /// The new text, likewise.
    new: &'a [usize],
    /// The steps so far, in the order of both texts.
    edits: Vec<Edit>,
}

impl<'a> Script<'a> {
    /// The diff from `old` to `new`: a shortest one, its changes then slid and joined.
    fn between(old: &'a [usize], new: &'a [usize]) -> Vec<Edit> {
        let middle = most_steps(old.len(), new.len());
        let mut reach = Reach {
            forward: vec![0; 2 * middle],
            backward: vec![0; 2 * middle],
            middle,
        };
        let mut script = Script {
            old,
            new,
            edits: Vec::new(),
        };
        let whole = |ids: &[usize]| Span {
            start: 0,
            len: ids.len(),
        };
        script.solve(whole(old), whole(new), &mut reach);
        script.compact();
        script.edits
    }

    /// Adds the steps from the lines `old` to the lines `new`.
    fn solve(&mut self, mut old: Span, mut new: Span, reach: &mut Reach) {
        let prefix = common_prefix(old.of(self.old), new.of(self.new));
        if prefix > 0 {
            self.edits
                .push(Edit::Keep(old.head(prefix), new.head(prefix)));
        }
        old = old.tail(old.len - prefix);
        new = new.tail(new.len - prefix);

        let suffix = common_suffix(old.of(self.old), new.of(self.new));
        let kept = Edit::Keep(old.tail(suffix), new.tail(suffix));
        old = old.head(old.len - suffix);
        new = new.head(new.len - suffix);

        match (old.len, new.len) {
            (0, 0) => {}
            (0, _) => self.edits.push(Edit::Add(new)),
            (_, 0) => self.edits.push(Edit::Remove(old)),
            _ => {
                let (x, y) = middle_snake(old.of(self.old), new.of(self.new), reach);
                self.solve(old.head(x), new.head(y), reach);
                self.solve(old.tail(old.len - x), new.tail(new.len - y), reach);
            }
        }

        if suffix > 0 {
            self.edits.push(kept);
        }
    }

    /// Slides every removal, then every addition, as far up and then as far down as the lines
    /// around it allow, joining it with the changes it meets.
    fn compact(&mut self) {
        for additions in [false, true] {
            let mut at = 0;
            while let Some(edit) = self.edits.get(at) {
                let wanted = match edit {
                    Edit::Keep(..) => false,
                    Edit::Remove(_) => !additions,
                    Edit::Add(_) => additions,
                };
                if wanted {
                    at = self.slide_up(at);
                    at = self.slide_down(at);
                }
                at += 1;
            }
        }
    }

    /// Whether the step at `at` is one of kept lines.
    fn keeps(&self, at: usize) -> bool {
        matches!(self.edits.get(at), Some(Edit::Keep(..)))
    }

    /// Slides the change at `at` up for as long as it ends with the lines kept before it, and
    /// gives where the change is then.
    fn slide_up(&mut self, mut at: usize) -> usize {
        while at > 0 {
            // The kept lines after the change that a slide of `shared` lines makes, if there are
            // none to grow.
            let (shared, uncovered) = match (self.edits[at], self.edits[at - 1]) {
                (Edit::Add(span), Edit::Keep(before, _)) => {
                    let shared = common_suffix(span.of(self.new), before.of(self.old));
                    (shared, Edit::Keep(before.tail(shared), span.tail(shared)))
                }
                (Edit::Remove(span), Edit::Keep(_, before)) => {
                    let shared = common_suffix(span.of(self.old), before.of(self.new));
                    (shared, Edit::Keep(span.tail(shared), before.tail(shared)))
                }
                (Edit::Add(_), Edit::Remove(_)) | (Edit::Remove(_), Edit::Add(_)) => {
                    self.edits.swap(at - 1, at);
                    at -= 1;
                    continue;
                }
                (this @ Edit::Add(_), Edit::Add(_)) | (this @ Edit::Remove(_), Edit::Remove(_)) => {
                    self.edits[at - 1].grow_down(this.len());
                    self.edits.remove(at);
                    at -= 1;
                    continue;
                }
                (Edit::Keep(..), _) => panic!("only a change slides"),
            };
            if shared != 0 {
                if self.keeps(at + 1) {
                    self.edits[at + 1].grow_up(shared);
                } else {
                    self.edits.insert(at + 1, uncovered);
                }
                self.edits[at].shift_up(shared);
                self.edits[at - 1].shrink_back(shared);
            } else if !self.edits[at - 1].is_empty() {
                break;
            }
            if self.edits[at - 1].is_empty() {
                self.edits.remove(at - 1);
                at -= 1;
            }
        }
        at
    }

    /// Slides the change at `at` down for as long as it starts with the lines kept after it,
    /// and gives where the change is then.
    fn slide_down(&mut self, mut at: usize) -> usize {
        while at + 1 < self.edits.len() {
            // The kept lines before the change that a slide of `shared` lines makes, if there
            // are none to grow.
            let (shared, uncovered) = match (self.edits[at], self.edits[at + 1]) {
                (Edit::Add(span), Edit::Keep(after, _)) => {
                    let shared = common_prefix(span.of(self.new), after.of(self.old));
                    (shared, Edit::Keep(after.head(shared), span.head(shared)))
                }
                (Edit::Remove(span), Edit::Keep(_, after)) => {
                    let shared = common_prefix(span.of(self.old), after.of(self.new));
                    (shared, Edit::Keep(span.head(shared), after.head(shared)))
                }
                (Edit::Add(_), Edit::Remove(_)) | (Edit::Remove(_), Edit::Add(_)) => {
                    self.edits.swap(at, at + 1);
                    at += 1;
                    continue;
                }
                (Edit::Add(_), next @ Edit::Add(_)) | (Edit::Remove(_), next @ Edit::Remove(_)) => {
                    self.edits[at].grow_down(next.len());
                    self.edits.remove(at + 1);
                    continue;
                }
                (Edit::Keep(..), _) => panic!("only a change slides"),
            };
            if shared != 0 {
                if at > 0 && self.keeps(at - 1) {
                    self.edits[at - 1].grow_down(shared);
                } else {
                    self.edits.insert(at, uncovered);
                    at += 1;
                }
                self.edits[at].shift_down(shared);
                self.edits[at + 1].shrink_front(shared);
            } else if !self.edits[at + 1].is_empty() {
                break;
            }
            if self.edits[at + 1].is_empty() {
                self.edits.remove(at + 1);
            }
        }
        at
    }
}

/// A run of lines as the two diffs from the ancestor see it together.
#[derive(Clone, Copy)]
enum Piece {
    /// Lines all three texts have: the run in the ancestor.
    All(Span),
    /// Lines of the ancestor that neither side has.
    Ancestor(Span),
    /// Lines of the ancestor that ours has and theirs lacks: the runs in the ancestor and in ours.
    AncestorOurs(Span, Span),
    /// Lines of the ancestor that theirs has and ours lacks: the runs in the ancestor and in
    /// theirs.
    AncestorTheirs(Span, Span),
    /// Lines ours adds.
    Ours(Span),
    /// Lines theirs adds.
    Theirs(Span),
}

/// The steps of a diff from the ancestor, taken a part at a time.
struct Steps {
    /// The steps not yet looked at, the next one last.
    rest: Vec<Edit>,
    /// The step under way: what is left of it.
    current: Option<Edit>,
}

impl Steps {
    /// The steps of `edits`, the first one under way.
    fn new(mut edits: Vec<Edit>) -> Self {
        edits.reverse();
        let current = edits.pop();
        Self {
            rest: edits,
            current,
        }
    }

    /// Drops the first `len` lines of the step under way.
    fn shrink(&mut self, len: usize) {
        if let Some(edit) = &mut self.current {
            edit.shrink_front(len);
        }
    }

    /// Goes on to the next step if the one under way has no line left.
    fn advance(&mut self) {
        if self.current.is_none_or(|edit| edit.is_empty()) {
            self.current = self.rest.pop();
        }
    }
}

/// The two diffs from the ancestor as one sequence of runs, in the ancestor's order.
fn pieces(ours: Vec<Edit>, theirs: Vec<Edit>) -> Vec<Piece> {
    let (mut ours, mut theirs) = (Steps::new(ours), Steps::new(theirs));
    let mut pieces = Vec::new();
    while ours.current.is_some() || theirs.current.is_some() {
        let piece = match (ours.current, theirs.current) {
            // Additions are not held to each other: ours come first.
            (Some(Edit::Add(span)), _) => {
                ours.current = None;
                Piece::Ours(span)
            }
            (_, Some(Edit::Add(span))) => {
                theirs.current = None;
                Piece::Theirs(span)
            }
            (Some(mine), Some(yours)) => {
                let (Edit::Keep(ancestor, _) | Edit::Remove(ancestor)) = mine else {
                    unreachable!("additions are taken above")
                };
                let (Edit::Keep(same, _) | Edit::Remove(same)) = yours else {
                    unreachable!("additions are taken above")
                };
                assert_eq!(ancestor.start, same.start, "both diffs are at one line");
                let len = ancestor.len.min(same.len);
                ours.shrink(len);
                theirs.shrink(len);
                let ancestor = ancestor.head(len);
                match (mine, yours) {
                    (Edit::Keep(..), Edit::Keep(..)) => Piece::All(ancestor),
                    (Edit::Keep(_, mine), _) => Piece::AncestorOurs(ancestor, mine.head(len)),
                    (_, Edit::Keep(_, yours)) => Piece::AncestorTheirs(ancestor, yours.head(len)),
                    _ => Piece::Ancestor(ancestor),
                }
            }
            (Some(_), None) | (None, _) => unreachable!("both diffs cover the ancestor"),
        };
        pieces.push(piece);
        ours.advance();
        theirs.advance();
    }
    pieces
}

/// A part of the merged text.
#[derive(Clone, Copy)]
enum Region {
    /// Lines of the ancestor that both sides kept.
    Unchanged(Span),
    /// Lines the sides changed apart: the runs in the ancestor, in ours and in theirs.
    Conflict(Span, Span, Span),
    /// Lines of ours.
    Ours(Span),
    /// Lines of theirs.
    Theirs(Span),
}

/// What changed between two runs of unchanged lines, a run for each text that has a part in it.
#[derive(Default)]
struct Changed {
    /// The ancestor's lines, if a side dropped or kept some.
    ancestor: Option<Span>,
    /// Our lines.
    ours: Option<Span>,
    /// Their lines.
    theirs: Option<Span>,
}

impl Changed {
    /// Adds `more` to the run `run`.
    fn extend(run: &mut Option<Span>, more: Span) {
        match run {
            Some(run) if run.len == 0 => *run = more,
            Some(run) => {
                if more.len != 0 {
                    assert_eq!(run.start + run.len, more.start, "runs follow each other");
                    run.len += more.len;
                }
            }
            None => *run = Some(more),
        }
    }

    /// The region the runs make, if any, leaving none behind.
    fn take(&mut self) -> Option<Region> {
        match (self.ancestor.take(), self.ours.take(), self.theirs.take()) {
            (None, Some(ours), None) => Some(Region::Ours(ours)),
            (None, None, Some(theirs)) => Some(Region::Theirs(theirs)),
            (_, None, None) => None,
            (ancestor, ours, theirs) => Some(Region::Conflict(
                ancestor.unwrap_or(Span::EMPTY),
                ours.unwrap_or(Span::EMPTY),
                theirs.unwrap_or(Span::EMPTY),
            )),
        }
    }
}

/// The regions of the merged text that `pieces` make.
fn regions(pieces: &[Piece]) -> Vec<Region> {
    let mut changed = Changed::default();
    let mut regions = Vec::new();
    for &piece in pieces {
        match piece {
            Piece::All(ancestor) => {
                regions.extend(changed.take());
                regions.push(Region::Unchanged(ancestor));
            }
            Piece::Ancestor(ancestor) => {
                Changed::extend(&mut changed.ancestor, ancestor);
                Changed::extend(&mut changed.ours, Span::EMPTY);
                Changed::extend(&mut changed.theirs, Span::EMPTY);
            }
            Piece::AncestorOurs(ancestor, ours) => {
                Changed::extend(&mut changed.ancestor, ancestor);
                Changed::extend(&mut changed.ours, ours);
            }
            Piece::AncestorTheirs(ancestor, theirs) => {
                Changed::extend(&mut changed.ancestor, ancestor);
                Changed::extend(&mut changed.theirs, theirs);
            }
            Piece::Ours(ours) => Changed::extend(&mut changed.ours, ours),
            Piece::Theirs(theirs) => Changed::extend(&mut changed.theirs, theirs),
        }
    }
    regions.extend(changed.take());
    regions
}

/// A text as its lines, each with its line end, and a number for each line.
struct Text<'a> {
    /// The lines.
    lines: Vec<&'a str>,
    /// A number for each line: equal lines of any text have the same one.
    ids: Vec<usize>,
}

impl<'a> Text<'a> {
    /// The lines of `text`, numbered by `known`, which learns the new ones.
    fn new(text: &'a str, known: &mut BTreeMap<&'a str, usize>) -> Self {
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let ids = lines
            .iter()
            .map(|&line| {
                let next = known.len();
                *known.entry(line).or_insert(next)
            })
            .collect();
        Self { lines, ids }
    }

    /// Adds the lines of `span` to `output`.
    fn write(&self, span: Span, output: &mut String) {
        output.extend(
            self.lines[span.start..span.start + span.len]
                .iter()
                .copied(),
        );
    }
}

/// Merges two texts that come from one ancestor.
///
/// It gives the merged text if no change of `ours` meets one of `theirs`. If some do, it gives,
/// as the error, the text with each such place marked: our lines after `<<<<<<< ours`, the
/// ancestor's after `||||||| original`, theirs after `=======`, and `>>>>>>> theirs` at the
/// end. A marker follows a last line that has no line end on the same line.
///
/// # Errors
///
/// The text with its conflicts marked, if the two sides changed the same lines differently.
pub fn merge<'a>(ancestor: &'a str, ours: &'a str, theirs: &'a str) -> Result<String, String> {
    let mut known = BTreeMap::new();
    let ancestor = Text::new(ancestor, &mut known);
    let ours = Text::new(ours, &mut known);
    let theirs = Text::new(theirs, &mut known);

    let our_edits = Script::between(&ancestor.ids, &ours.ids);
    let their_edits = Script::between(&ancestor.ids, &theirs.ids);

    let mut conflicts = false;
    let mut output = String::new();
    for region in regions(&pieces(our_edits, their_edits)) {
        match region {
            Region::Unchanged(span) => ancestor.write(span, &mut output),
            Region::Ours(span) => ours.write(span, &mut output),
            Region::Theirs(span) => theirs.write(span, &mut output),
            Region::Conflict(original, mine, yours) => {
                // A conflict whose sides agree, or one of whose sides is the ancestor's, is none.
                if mine.of(&ours.ids) == yours.of(&theirs.ids) {
                    ours.write(mine, &mut output);
                } else if original.of(&ancestor.ids) == mine.of(&ours.ids) {
                    theirs.write(yours, &mut output);
                } else if original.of(&ancestor.ids) == yours.of(&theirs.ids) {
                    ours.write(mine, &mut output);
                } else {
                    conflicts = true;
                    output.push_str("<<<<<<< ours\n");
                    ours.write(mine, &mut output);
                    output.push_str("||||||| original\n");
                    ancestor.write(original, &mut output);
                    output.push_str("=======\n");
                    theirs.write(yours, &mut output);
                    output.push_str(">>>>>>> theirs\n");
                }
            }
        }
    }
    if conflicts { Err(output) } else { Ok(output) }
}
