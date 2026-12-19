//! Strings from regular expressions: a `&'static str` is the strategy of the strings it matches.
//!
//! Of the syntax of regular expressions, this is what is read: a character that stands for
//! itself; `\` before a punctuation character, for that character; a class `[..]` of characters
//! and ranges `a-z` (a `-` first or last is itself); `\PC`, any character that is no control
//! character; a group `(..)`; alternatives `a|b`; and after any of them `?`, `{n}` or
//! `{m,n}`. Anything else is a panic that names it: `.`, `*`, `+`, `{m,}`, `^`, `$`, a
//! negated class, a class inside a class, every other `\` escape, a group that starts with
//! `?`, and a repetition of a repetition.
//!
//! A class's characters are as likely as each other, and so are alternatives. A count is drawn
//! as a collection's size is. `\PC` is a printable ASCII character half of the time, and
//! otherwise a character of one of some forty ranges of Unicode, none of which holds a
//! control, format, surrogate, private-use or unassigned character: Latin, Greek, Cyrillic,
//! Hebrew, CJK, Hangul, combining marks, spaces, symbols and characters beyond the first plane
//! among them. It is not every such character.

use super::strategy::{Strategy, coin};
use super::test_runner::{Reason, TestRng};

/// The printable ASCII characters.
const ASCII: (u32, u32) = (0x20, 0x7e);

/// The ranges of characters outside ASCII, ends included, that `\PC` draws from: none holds a
/// character of a category of `C` (Unicode 15 and later). This shim's own.
pub const NOT_CONTROL: [(u32, u32); 40] = [
    (0xa0, 0xac),
    (0xae, 0xff),
    (0x100, 0x17f),
    (0x180, 0x24f),
    (0x300, 0x36f),
    (0x391, 0x3a1),
    (0x3a3, 0x3c9),
    (0x400, 0x4ff),
    (0x5d0, 0x5ea),
    (0x621, 0x64a),
    (0x905, 0x939),
    (0xe01, 0xe3a),
    (0x1e00, 0x1eff),
    (0x2000, 0x200a),
    (0x2010, 0x2027),
    (0x2028, 0x2029),
    (0x2030, 0x205e),
    (0x20a0, 0x20bf),
    (0x2190, 0x21ff),
    (0x2200, 0x22ff),
    (0x2500, 0x257f),
    (0x25a0, 0x25ff),
    (0x2600, 0x26ff),
    (0x3000, 0x303f),
    (0x3041, 0x3096),
    (0x30a0, 0x30ff),
    (0x4e00, 0x9fff),
    (0xac00, 0xd7a3),
    (0xf900, 0xfa6d),
    (0xfe30, 0xfe52),
    (0xff01, 0xff5e),
    (0xff61, 0xff9f),
    (0xfffc, 0xfffd),
    (0x1_0000, 0x1_000b),
    (0x1_d400, 0x1_d454),
    (0x1_f300, 0x1_f5ff),
    (0x1_f600, 0x1_f64f),
    (0x1_f680, 0x1_f6c5),
    (0x2_0000, 0x2_a6df),
    (0x3_0000, 0x3_134a),
];

/// A part of an expression.
enum Node {
    /// One character of these ranges, ends included.
    Class(Vec<(u32, u32)>),
    /// One character that is no control character.
    NotControl,
    /// Each part in turn.
    Sequence(Vec<Node>),
    /// One of the parts.
    Alternatives(Vec<Node>),
    /// The part some number of times, from the first count to the second.
    Repeated(Box<Node>, usize, usize),
}

/// An expression being read.
struct Parser<'a> {
    source: &'a str,
    characters: Vec<char>,
    at: usize,
}

