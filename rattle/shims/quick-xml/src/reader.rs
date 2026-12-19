//! The reader of a document held in a string.

use super::errors::{IllFormedError, SyntaxError};
use super::events::{
    BytesCData, BytesDecl, BytesEnd, BytesPI, BytesRef, BytesStart, BytesText, Event,
};
use super::{Error, Result, find, is_blank};

/// What the reader stands at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The document's start.
    Start,
    /// Text, or what begins after it.
    Text,
    /// A `&`.
    Reference,
    /// A `<`.
    Markup,
    /// Nothing more to read.
    Done,
}

/// The index of the `>` that ends the tag `bytes` starts with, looked for from `from`: the
/// first outside a quoted value. Else what the tag ends inside of.
fn tag_end(bytes: &[u8], from: usize) -> std::result::Result<usize, SyntaxError> {
    let mut quote = None;
    for (at, &byte) in bytes.iter().enumerate().skip(from) {
        match quote {
            None if byte == b'>' => return Ok(at),
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            Some(open) if byte == open => quote = None,
            _ => {}
        }
    }
    Err(match quote {
        None => SyntaxError::UnclosedTag,
        Some(b'\'') => SyntaxError::UnclosedSingleQuotedAttributeValue,
        Some(_) => SyntaxError::UnclosedDoubleQuotedAttributeValue,
    })
}

/// The index of the first `>` at or after `from` that has the two bytes `before` just before
/// it, both of them at or after `floor`.
fn closed_by(bytes: &[u8], from: usize, floor: usize, before: [u8; 2]) -> Option<usize> {
    let mut at = from;
    loop {
        at = find(bytes, at, |byte| byte == b'>')?;
        if at >= floor + 2 && bytes[at - 2..at] == before[..] {
            return Some(at);
        }
        at += 1;
    }
}

/// The index of the first `>` after `from` that has a `?` just before it.
fn instruction_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from + 1;
    loop {
        at = find(bytes, at, |byte| byte == b'>')?;
        if bytes[at - 1] == b'?' {
            return Some(at);
        }
        at += 1;
    }
}

/// Where the internal subset of a document type goes on after the markup whose `<` stands just
/// before `from`; none when the document ends inside it. A comment and a processing instruction
/// end as they do in a document, an entity, an attribute list and a notation at a `>` outside
/// quotes, anything else at the next `>`.
fn declaration_end(bytes: &[u8], from: usize) -> Option<usize> {
    let markup = &bytes[from..];
    if markup.starts_with(b"?") {
        instruction_end(bytes, from + 1)
    } else if markup.starts_with(b"!--") {
        closed_by(bytes, from + 3, from + 3, *b"--")
    } else if markup.starts_with(b"!ENTITY") {
        tag_end(bytes, from + 7).ok()
    } else if markup.starts_with(b"!ATTLIST") {
        tag_end(bytes, from + 8).ok()
    } else if markup.starts_with(b"!NOTATION") {
        tag_end(bytes, from + 9).ok()
    } else {
        find(bytes, from, |byte| byte == b'>')
    }
}

/// The index of the `>` that ends the document type `bytes` starts with: the first outside the
/// quoted literals before the internal subset, or the first after that subset, which `[` opens
/// and the first `]` outside its markup closes.
fn doctype_end(bytes: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        let stop = find(bytes, at, |byte| matches!(byte, b'\'' | b'"' | b'[' | b'>'))?;
        match bytes[stop] {
            b'>' => return Some(stop),
            b'[' => {
                at = stop + 1;
                break;
            }
            quote => at = find(bytes, stop + 1, |byte| byte == quote)? + 1,
        }
    }
    loop {
        let stop = find(bytes, at, |byte| byte == b']' || byte == b'<')?;
        if bytes[stop] == b']' {
            return find(bytes, stop + 1, |byte| byte == b'>');
        }
        at = declaration_end(bytes, stop + 1)?;
    }
}

/// A reader of the XML document in a string, an event at a call.
///
/// It reads as the crate's reader does with its settings as they start: an end tag has to name
/// the open element, an empty element is one event, text is not trimmed and a comment may hold
/// `--`. After a refusal that is [`Error::IllFormed`] it reads on; after any other it gives only
/// the end.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    /// What is left to read.
    rest: &'a str,
    /// The bytes read, a byte order mark at the start not counted.
    offset: usize,
    /// Where the last refusal was.
    last_error: usize,
    state: State,
    /// The names of the open elements, one after the other.
    open_names: String,
    /// Where each of those names starts in `open_names`.
    open_starts: Vec<usize>,
}

