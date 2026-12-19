//! What a document, a tag or a value is refused for.

use std::fmt;

use super::escape::EscapeError;
use super::events::attributes::AttrError;

/// Markup that the document ends inside of, or that no reader could take for markup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SyntaxError {
    /// `<!` begins neither a comment, a CDATA section nor a document type.
    InvalidBangMarkup,
    /// A processing instruction has no `?>`.
    UnclosedPI,
    /// The XML declaration has no `?>`.
    UnclosedXmlDecl,
    /// A comment has no `-->`.
    UnclosedComment,
    /// A document type has no `>`.
    UnclosedDoctype,
    /// A CDATA section has no `]]>`.
    UnclosedCData,
    /// A tag has no `>`.
    UnclosedTag,
    /// A tag ends inside a value that began with `'`.
    UnclosedSingleQuotedAttributeValue,
    /// A tag ends inside a value that began with `"`.
    UnclosedDoubleQuotedAttributeValue,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidBangMarkup => "unknown or missed symbol in markup",
            Self::UnclosedPI => {
                "processing instruction not closed: `?>` not found before end of input"
            }
            Self::UnclosedXmlDecl => {
                "XML declaration not closed: `?>` not found before end of input"
            }
            Self::UnclosedComment => "comment not closed: `-->` not found before end of input",
            Self::UnclosedDoctype => "DOCTYPE not closed: `>` not found before end of input",
            Self::UnclosedCData => "CDATA not closed: `]]>` not found before end of input",
            Self::UnclosedTag => "tag not closed: `>` not found before end of input",
            Self::UnclosedSingleQuotedAttributeValue => {
                "attribute value not closed: `'` not found before end of input"
            }
            Self::UnclosedDoubleQuotedAttributeValue => {
                "attribute value not closed: `\"` not found before end of input"
            }
        })
    }
}

impl std::error::Error for SyntaxError {}

/// Markup that closes and still is not well-formed. The reader goes on after one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IllFormedError {
    /// A document type names no type.
    MissingDoctypeName,
    /// An end tag where no element is open: its name.
    UnmatchedEndTag(String),
    /// An end tag that names another element than the open one.
    #[non_exhaustive]
    MismatchedEndTag {
        /// The name of the open element.
        expected: String,
        /// The name in the end tag.
        found: String,
    },
    /// A `&` with no `;` before the next `&`, the next markup or the end.
    UnclosedReference,
}

impl fmt::Display for IllFormedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingDoctypeName => {
                f.write_str("`<!DOCTYPE>` declaration does not contain a name of a document type")
            }
            Self::UnmatchedEndTag(tag) => {
                write!(f, "close tag `</{tag}>` does not match any open tag")
            }
            Self::MismatchedEndTag { expected, found } => {
                write!(f, "expected `</{expected}>`, but `</{found}>` was found")
            }
            Self::UnclosedReference => f.write_str(
                "entity or character reference not closed: `;` not found before end of input",
            ),
        }
    }
}

impl std::error::Error for IllFormedError {}

/// Any refusal of this crate.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// The document ends inside markup: reading stops.
    Syntax(SyntaxError),
    /// Markup that is not well-formed: reading can go on.
    IllFormed(IllFormedError),
    /// An attribute that does not read.
    InvalidAttr(AttrError),
    /// A reference that stands for nothing.
    Escape(EscapeError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(e) => write!(f, "syntax error: {e}"),
            Self::IllFormed(e) => write!(f, "ill-formed document: {e}"),
            Self::InvalidAttr(e) => write!(f, "error while parsing attribute: {e}"),
            Self::Escape(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<SyntaxError> for Error {
    fn from(error: SyntaxError) -> Self {
        Self::Syntax(error)
    }
}

impl From<IllFormedError> for Error {
    fn from(error: IllFormedError) -> Self {
        Self::IllFormed(error)
    }
}

impl From<AttrError> for Error {
    fn from(error: AttrError) -> Self {
        Self::InvalidAttr(error)
    }
}

impl From<EscapeError> for Error {
    fn from(error: EscapeError) -> Self {
        Self::Escape(error)
    }
}

/// What a call of this crate gives.
pub type Result<T> = std::result::Result<T, Error>;