impl Parser<'_> {
    /// Panics: the expression has `what` before the current position.
    fn unsupported(&self, what: &str) -> ! {
        panic!(
            "proptest shim: the regular expression {:?} has {what} at character {}, which this \
             shim does not generate (see the module's documentation)",
            self.source, self.at,
        )
    }

    fn peek(&self) -> Option<char> {
        self.characters.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let next = self.peek();
        if next.is_some() {
            self.at += 1;
        }
        next
    }

    /// The parts between `|`s, up to a `)` or the end.
    fn alternatives(&mut self) -> Node {
        let mut parts = vec![self.sequence()];
        while self.peek() == Some('|') {
            self.at += 1;
            parts.push(self.sequence());
        }
        if parts.len() == 1 {
            parts.remove(0)
        } else {
            Node::Alternatives(parts)
        }
    }

    fn sequence(&mut self) -> Node {
        let mut parts = Vec::new();
        while !matches!(self.peek(), None | Some('|' | ')')) {
            parts.push(self.repeated());
        }
        Node::Sequence(parts)
    }

    /// One part with the count after it, if it has one.
    fn repeated(&mut self) -> Node {
        let part = self.part();
        let (least, most) = match self.peek() {
            Some('?') => {
                self.at += 1;
                (0, 1)
            }
            Some('{') => {
                self.at += 1;
                self.counts()
            }
            Some('*' | '+') => {
                self.at += 1;
                self.unsupported("a repetition with no upper bound")
            }
            _ => return part,
        };
        if matches!(self.peek(), Some('?' | '*' | '+' | '{')) {
            self.at += 1;
            self.unsupported("a repetition of a repetition, or a lazy one");
        }
        Node::Repeated(Box::new(part), least, most)
    }

    /// The counts of a `{n}` or a `{m,n}`, after its `{`.
    fn counts(&mut self) -> (usize, usize) {
        let least = self.number();
        let most = match self.next() {
            Some('}') => return (least, least),
            Some(',') => {
                if self.peek() == Some('}') {
                    self.at += 1;
                    self.unsupported("a repetition with no upper bound");
                }
                self.number()
            }
            _ => self.unsupported("a count that is no `{n}` or `{m,n}`"),
        };
        if self.next() != Some('}') {
            self.unsupported("a count that is no `{n}` or `{m,n}`");
        }
        if most < least {
            self.unsupported("a count whose bounds are out of order");
        }
        (least, most)
    }

    fn number(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits: String = self.characters[start..self.at].iter().collect();
        match digits.parse() {
            Ok(number) => number,
            Err(_) => self.unsupported("a count that is no number"),
        }
    }

    fn part(&mut self) -> Node {
        match self.next() {
            Some('(') => {
                if self.peek() == Some('?') {
                    self.at += 1;
                    self.unsupported("a group that starts with `?`");
                }
                let inner = self.alternatives();
                if self.next() != Some(')') {
                    self.unsupported("a group with no `)`");
                }
                inner
            }
            Some('[') => self.class(),
            Some('\\') => match self.next() {
                Some('P') => {
                    if self.next() != Some('C') {
                        self.unsupported("a `\\P` class other than `\\PC`");
                    }
                    Node::NotControl
                }
                Some(c) if c.is_ascii_punctuation() => one(c),
                _ => self.unsupported("a `\\` escape other than `\\PC` and punctuation"),
            },
            Some(c @ ('.' | '^' | '$' | '*' | '+' | '?' | '{' | '}' | ']')) => {
                self.unsupported(&format!("`{c}` where a character is read"))
            }
            Some(c) => one(c),
            None => self.unsupported("an end where a character is read"),
        }
    }

    /// The class after its `[`.
    fn class(&mut self) -> Node {
        if self.peek() == Some('^') {
            self.at += 1;
            self.unsupported("a negated class");
        }
        let mut ranges = Vec::new();
        loop {
            let first = match self.next() {
                Some(']') => break,
                Some(c) => self.class_character(c),
                None => self.unsupported("a class with no `]`"),
            };
            // A `-` makes a range unless the class ends after it.
            let to_another = self.peek() == Some('-')
                && self.characters.get(self.at + 1).is_some_and(|&c| c != ']');
            let last = if to_another {
                self.at += 1;
                match self.next() {
                    Some(c) => self.class_character(c),
                    None => self.unsupported("a class with no `]`"),
                }
            } else {
                first
            };
            if last < first {
                self.unsupported("a range whose ends are out of order");
            }
            if first < '\u{e000}' && last > '\u{d7ff}' {
                self.unsupported("a range across the surrogates");
            }
            ranges.push((u32::from(first), u32::from(last)));
        }
        if ranges.is_empty() {
            self.unsupported("an empty class");
        }
        Node::Class(ranges)
    }

    /// The character that `c`, read inside a class, stands for.
    fn class_character(&mut self, c: char) -> char {
        match c {
            '[' => self.unsupported("a class inside a class"),
            '\\' => match self.next() {
                Some(escaped) if escaped.is_ascii_punctuation() => escaped,
                _ => self.unsupported("a `\\` escape other than punctuation, in a class"),
            },
            _ => c,
        }
    }
}

/// The class of one character.
fn one(c: char) -> Node {
    Node::Class(vec![(u32::from(c), u32::from(c))])
}

/// The expression `source`, read.
fn parse(source: &str) -> Node {
    let mut parser = Parser {
        source,
        characters: source.chars().collect(),
        at: 0,
    };
    let node = parser.alternatives();
    if parser.peek().is_some() {
        parser.at += 1;
        parser.unsupported("a `)` with no group");
    }
    node
}

/// A position below `count`.
fn below(rng: &mut TestRng, count: usize) -> usize {
    rng.size_between(0, count - 1)
}

/// A character of `ranges`, each as likely as the others.
fn character(rng: &mut TestRng, ranges: &[(u32, u32)]) -> char {
    let total: u64 = ranges
        .iter()
        .map(|(first, last)| u64::from(last - first) + 1)
        .sum();
    let mut pick = rng.below(total);
    for &(first, last) in ranges {
        let count = u64::from(last - first) + 1;
        if pick < count {
            let offset = u32::try_from(pick).expect("an offset in a range of characters");
            return char::from_u32(first + offset).expect("no range holds a surrogate");
        }
        pick -= count;
    }
    unreachable!("the pick is below the ranges' size")
}

/// Appends to `text` a string that `node` matches.
fn append(node: &Node, rng: &mut TestRng, text: &mut String) {
    match node {
        Node::Class(ranges) => text.push(character(rng, ranges)),
        Node::NotControl => {
            let range = if coin(rng) {
                ASCII
            } else {
                NOT_CONTROL[below(rng, NOT_CONTROL.len())]
            };
            text.push(character(rng, &[range]));
        }
        Node::Sequence(parts) => {
            for part in parts {
                append(part, rng, text);
            }
        }
        Node::Alternatives(parts) => {
            let pick = usize::try_from(
                rng.below(u64::try_from(parts.len()).expect("a length fits in 64 bits")),
            )
            .expect("a position below a length fits a size");
            append(&parts[pick], rng, text);
        }
        Node::Repeated(part, least, most) => {
            for _ in 0..rng.size_between(*least, *most) {
                append(part, rng, text);
            }
        }
    }
}

/// A string that the regular expression `regex` matches whole. This shim's own.
///
/// # Panics
///
/// If the expression is outside the syntax this module reads.
pub fn matching(regex: &str, rng: &mut TestRng) -> String {
    let mut text = String::new();
    append(&parse(regex), rng, &mut text);
    text
}

impl Strategy for &'static str {
    type Value = String;

    /// # Panics
    ///
    /// If the expression is outside the syntax this module reads.
    fn generate(&self, rng: &mut TestRng) -> Result<String, Reason> {
        Ok(matching(self, rng))
    }
}
