//! One glob of a gitignore line, read and matched as the `globset` crate does under the options
//! the `ignore` crate sets for such a line: `/` is matched by a literal `/` or by `**` alone, a
//! backslash escapes the next character, letters match by case, and a `[` with no `]` after it
//! is a literal `[`. Paths are bytes: `?` and a class match one byte.
//!
//! The crate turns a glob into a regular expression; this module runs the glob's tokens as a
//! small automaton instead, and keeps the crate's shortcuts for plain names and extensions,
//! which read a path's last component and so never match a path that ends in `..`.

use std::fmt;

/// One piece of a glob.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// This character.
    Literal(char),
    /// `?`: one byte that is no `/`.
    Any,
    /// `*`: any bytes that are no `/`.
    ZeroOrMore,
    /// `**/` at the start: nothing, or anything that ends in `/`.
    RecursivePrefix,
    /// `/**` at the end: `/` and anything.
    RecursiveSuffix,
    /// `/**/`: `/`, or `/`, anything and `/`.
    RecursiveZeroOrMore,
    /// `[...]`: one byte of these ranges, or one outside them.
    Class {
        /// Whether the class began with `!` or `^`.
        negated: bool,
        /// The ranges, a single character as a range of itself.
        ranges: Vec<(char, char)>,
    },
    /// `{a,b}`: one of these.
    Alternates(Vec<Vec<Token>>),
}

/// Why a glob is no glob. Its text is the `globset` crate's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum GlobError {
    /// A range in a class whose end sorts before its start.
    InvalidRange(char, char),
    /// A `}` with no `{` before it.
    UnopenedAlternates,
    /// A `{` with no `}` after it.
    UnclosedAlternates,
    /// A backslash at the end.
    DanglingEscape,
}

impl fmt::Display for GlobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange(start, end) => write!(f, "invalid range; '{start}' > '{end}'"),
            Self::UnopenedAlternates => {
                f.write_str("unopened alternate group; missing '{' (maybe escape '}' with '[}]'?)")
            }
            Self::UnclosedAlternates => {
                f.write_str("unclosed alternate group; missing '}' (maybe escape '{' with '[{]'?)")
            }
            Self::DanglingEscape => f.write_str("dangling '\\'"),
        }
    }
}

/// The reader of one glob's characters.
struct Parser<'a> {
    /// The glob.
    chars: &'a [char],
    /// How many of them are read.
    at: usize,
    /// The token lists being written: the glob's own, then one per alternative still open.
    branches: Vec<Vec<Token>>,
    /// For each open `{`, how many lists there were before it.
    open: Vec<usize>,
    /// Set once a `[` had no `]`: from then on a `[` is a literal.
    no_classes: bool,
}

impl Parser<'_> {
    /// The next character, read.
    fn bump(&mut self) -> Option<char> {
        let next = self.chars.get(self.at).copied()?;
        self.at += 1;
        Some(next)
    }

    /// The next character, not read.
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    /// Adds a token to the list being written.
    fn push(&mut self, token: Token) {
        if let Some(list) = self.branches.last_mut() {
            list.push(token);
        }
    }

    /// Reads the whole glob.
    fn run(mut self) -> Result<Vec<Token>, GlobError> {
        while let Some(c) = self.bump() {
            match c {
                '?' => self.push(Token::Any),
                '*' => self.star(),
                '[' if !self.no_classes => self.class()?,
                '{' => {
                    self.open.push(self.branches.len());
                    self.branches.push(Vec::new());
                }
                '}' => {
                    let start = self.open.pop().ok_or(GlobError::UnopenedAlternates)?;
                    let alternatives = self.branches.split_off(start);
                    self.push(Token::Alternates(alternatives));
                }
                ',' if !self.open.is_empty() => self.branches.push(Vec::new()),
                '\\' => {
                    let escaped = self.bump().ok_or(GlobError::DanglingEscape)?;
                    self.push(Token::Literal(escaped));
                }
                c => self.push(Token::Literal(c)),
            }
        }
        if self.branches.len() > 1 {
            return Err(GlobError::UnclosedAlternates);
        }
        Ok(self.branches.pop().unwrap_or_default())
    }

    /// Two `*` that are no `**` of their own component.
    fn two_stars(&mut self) {
        self.push(Token::ZeroOrMore);
        self.push(Token::ZeroOrMore);
    }

    /// A `*`, just read, and a second one if it follows.
    fn star(&mut self) {
        // 1. One star.
        let before = self.at.checked_sub(2).map(|at| self.chars[at]);
        if self.peek() != Some('*') {
            self.push(Token::ZeroOrMore);
            return;
        }
        self.at += 1;

        // 2. Two at the start of a list: a prefix when a component of their own.
        if self.branches.last().is_none_or(Vec::is_empty) {
            match self.peek() {
                None | Some('/') => {
                    self.push(Token::RecursivePrefix);
                    self.bump();
                }
                Some(_) => self.two_stars(),
            }
            return;
        }

        // 3. Two later: they must begin a component and end one.
        let begins =
            before == Some('/') || (self.branches.len() > 1 && matches!(before, Some(',' | '{')));
        if !begins {
            self.two_stars();
            return;
        }
        let ends = match self.peek() {
            None => true,
            Some(',' | '}') if self.branches.len() >= 2 => true,
            Some('/') => {
                self.at += 1;
                false
            }
            Some(_) => {
                self.two_stars();
                return;
            }
        };

        // 4. They take the place of the token before them, the separator.
        let Some(list) = self.branches.last_mut() else {
            return;
        };
        let token = match list.pop() {
            Some(Token::RecursivePrefix) => Token::RecursivePrefix,
            Some(Token::RecursiveSuffix) => Token::RecursiveSuffix,
            _ if ends => Token::RecursiveSuffix,
            _ => Token::RecursiveZeroOrMore,
        };
        list.push(token);
    }

    /// A class, its `[` just read; a literal `[` when no `]` ends it.
    fn class(&mut self) -> Result<(), GlobError> {
        let resume = self.at;
        let negated = matches!(self.peek(), Some('!' | '^'));
        if negated {
            self.at += 1;
        }
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut first = true;
        let mut half = false;
        loop {
            let Some(c) = self.bump() else {
                self.at = resume;
                self.no_classes = true;
                self.push(Token::Literal('['));
                return Ok(());
            };
            match c {
                ']' if !first => break,
                '-' if !first && !half => half = true,
                c if half => {
                    if let Some(range) = ranges.last_mut() {
                        if c < range.0 {
                            return Err(GlobError::InvalidRange(range.0, c));
                        }
                        range.1 = c;
                    }
                    half = false;
                }
                c => ranges.push((c, c)),
            }
            first = false;
        }
        if half {
            ranges.push(('-', '-'));
        }
        self.push(Token::Class { negated, ranges });
        Ok(())
    }
}

