//! Error types shared across the core crate.

use std::fmt;

/// Why a hex string is not an [`crate::ObjectId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdError {
    /// The string did not have exactly 64 hex characters; carries the length seen.
    Length(usize),
    /// A character outside `[0-9a-fA-F]` was present.
    NonHex,
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(field0) => write!(f, "object id must be 64 hex characters, got {field0}"),
            Self::NonHex => f.write_str("object id contains a non-hex character"),
        }
    }
}

impl std::error::Error for IdError {}

/// Why a string is not a valid [`crate::RepoPath`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// The path was the empty string.
    Empty,
    /// Two slashes in a row.
    EmptyComponent,
    /// A `.` or `..` component.
    DotComponent,
    /// The path started or ended with `/`.
    LeadingOrTrailingSlash,
    /// A NUL byte was present.
    Nul,
    /// A single path component (a tree entry's name) contains `/`.
    Slash,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("path is empty"),
            Self::EmptyComponent => f.write_str("path has an empty component"),
            Self::DotComponent => f.write_str("path has a `.` or `..` component"),
            Self::LeadingOrTrailingSlash => f.write_str("path starts or ends with `/`"),
            Self::Nul => f.write_str("path contains a NUL byte"),
            Self::Slash => f.write_str("a single path component contains `/`"),
        }
    }
}

impl std::error::Error for PathError {}