impl<'a> Reader<'a> {
    /// A reader of the document `s`.
    pub const fn from_str(s: &'a str) -> Self {
        Self {
            rest: s,
            offset: 0,
            last_error: 0,
            state: State::Start,
            open_names: String::new(),
            open_starts: Vec::new(),
        }
    }

    /// How many bytes are read, a byte order mark at the document's start not counted.
    pub fn buffer_position(&self) -> u64 {
        u64::try_from(self.offset).unwrap_or(u64::MAX)
    }

    /// Where the last refusal was, counted as [`Reader::buffer_position`] counts; zero before
    /// any. It is the `<` of the markup refused, or the `&` of a reference, but for a document
    /// type without a name, where it is the `>`.
    pub fn error_position(&self) -> u64 {
        u64::try_from(self.last_error).unwrap_or(u64::MAX)
    }

    /// The next event; [`Event::Eof`] at the end, and at every call after it.
    pub fn read_event(&mut self) -> Result<Event<'a>> {
        let event = loop {
            match self.state {
                State::Start => {
                    self.rest = self.rest.strip_prefix("\u{feff}").unwrap_or(self.rest);
                    self.state = State::Text;
                }
                State::Text => {
                    if let Some(event) = self.text() {
                        break Ok(event);
                    }
                }
                State::Reference => break self.reference(),
                State::Markup => break self.markup(),
                State::Done => break Ok(Event::Eof),
            }
        };
        if matches!(event, Ok(Event::Eof) | Err(Error::Syntax(_))) {
            self.state = State::Done;
        }
        event
    }

    /// Takes the next `len` bytes.
    fn take(&mut self, len: usize) -> &'a str {
        let (taken, rest) = self.rest.split_at(len);
        self.rest = rest;
        self.offset += len;
        taken
    }

    /// The text up to the next `<` or `&`; none when the reader stands at one.
    fn text(&mut self) -> Option<Event<'a>> {
        let bytes = self.rest.as_bytes();
        let stop = find(bytes, 0, |byte| byte == b'<' || byte == b'&');
        self.state = match stop.map(|at| bytes[at]) {
            Some(b'<') => State::Markup,
            Some(_) => State::Reference,
            None => State::Done,
        };
        match stop {
            Some(0) => None,
            Some(at) => Some(Event::Text(BytesText::wrap(self.take(at)))),
            None if bytes.is_empty() => Some(Event::Eof),
            None => Some(Event::Text(BytesText::wrap(self.take(bytes.len())))),
        }
    }

    /// The reference at the `&` the reader stands at: up to its `;`, refused when a `&`, a `<`
    /// or the end comes first.
    fn reference(&mut self) -> Result<Event<'a>> {
        let start = self.offset;
        let bytes = self.rest.as_bytes();
        let stop = find(bytes, 1, |byte| matches!(byte, b';' | b'&' | b'<'));
        match stop.map(|at| (at, bytes[at])) {
            Some((at, b';')) => {
                self.state = State::Text;
                let whole = self.take(at + 1);
                return Ok(Event::GeneralRef(BytesRef::wrap(&whole[1..at])));
            }
            Some((at, next)) => {
                if next == b'<' {
                    self.state = State::Markup;
                }
                self.take(at);
            }
            None => {
                self.state = State::Done;
                self.take(bytes.len());
            }
        }
        self.last_error = start;
        Err(IllFormedError::UnclosedReference.into())
    }

    /// The markup at the `<` the reader stands at.
    fn markup(&mut self) -> Result<Event<'a>> {
        self.state = State::Text;
        let start = self.offset;
        let bytes = self.rest.as_bytes();
        let kind = bytes.get(1).copied();
        let end = match kind {
            None => Err(SyntaxError::UnclosedTag),
            Some(b'!') => match bytes.get(2) {
                Some(b'[') => closed_by(bytes, 0, 0, *b"]]").ok_or(SyntaxError::UnclosedCData),
                Some(b'-') => closed_by(bytes, 0, 4, *b"--").ok_or(SyntaxError::UnclosedComment),
                Some(b'D' | b'd') => doctype_end(bytes).ok_or(SyntaxError::UnclosedDoctype),
                _ => Err(SyntaxError::InvalidBangMarkup),
            },
            Some(b'?') => instruction_end(bytes, 0).ok_or_else(|| {
                let declaration = bytes.starts_with(b"<?xml")
                    && bytes
                        .get(5)
                        .is_none_or(|&byte| is_blank(byte) || byte == b'?');
                if declaration {
                    SyntaxError::UnclosedXmlDecl
                } else {
                    SyntaxError::UnclosedPI
                }
            }),
            Some(_) => tag_end(bytes, 0),
        };
        let end = match end {
            Ok(end) => end,
            Err(e) => {
                if !matches!(e, SyntaxError::InvalidBangMarkup) && kind.is_some() {
                    self.take(bytes.len());
                }
                self.last_error = start;
                return Err(e.into());
            }
        };
        let third = bytes.get(2).copied();
        let buf = self.take(end + 1);
        match kind {
            Some(b'!') => self.bang(buf, third),
            Some(b'/') => self.end(buf),
            Some(b'?') => self.instruction(buf),
            _ => Ok(self.start(buf)),
        }
    }

    /// The comment, CDATA section or document type `buf`, from `<!` to its `>`; `third` is the
    /// byte after `<!`, which said where it ends.
    fn bang(&mut self, buf: &'a str, third: Option<u8>) -> Result<Event<'a>> {
        let len = buf.len();
        let bytes = buf.as_bytes();
        match third {
            Some(b'-') if buf.starts_with("<!--") => {
                Ok(Event::Comment(BytesText::wrap(&buf[4..len - 3])))
            }
            Some(b'[') if buf.starts_with("<![CDATA[") => {
                Ok(Event::CData(BytesCData::wrap(&buf[9..len - 3])))
            }
            Some(b'D' | b'd')
                if bytes
                    .get(..9)
                    .is_some_and(|keyword| keyword.eq_ignore_ascii_case(b"<!DOCTYPE")) =>
            {
                if let Some(name) =
                    find(bytes, 9, |byte| !is_blank(byte)).filter(|&at| at < len - 1)
                {
                    Ok(Event::DocType(BytesText::wrap(&buf[name..len - 1])))
                } else {
                    self.last_error = self.offset - 1;
                    Err(IllFormedError::MissingDoctypeName.into())
                }
            }
            _ => {
                self.last_error = self.offset - len;
                Err(match third {
                    Some(b'-') => SyntaxError::UnclosedComment,
                    Some(b'[') => SyntaxError::UnclosedCData,
                    _ => SyntaxError::UnclosedDoctype,
                }
                .into())
            }
        }
    }

    /// The end tag `buf`, from `</` to its `>`: it has to name the innermost open element.
    fn end(&mut self, buf: &'a str) -> Result<Event<'a>> {
        let content = &buf[2..buf.len() - 1];
        let name = match content.as_bytes().iter().rposition(|&byte| !is_blank(byte)) {
            Some(last) => &content[..=last],
            None => content,
        };
        let Some(open) = self.open_starts.pop() else {
            self.last_error = self.offset - buf.len();
            return Err(IllFormedError::UnmatchedEndTag(name.to_owned()).into());
        };
        let expected = self.open_names.split_off(open);
        if name != expected.as_str() {
            self.last_error = self.offset - buf.len();
            return Err(IllFormedError::MismatchedEndTag {
                expected,
                found: name.to_owned(),
            }
            .into());
        }
        Ok(Event::End(BytesEnd::wrap(name)))
    }

    /// The declaration or processing instruction `buf`, from `<?` to its `>`.
    fn instruction(&mut self, buf: &'a str) -> Result<Event<'a>> {
        let len = buf.len();
        if len < 4 {
            // `<?>`: the `?` that opens it cannot close it too.
            self.last_error = self.offset - len;
            return Err(SyntaxError::UnclosedPI.into());
        }
        let content = &buf[2..len - 2];
        let rest = content.strip_prefix("xml");
        if rest.is_some_and(|rest| rest.as_bytes().first().is_none_or(|&byte| is_blank(byte))) {
            Ok(Event::Decl(BytesDecl::from_start(BytesStart::wrap(
                content, 3,
            ))))
        } else {
            Ok(Event::PI(BytesPI::wrap(content)))
        }
    }

    /// The start tag or empty element's tag `buf`, from `<` to its `>`.
    fn start(&mut self, buf: &'a str) -> Event<'a> {
        let content = &buf[1..buf.len() - 1];
        if let Some(empty) = content.strip_suffix("/") {
            return Event::Empty(BytesStart::of(empty));
        }
        let tag = BytesStart::of(content);
        self.open_starts.push(self.open_names.len());
        self.open_names.push_str(tag.name().as_ref());
        Event::Start(tag)
    }
}
