//! What a reader gives: the pieces of a document in order, each with the text the document
//! writes it in.

pub mod attributes;

use std::borrow::Cow;
use std::ops::Deref;

use self::attributes::{AttrError, Attributes};
use super::escape::{EscapeError, normalize_eols, parse_number};
use super::name::QName;
use super::{Result, is_blank};

/// The length of the first word of `content`: up to its first blank.
fn name_len(content: &str) -> usize {
    super::find(content.as_bytes(), 0, is_blank).unwrap_or(content.len())
}

/// A start tag, or the tag of an empty element: what stands between `<` and `>` or `/>`.
/// As a string it is all of that, the name and the attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesStart<'a> {
    /// The tag between its brackets.
    buf: &'a str,
    /// The length of the name, which `buf` starts with.
    name_len: usize,
}

impl<'a> BytesStart<'a> {
    /// The tag `buf`, its name the first `name_len` bytes.
    pub(super) const fn wrap(buf: &'a str, name_len: usize) -> Self {
        Self { buf, name_len }
    }

    /// The tag `buf`, its name the first word.
    pub(super) fn of(buf: &'a str) -> Self {
        Self::wrap(buf, name_len(buf))
    }

    /// The element's name as written.
    pub fn name(&self) -> QName<'_> {
        QName(&self.buf[..self.name_len])
    }

    /// The tag's attributes in turn.
    pub fn attributes(&self) -> Attributes<'_> {
        Attributes::wrap(self.buf, self.name_len)
    }

    /// What follows the name, as written.
    pub fn attributes_raw(&self) -> &str {
        &self.buf[self.name_len..]
    }
}

impl Deref for BytesStart<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.buf
    }
}

/// An end tag: the name it gives, without the blanks after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesEnd<'a> {
    name: &'a str,
}

impl<'a> BytesEnd<'a> {
    /// The end tag of `name`.
    pub(super) const fn wrap(name: &'a str) -> Self {
        Self { name }
    }

    /// The name as written.
    pub fn name(&self) -> QName<'_> {
        QName(self.name)
    }
}

impl Deref for BytesEnd<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.name
    }
}

/// Text between markup, as written: no reference stands in it, as each is an event of its own.
/// Also what a comment holds, and a document type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesText<'a> {
    content: &'a str,
}

impl<'a> BytesText<'a> {
    /// The text `content`.
    pub(super) const fn wrap(content: &'a str) -> Self {
        Self { content }
    }

    /// The text as written.
    pub fn into_inner(self) -> Cow<'a, str> {
        Cow::Borrowed(self.content)
    }

    /// The text with each line end of XML 1.0, a carriage return with or without the line feed
    /// after it, as one line feed.
    pub fn xml10_content(&self) -> Cow<'a, str> {
        normalize_eols(self.content)
    }
}

impl Deref for BytesText<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.content
    }
}

/// What a CDATA section holds, between `<![CDATA[` and `]]>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesCData<'a> {
    content: &'a str,
}

impl<'a> BytesCData<'a> {
    /// The section that holds `content`.
    pub(super) const fn wrap(content: &'a str) -> Self {
        Self { content }
    }

    /// The content as written.
    pub fn into_inner(self) -> Cow<'a, str> {
        Cow::Borrowed(self.content)
    }

    /// The content with each line end of XML 1.0, a carriage return with or without the line
    /// feed after it, as one line feed.
    pub fn xml10_content(&self) -> Cow<'a, str> {
        normalize_eols(self.content)
    }
}

impl Deref for BytesCData<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.content
    }
}

/// A processing instruction: what stands between `<?` and `?>`, the target and what follows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesPI<'a> {
    content: &'a str,
    /// The length of the target, which `content` starts with.
    target_len: usize,
}

impl<'a> BytesPI<'a> {
    /// The instruction `content`, its target the first word.
    pub(super) fn wrap(content: &'a str) -> Self {
        Self {
            content,
            target_len: name_len(content),
        }
    }

    /// The target: the instruction's first word.
    pub fn target(&self) -> &str {
        &self.content[..self.target_len]
    }
}

impl Deref for BytesPI<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.content
    }
}

/// The XML declaration: what stands between `<?` and `?>`, from `xml` on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesDecl<'a> {
    /// The declaration as a tag named `xml`.
    content: BytesStart<'a>,
}

impl<'a> BytesDecl<'a> {
    /// The declaration that the tag `start` holds.
    pub const fn from_start(start: BytesStart<'a>) -> Self {
        Self { content: start }
    }

    /// The encoding the declaration names, as written: the value of the first `encoding` it
    /// has. None without one; refused when what stands before it does not read as attributes.
    pub fn encoding(&self) -> Option<std::result::Result<Cow<'_, str>, AttrError>> {
        for attribute in self.content.attributes().with_checks(false) {
            match attribute {
                Ok(attribute) if attribute.key.as_ref() == "encoding" => {
                    return Some(Ok(attribute.value));
                }
                Ok(_) => {}
                Err(e) => return Some(Err(e)),
            }
        }
        None
    }
}

impl Deref for BytesDecl<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        &self.content
    }
}

/// A reference: what stands between `&` and `;`, the name of an entity or `#` and the number
/// of a character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytesRef<'a> {
    content: &'a str,
}

impl<'a> BytesRef<'a> {
    /// The reference to `content`.
    pub(super) const fn wrap(content: &'a str) -> Self {
        Self { content }
    }

    /// The reference as written.
    pub fn into_inner(self) -> Cow<'a, str> {
        Cow::Borrowed(self.content)
    }

    /// Whether it is a character reference: it starts with `#`.
    pub fn is_char_ref(&self) -> bool {
        self.content.as_bytes().first() == Some(&b'#')
    }

    /// The character a character reference names: decimal after `#`, hex after `#x`. None for
    /// a reference to an entity; refused for what is no number, has a sign, is zero or is the
    /// number of no character. Whether XML allows the character is not checked.
    pub fn resolve_char_ref(&self) -> Result<Option<char>> {
        let Some(number) = self.content.strip_prefix("#") else {
            return Ok(None);
        };
        let character = parse_number(number).map_err(EscapeError::InvalidCharRef)?;
        Ok(Some(character))
    }
}

impl Deref for BytesRef<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.content
    }
}

/// A piece of a document.
///
/// A caller may match every variant with no arm for others, as callers of the crate do: the
/// variants are those of the crate, and one more would be one more thing a reader can give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A start tag, `<tag attr="value">`.
    Start(BytesStart<'a>),
    /// An end tag, `</tag>`.
    End(BytesEnd<'a>),
    /// The tag of an empty element, `<tag attr="value"/>`.
    Empty(BytesStart<'a>),
    /// Text, up to the next markup or reference.
    Text(BytesText<'a>),
    /// A CDATA section, `<![CDATA[...]]>`.
    CData(BytesCData<'a>),
    /// A comment, `<!-- ... -->`.
    Comment(BytesText<'a>),
    /// The XML declaration, `<?xml ...?>`.
    Decl(BytesDecl<'a>),
    /// A processing instruction, `<?...?>`.
    PI(BytesPI<'a>),
    /// A document type, `<!DOCTYPE ...>`: what follows the keyword.
    DocType(BytesText<'a>),
    /// A reference in text, `&name;` or `&#number;`.
    GeneralRef(BytesRef<'a>),
    /// The end of the document.
    Eof,
}