/// One step of a compiled glob. A step that reads a byte goes on to the step after it.
#[derive(Clone, Debug)]
enum Step {
    /// Reads this byte.
    Byte(u8),
    /// Reads one byte that is no `/`.
    NotSlash,
    /// Reads one byte.
    AnyByte,
    /// Reads one byte inside these ranges, or one outside them.
    Set {
        /// Whether the byte must lie outside.
        negated: bool,
        /// The ranges, ends included.
        ranges: Vec<(u8, u8)>,
    },
    /// Goes on at both steps.
    Split(usize, usize),
    /// Goes on at this step.
    Jump(usize),
}

/// The bytes of a character.
fn bytes_of(c: char) -> Vec<u8> {
    c.encode_utf8(&mut [0; 4]).as_bytes().to_vec()
}

/// Whether these tokens read anything: a group of alternatives that are all empty does not.
fn reads(tokens: &[Token]) -> bool {
    tokens.iter().any(|token| match token {
        Token::Alternates(alternatives) => alternatives.iter().any(|tokens| reads(tokens)),
        _ => true,
    })
}

/// A compiled glob: its steps, accepted when the step after the last is reached at the end of
/// the path.
#[derive(Clone, Debug)]
struct Program(Vec<Step>);

impl Program {
    /// The program of a whole glob.
    fn new(tokens: &[Token]) -> Self {
        let mut program = Self(Vec::new());
        if tokens == [Token::RecursivePrefix] {
            program.repeat(Step::AnyByte);
        } else {
            program.tokens(tokens);
        }
        program
    }

    /// Any number of `step`.
    fn repeat(&mut self, step: Step) {
        let at = self.0.len();
        self.0.push(Step::Split(at + 1, at + 3));
        self.0.push(step);
        self.0.push(Step::Jump(at));
    }

    /// Nothing, or anything and then `/`.
    fn maybe_components(&mut self) {
        let at = self.0.len();
        self.0.push(Step::Jump(at));
        self.repeat(Step::AnyByte);
        self.0.push(Step::Byte(b'/'));
        self.0[at] = Step::Split(at + 1, self.0.len());
    }

    /// The steps of `tokens`.
    fn tokens(&mut self, tokens: &[Token]) {
        for token in tokens {
            match token {
                Token::Literal(c) => self.0.extend(bytes_of(*c).into_iter().map(Step::Byte)),
                Token::Any => self.0.push(Step::NotSlash),
                Token::ZeroOrMore => self.repeat(Step::NotSlash),
                Token::RecursivePrefix => self.maybe_components(),
                Token::RecursiveSuffix => {
                    self.0.push(Step::Byte(b'/'));
                    self.repeat(Step::AnyByte);
                }
                Token::RecursiveZeroOrMore => {
                    self.0.push(Step::Byte(b'/'));
                    self.maybe_components();
                }
                Token::Class { negated, ranges } => self.0.push(Step::Set {
                    negated: *negated,
                    ranges: byte_ranges(ranges),
                }),
                Token::Alternates(alternatives) => self.alternatives(alternatives),
            }
        }
    }

