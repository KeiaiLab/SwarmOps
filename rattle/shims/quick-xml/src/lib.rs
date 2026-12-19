//! A streaming XML reader: the part of the `quick-xml` crate's interface that SwarmOps calls,
//! which is reading the events of a document held in a string, the attributes of a tag and their
//! normalized values, and what a reference stands for.
//!
//! The reader is that of the crate with its default settings: an end tag has to name the element
//! it closes, an element that is empty is one event, text is given as it stands and a comment may
//! hold `--`. As there, it checks little more than that markup closes: names, attributes and the
//! place of a declaration are for the caller to judge.

pub mod errors;
pub mod escape;
pub mod events;
pub mod name;
pub mod reader;

pub use self::errors::{Error, Result};
pub use self::reader::Reader;

/// The version of XML whose rules a value is read by. The crate's declared versions are not
/// here: no caller says one, and 1.1 would have line ends of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum XmlVersion {
    /// 1.0, for a document that does not say.
    #[default]
    Implicit1_0,
}

/// Whether `byte` is one of XML's four blanks.
const fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

/// The first index at or after `from` of a byte of `bytes` that `wanted` holds for.
fn find(bytes: &[u8], from: usize, wanted: impl Fn(u8) -> bool) -> Option<usize> {
    let tail = bytes.get(from..)?;
    Some(from + tail.iter().position(|&byte| wanted(byte))?)
}
