//! The attributes of a tag.

use std::borrow::Cow;
use std::fmt;
use std::iter::FusedIterator;
use std::ops::Range;

use super::super::escape::normalize_attribute_value;
use super::super::name::QName;
use super::super::{Result, XmlVersion, find, is_blank};

/// An attribute: its name and its value as the tag writes it, without the quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attribute<'a> {
    /// The name.
    pub key: QName<'a>,
    /// The value as written: no reference is decoded.
    pub value: Cow<'a, str>,
}

impl<'a> Attribute<'a> {
    /// The value as XML has a reader give it: each tab and line end a space, each character
    /// reference its character, each reference to one of the five predefined entities what it
    /// stands for. A reference to any other entity is refused.
    pub fn normalized_value(&self, _version: XmlVersion) -> Result<Cow<'a, str>> {
        match normalize_attribute_value(&self.value)? {
            Cow::Borrowed(_) => Ok(self.value.clone()),
            Cow::Owned(normalized) => Ok(Cow::Owned(normalized)),
        }
    }
}

/// Why an attribute does not read. The positions are of bytes in the tag, from its name's start.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttrError {
    /// A name with no `=` after it: where one should be.
    ExpectedEq(usize),
    /// A `=` with nothing after it: the tag's end.
    ExpectedValue(usize),
    /// A value with no quote before it: where it starts.
    UnquotedValue(usize),
    /// A value with no quote after it: the tag's end, and the quote.
    ExpectedQuote(usize, u8),
    /// A name the tag already has: where this one is, and the earlier one.
    Duplicated(usize, usize),
}

impl fmt::Display for AttrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExpectedEq(at) => write!(
                f,
                "position {at}: attribute key must be directly followed by `=` or space"
            ),
            Self::ExpectedValue(at) => {
                write!(
                    f,
                    "position {at}: `=` must be followed by an attribute value"
                )
            }
            Self::UnquotedValue(at) => write!(
                f,
                "position {at}: attribute value must be enclosed in `\"` or `'`"
            ),
            Self::ExpectedQuote(at, quote) => write!(
                f,
                "position {at}: missing closing quote `{}` in attribute value",
                char::from(*quote)
            ),
            Self::Duplicated(at, earlier) => write!(
                f,
                "position {at}: duplicated attribute, previous declaration at position {earlier}"
            ),
        }
    }
}

impl std::error::Error for AttrError {}

/// Where an attribute's name and its value are in the tag.
type Spans = (Range<usize>, Range<usize>);

/// Where the next attribute is looked for.
#[derive(Clone, Copy, Debug)]
enum Resume {
    /// Nowhere: the tag is read.
    Done,
    /// At this byte.
    At(usize),
    /// After the unquoted word at this byte.
    AfterWord(usize),
    /// After the `=` at this byte and the value that follows it.
    AfterEqValue(usize),
}

/// The attributes of a tag in turn, each read or refused; reading goes on after one that is
/// refused. A name the tag already has is refused, unless [`Attributes::with_checks`] says not.
#[derive(Clone, Debug)]
pub struct Attributes<'a> {
    /// The tag between its brackets.
    buf: &'a str,
    resume: Resume,
    check_duplicates: bool,
    /// The names read so far.
    keys: Vec<Range<usize>>,
}

impl<'a> Attributes<'a> {
    /// The attributes of the tag `buf`, from the byte `from` after its name.
    pub(super) const fn wrap(buf: &'a str, from: usize) -> Self {
        Self {
            buf,
            resume: Resume::At(from),
            check_duplicates: true,
            keys: Vec::new(),
        }
    }

    /// Whether a name the tag already has is refused, as it is unless this says not.
    pub fn with_checks(&mut self, check: bool) -> &mut Self {
        self.check_duplicates = check;
        self
    }

    /// The end of the word at `from`: the next blank.
    fn word_end(&self, from: usize) -> Option<usize> {
        find(self.buf.as_bytes(), from, is_blank)
    }

    /// Where to look next, none at the tag's end.
    fn resume(&self) -> Option<usize> {
        let bytes = self.buf.as_bytes();
        match self.resume {
            Resume::Done => None,
            Resume::At(at) => (at <= bytes.len()).then_some(at),
            Resume::AfterWord(at) => self.word_end(at),
            Resume::AfterEqValue(at) => {
                let start = find(bytes, at, |byte| !is_blank(byte))?;
                match bytes[start] {
                    quote @ (b'"' | b'\'') => find(bytes, start + 1, |byte| byte == quote),
                    _ => self.word_end(start),
                }
            }
        }
    }

    /// The next attribute as the ranges of its name and its value, the tag's end reached.
    fn read(&mut self) -> Option<std::result::Result<Spans, AttrError>> {
        let bytes = self.buf.as_bytes();
        let len = bytes.len();
        let from = self.resume()?;
        self.resume = Resume::Done;

        // 1. The name, up to `=` or a blank; after blanks only `=` may follow.
        let start = find(bytes, from, |byte| !is_blank(byte))?;
        let Some(end) = find(bytes, start + 1, |byte| byte == b'=' || is_blank(byte)) else {
            return Some(Err(AttrError::ExpectedEq(len)));
        };
        let eq = if bytes[end] == b'=' {
            end
        } else {
            match find(bytes, end + 1, |byte| !is_blank(byte)) {
                Some(at) if bytes[at] == b'=' => at,
                Some(at) => {
                    self.resume = Resume::At(at);
                    return Some(Err(AttrError::ExpectedEq(at)));
                }
                None => return Some(Err(AttrError::ExpectedEq(len))),
            }
        };
        let key = start..end;
        if self.check_duplicates {
            let name = &bytes[key.clone()];
            if let Some(earlier) = self.keys.iter().find(|k| &bytes[(*k).clone()] == name) {
                self.resume = Resume::AfterEqValue(eq);
                return Some(Err(AttrError::Duplicated(start, earlier.start)));
            }
            self.keys.push(key.clone());
        }

        // 2. The value, between two quotes of one kind.
        let Some(open) = find(bytes, eq + 1, |byte| !is_blank(byte)) else {
            return Some(Err(AttrError::ExpectedValue(len)));
        };
        let quote = bytes[open];
        if quote != b'"' && quote != b'\'' {
            self.resume = Resume::AfterWord(open);
            return Some(Err(AttrError::UnquotedValue(open)));
        }
        let Some(close) = find(bytes, open + 1, |byte| byte == quote) else {
            return Some(Err(AttrError::ExpectedQuote(len, quote)));
        };
        self.resume = Resume::At(close + 1);
        Some(Ok((key, open + 1..close)))
    }
}

impl<'a> Iterator for Attributes<'a> {
    type Item = std::result::Result<Attribute<'a>, AttrError>;

    fn next(&mut self) -> Option<Self::Item> {
        let buf = self.buf;
        Some(self.read()?.map(|(key, value)| Attribute {
            key: QName(&buf[key]),
            value: Cow::Borrowed(&buf[value]),
        }))
    }
}

impl FusedIterator for Attributes<'_> {}
