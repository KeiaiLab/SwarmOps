//! References and line ends: what `&name;` and `&#number;` stand for, and the forms a value
//! and a text are given in.

use std::borrow::Cow;
use std::fmt;
use std::num::ParseIntError;
use std::ops::Range;

/// Why the number of a character reference names no character.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ParseCharRefError {
    /// The number has a sign.
    UnexpectedSign,
    /// It is no number, or one too large.
    InvalidNumber(ParseIntError),
    /// No character has this number.
    InvalidCodepoint(u32),
    /// The character of this number may not stand in XML: zero.
    IllegalCharacter(u32),
}

impl fmt::Display for ParseCharRefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedSign => f.write_str("unexpected number sign"),
            Self::InvalidNumber(e) => e.fmt(f),
            Self::InvalidCodepoint(n) => write!(f, "`{n}` is not a valid codepoint"),
            Self::IllegalCharacter(n) => write!(f, "0x{n:x} character is not permitted in XML"),
        }
    }
}

impl std::error::Error for ParseCharRefError {}

/// Why a value's references do not read. The ranges are of bytes of the value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EscapeError {
    /// A reference to an entity that is not one of XML's five: where its name is, and the name.
    UnrecognizedEntity(Range<usize>, String),
    /// A `&` with no `;` after it: from the `&` to the value's end.
    UnterminatedEntity(Range<usize>),
    /// A character reference that names no character.
    InvalidCharRef(ParseCharRefError),
}

impl fmt::Display for EscapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnrecognizedEntity(range, name) => {
                write!(f, "at {range:?}: unrecognized entity `{name}`")
            }
            Self::UnterminatedEntity(range) => write!(
                f,
                "Error while escaping character at range {range:?}: Cannot find ';' after '&'"
            ),
            Self::InvalidCharRef(e) => write!(f, "invalid character reference: {e}"),
        }
    }
}

impl std::error::Error for EscapeError {}

/// What the predefined entity `name` stands for; none for any other name.
pub const fn resolve_xml_entity(name: &str) -> Option<&'static str> {
    match name.as_bytes() {
        b"lt" => Some("<"),
        b"gt" => Some(">"),
        b"amp" => Some("&"),
        b"apos" => Some("'"),
        b"quot" => Some("\""),
        _ => None,
    }
}

/// The character that `number`, the text between `&#` and `;`, names: decimal digits, or `x`
/// and hex digits.
pub(super) fn parse_number(number: &str) -> std::result::Result<char, ParseCharRefError> {
    let (digits, radix) = match number.strip_prefix("x") {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    if matches!(digits.as_bytes().first(), Some(b'+' | b'-')) {
        return Err(ParseCharRefError::UnexpectedSign);
    }
    let code = u32::from_str_radix(digits, radix).map_err(ParseCharRefError::InvalidNumber)?;
    if code == 0 {
        return Err(ParseCharRefError::IllegalCharacter(code));
    }
    char::from_u32(code).ok_or(ParseCharRefError::InvalidCodepoint(code))
}

/// `text` with each line end of XML 1.0, a carriage return with or without the line feed after
/// it, as one line feed.
pub(super) fn normalize_eols(text: &str) -> Cow<'_, str> {
    if !text.as_bytes().contains(&b'\r') {
        return Cow::Borrowed(text);
    }
    let mut normalized = String::with_capacity(text.len());
    let mut after_return = false;
    for c in text.chars() {
        match c {
            '\r' => normalized.push('\n'),
            '\n' if after_return => {}
            other => normalized.push(other),
        }
        after_return = c == '\r';
    }
    Cow::Owned(normalized)
}

/// The attribute value `value` normalized as XML 1.0 has it: each tab and line end a space, each
/// character reference its character, each reference to one of the five predefined entities what
/// it stands for.
pub(super) fn normalize_attribute_value(
    value: &str,
) -> std::result::Result<Cow<'_, str>, EscapeError> {
    let bytes = value.as_bytes();
    let special = |byte| matches!(byte, b'\t' | b'\r' | b'\n' | b'&');
    let Some(first) = super::find(bytes, 0, special) else {
        return Ok(Cow::Borrowed(value));
    };
    let mut normalized = String::with_capacity(value.len());
    let mut copied = 0;
    let mut next = Some(first);
    while let Some(at) = next {
        normalized.push_str(&value[copied..at]);
        copied = match bytes[at] {
            b'&' => {
                let Some(end) = super::find(bytes, at + 1, |byte| byte == b';') else {
                    return Err(EscapeError::UnterminatedEntity(at..value.len()));
                };
                let name = &value[at + 1..end];
                if let Some(number) = name.strip_prefix("#") {
                    normalized.push(parse_number(number).map_err(EscapeError::InvalidCharRef)?);
                } else if let Some(text) = resolve_xml_entity(name) {
                    normalized.push_str(text);
                } else {
                    return Err(EscapeError::UnrecognizedEntity(
                        at + 1..end,
                        name.to_owned(),
                    ));
                }
                end + 1
            }
            b'\r' if bytes.get(at + 1) == Some(&b'\n') => {
                normalized.push(' ');
                at + 2
            }
            _ => {
                normalized.push(' ');
                at + 1
            }
        };
        next = super::find(bytes, copied, special);
    }
    normalized.push_str(&value[copied..]);
    Ok(Cow::Owned(normalized))
}