    /// One of `alternatives`, the empty ones left out as the crate leaves them.
    fn alternatives(&mut self, alternatives: &[Vec<Token>]) {
        let kept: Vec<&Vec<Token>> = (alternatives.iter())
            .filter(|tokens| reads(tokens))
            .collect();
        let mut ends = Vec::new();
        for (nth, tokens) in kept.iter().enumerate() {
            if nth + 1 == kept.len() {
                self.tokens(tokens);
                break;
            }
            let at = self.0.len();
            self.0.push(Step::Jump(at));
            self.tokens(tokens);
            ends.push(self.0.len());
            self.0.push(Step::Jump(at));
            self.0[at] = Step::Split(at + 1, self.0.len());
        }
        let end = self.0.len();
        for at in ends {
            self.0[at] = Step::Jump(end);
        }
    }

    /// Whether the program reads the whole of `path`.
    fn accepts(&self, path: &[u8]) -> bool {
        let mut now = Threads::new(self.0.len() + 1);
        let mut next = Threads::new(self.0.len() + 1);
        now.add(self, 0);
        for &byte in path {
            if now.steps.is_empty() {
                return false;
            }
            next.clear();
            for &at in &now.steps {
                let read = match self.0.get(at) {
                    Some(Step::Byte(wanted)) => *wanted == byte,
                    Some(Step::NotSlash) => byte != b'/',
                    Some(Step::AnyByte) => true,
                    Some(Step::Set { negated, ranges }) => {
                        ranges
                            .iter()
                            .any(|&(low, high)| (low..=high).contains(&byte))
                            != *negated
                    }
                    Some(Step::Split(..) | Step::Jump(_)) | None => false,
                };
                if read {
                    next.add(self, at + 1);
                }
            }
            std::mem::swap(&mut now, &mut next);
        }
        now.seen[self.0.len()]
    }
}

/// The byte ranges a class of characters stands for. The crate writes each character's bytes
/// into a class of bytes, so a character of several bytes gives each of them, and a range
/// between two characters runs from the first one's last byte to the second one's first.
fn byte_ranges(ranges: &[(char, char)]) -> Vec<(u8, u8)> {
    let mut bytes = Vec::new();
    for &(start, end) in ranges {
        let first = bytes_of(start);
        if start == end {
            bytes.extend(first.into_iter().map(|byte| (byte, byte)));
            continue;
        }
        let second = bytes_of(end);
        let (low, singles) = first.split_last().unwrap_or((&0, &[]));
        let (high, rest) = second.split_first().unwrap_or((&0, &[]));
        bytes.extend(singles.iter().map(|&byte| (byte, byte)));
        bytes.push((*low, *high));
        bytes.extend(rest.iter().map(|&byte| (byte, byte)));
    }
    bytes
}

/// The steps a program stands at.
struct Threads {
    /// The steps that read a byte, and the end.
    steps: Vec<usize>,
    /// Which steps were reached.
    seen: Vec<bool>,
}

impl Threads {
    /// No step of a program of `len` steps, its end counted.
    fn new(len: usize) -> Self {
        Self {
            steps: Vec::new(),
            seen: vec![false; len],
        }
    }

    /// No step.
    fn clear(&mut self) {
        self.steps.clear();
        self.seen.fill(false);
    }

    /// Step `at`, and every step it goes on to without reading.
    fn add(&mut self, program: &Program, at: usize) {
        let mut todo = vec![at];
        while let Some(at) = todo.pop() {
            if std::mem::replace(&mut self.seen[at], true) {
                continue;
            }
            match program.0.get(at) {
                Some(Step::Split(one, other)) => todo.extend([*one, *other]),
                Some(Step::Jump(to)) => todo.push(*to),
                _ => self.steps.push(at),
            }
        }
    }
}

/// A path to match: its bytes, its last component and that component's extension, as the crate
/// reads them.
pub(super) struct Candidate<'a> {
    /// The whole path.
    path: &'a [u8],
    /// What follows the last `/`; empty for a path that ends in `/` or whose last component
    /// is `..`.
    name: &'a [u8],
    /// The name from its last `.` on; empty when it has none.
    extension: &'a [u8],
}

impl<'a> Candidate<'a> {
    /// The candidate of `path`.
    pub(super) fn new(path: &'a [u8]) -> Self {
        let start = path
            .iter()
            .rposition(|&byte| byte == b'/')
            .map_or(0, |at| at + 1);
        let name = match &path[start..] {
            b".." => &[],
            name => name,
        };
        let dot = name.iter().rposition(|&byte| byte == b'.');
        let extension = dot.map_or(&[][..], |at| &name[at..]);
        Self {
            path,
            name,
            extension,
        }
    }
}

