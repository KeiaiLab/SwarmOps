//! Shared decoding error, and the codec's reads on the bounds-checked cursor.

use std::fmt;

use super::varint;
use crate::bytes;
use crate::error::PathError;

/// Why bytes are not a canonical object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CodecError {
    /// The four magic bytes did not match the object kind.
    Magic,
    /// A layout version this build does not know.
    Version(u8),
    /// The buffer ended before the layout did.
    Truncated,
    /// A varint longer than 10 bytes, past `u64::MAX`, or not minimal.
    Overlong,
    /// An entry kind byte outside 0..=3, or `Dir` where a leaf is required.
    BadKind(u8),
    /// A delta op byte outside 0..=1.
    BadOp(u8),
    /// A flag byte outside 0..=1.
    BadFlag(u8),
    /// Entries or delta paths are not in ascending byte order.
    Unsorted,
    /// Two entries or delta paths are equal.
    Duplicate,
    /// A name or path failed [`crate::RepoPath`] validation.
    BadPath(PathError),
    /// A name, path, or metadata key is not UTF-8.
    Utf8,
    /// Metadata keys are not strictly ascending.
    UnsortedMetadata,
    /// `Tree::new` was given no entries; only the root may be empty.
    EmptyNonRootTree,
    /// Bytes remained after the layout ended.
    TrailingBytes,
    /// `negative_zero` was set with a non-zero `offset_secs`.
    BadSignature,
    /// A `Delete` entry carries `renamed_from`, or `renamed_from` equals the entry's own path.
    BadRename,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Magic => f.write_str("bad magic"),
            Self::Version(field0) => write!(f, "unsupported layout version {field0}"),
            Self::Truncated => f.write_str("truncated input"),
            Self::Overlong => f.write_str("overlong or non-minimal varint"),
            Self::BadKind(field0) => write!(f, "bad entry kind {field0}"),
            Self::BadOp(field0) => write!(f, "bad delta op {field0}"),
            Self::BadFlag(field0) => write!(f, "bad flag byte {field0}"),
            Self::Unsorted => f.write_str("entries are not sorted"),
            Self::Duplicate => f.write_str("duplicate entry"),
            Self::BadPath(field0) => write!(f, "invalid path: {field0}"),
            Self::Utf8 => f.write_str("invalid UTF-8"),
            Self::UnsortedMetadata => f.write_str("metadata keys are not sorted and unique"),
            Self::EmptyNonRootTree => f.write_str("a non-root tree cannot be empty"),
            Self::TrailingBytes => f.write_str("trailing bytes after object"),
            Self::BadSignature => {
                f.write_str("signature has the -0000 flag with a non-zero offset")
            }
            Self::BadRename => {
                f.write_str("delete cannot carry renamed_from, and renamed_from cannot equal path")
            }
        }
    }
}

impl std::error::Error for CodecError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BadPath(source) => Some(source),
            _ => None,
        }
    }
}

impl From<PathError> for CodecError {
    fn from(source: PathError) -> Self {
        Self::BadPath(source)
    }
}

/// The cursor the codec decodes with: a read past the end is [`CodecError::Truncated`].
pub(crate) type Reader<'a> = bytes::Reader<'a, CodecError>;

/// A cursor at the start of `buf`.
pub(crate) fn reader(buf: &[u8]) -> Reader<'_> {
    Reader::new(buf, |_| CodecError::Truncated)
}

impl<'a> Reader<'a> {
    pub(crate) fn magic(&mut self, want: [u8; 4], version: u8) -> Result<(), CodecError> {
        if self.bytes(4)? != want {
            return Err(CodecError::Magic);
        }
        let v = self.u8()?;
        if v != version {
            return Err(CodecError::Version(v));
        }
        Ok(())
    }

    pub(crate) fn varint(&mut self) -> Result<u64, CodecError> {
        let mut len = 0;
        let value = varint::read(self.rest(), &mut len)?;
        self.bytes(len)?;
        Ok(value)
    }

    /// A varint count that must fit in `usize` and be no larger than the bytes left.
    pub(crate) fn count(&mut self) -> Result<usize, CodecError> {
        let n = usize::try_from(self.varint()?).map_err(|_| CodecError::Truncated)?;
        if n > self.rest().len() {
            return Err(CodecError::Truncated);
        }
        Ok(n)
    }

    pub(crate) fn len_prefixed(&mut self) -> Result<&'a [u8], CodecError> {
        let n = self.count()?;
        self.bytes(n)
    }

    pub(crate) fn utf8(&mut self) -> Result<String, CodecError> {
        let s = self.len_prefixed()?;
        String::from_utf8(s.to_vec()).map_err(|_| CodecError::Utf8)
    }

    pub(crate) fn flag(&mut self) -> Result<bool, CodecError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(CodecError::BadFlag(b)),
        }
    }

    pub(crate) fn finish(self) -> Result<(), CodecError> {
        if self.rest().is_empty() {
            Ok(())
        } else {
            Err(CodecError::TrailingBytes)
        }
    }
}

/// Appends `varint(len) ++ bytes`.
pub(crate) fn put_len_prefixed(out: &mut Vec<u8>, bytes: &[u8]) {
    varint::write(out, bytes::to_u64(bytes.len()));
    out.extend_from_slice(bytes);
}

/// Appends `varint(n)`.
pub(crate) fn put_count(out: &mut Vec<u8>, n: usize) {
    varint::write(out, bytes::to_u64(n));
}

/// Checks that `items` is strictly ascending by the bytes `key` gives of each.
pub(crate) fn check_strictly_sorted<T>(
    items: &[T],
    key: impl Fn(&T) -> &[u8],
) -> Result<(), CodecError> {
    for pair in items.windows(2) {
        match key(&pair[0]).cmp(key(&pair[1])) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => return Err(CodecError::Duplicate),
            std::cmp::Ordering::Greater => return Err(CodecError::Unsorted),
        }
    }
    Ok(())
}