/// How a glob is matched: the crate's shortcut for its shape, or its program.
#[derive(Clone, Debug)]
enum How {
    /// The path's last component is this.
    Name(Vec<u8>),
    /// The path is this.
    Path(Vec<u8>),
    /// The last component's extension is this.
    Extension(Vec<u8>),
    /// The path begins with this.
    Prefix(Vec<u8>),
    /// The path ends with this, or is this without its leading `/`.
    Suffix(Vec<u8>),
    /// The last component's extension is this, and the program reads the path.
    ExtensionThen(Vec<u8>, Program),
    /// The program reads the path.
    Steps(Program),
}

/// The characters of `tokens` when all are literals.
fn literal(tokens: &[Token]) -> Option<String> {
    (tokens.iter())
        .map(|token| match token {
            Token::Literal(c) => Some(*c),
            _ => None,
        })
        .collect()
}

/// The extension every path of these tokens ends with: the literals after the last literal
/// `.`, when nothing but literals follows it and none is `/`.
fn required_extension(tokens: &[Token]) -> Option<String> {
    let mut reversed = Vec::new();
    for token in tokens.iter().rev() {
        match token {
            Token::Literal('/') => return None,
            Token::Literal(c) => {
                reversed.push(*c);
                if *c == '.' {
                    return Some(reversed.into_iter().rev().collect());
                }
            }
            _ => return None,
        }
    }
    None
}

impl How {
    /// The way the crate matches `tokens`.
    fn new(tokens: &[Token]) -> Self {
        let (prefixed, rest) = match tokens.split_first() {
            Some((Token::RecursivePrefix, rest)) => (true, rest),
            _ => (false, tokens),
        };
        let whole = literal(tokens).filter(|text| !text.is_empty());
        let tail = literal(rest).filter(|text| !text.is_empty());

        // 1. `**/name`, then a plain path.
        if let Some(name) = tail.as_ref().filter(|name| prefixed && !name.contains('/')) {
            return Self::Name(name.clone().into_bytes());
        }
        if let Some(path) = whole {
            return Self::Path(path.into_bytes());
        }

        // 2. `**/*.ext`.
        if let (true, [Token::ZeroOrMore, Token::Literal('.'), after @ ..]) = (prefixed, rest)
            && let Some(after) = literal(after).filter(|text| !text.contains(['.', '/']))
        {
            return Self::Extension(format!(".{after}").into_bytes());
        }

        // 3. `literal/**`, then `**/some/path`.
        if let Some((Token::RecursiveSuffix, before)) = tokens.split_last()
            && let Some(before) = literal(before)
        {
            return Self::Prefix(format!("{before}/").into_bytes());
        }
        if let Some(path) = tail.filter(|_| prefixed) {
            return Self::Suffix(format!("/{path}").into_bytes());
        }

        // 4. A literal extension at the end, or nothing to go by.
        let program = Program::new(tokens);
        match required_extension(tokens) {
            Some(extension) => Self::ExtensionThen(extension.into_bytes(), program),
            None => Self::Steps(program),
        }
    }
}

/// A glob, ready to match paths.
#[derive(Clone, Debug)]
pub(super) struct Glob(How);

impl Glob {
    /// The glob written as `text`.
    pub(super) fn new(text: &str) -> Result<Self, GlobError> {
        let chars: Vec<char> = text.chars().collect();
        let parser = Parser {
            chars: &chars,
            at: 0,
            branches: vec![Vec::new()],
            open: Vec::new(),
            no_classes: false,
        };
        Ok(Self(How::new(&parser.run()?)))
    }

    /// How many steps the glob's program has; none for a glob matched by a shortcut.
    pub(super) fn steps(&self) -> usize {
        match &self.0 {
            How::ExtensionThen(_, program) | How::Steps(program) => program.0.len(),
            _ => 0,
        }
    }

    /// Whether the glob matches the whole of `candidate`.
    pub(super) fn is_match(&self, candidate: &Candidate<'_>) -> bool {
        match &self.0 {
            How::Name(name) => !candidate.name.is_empty() && candidate.name == name.as_slice(),
            How::Path(path) => candidate.path == path.as_slice(),
            How::Extension(extension) => {
                !candidate.extension.is_empty() && candidate.extension == extension.as_slice()
            }
            How::Prefix(prefix) => candidate.path.starts_with(prefix),
            How::Suffix(suffix) => {
                candidate.path.ends_with(suffix) || candidate.path == &suffix[1..]
            }
            How::ExtensionThen(extension, program) => {
                candidate.extension == extension.as_slice() && program.accepts(candidate.path)
            }
            How::Steps(program) => program.accepts(candidate.path),
        }
    }
}
