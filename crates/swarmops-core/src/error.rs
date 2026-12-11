//! Error types shared across the core crate.

use thiserror::Error;

/// Why a hex string is not an [`crate::ObjectId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum IdError {
    /// The string did not have exactly 64 hex characters; carries the length seen.
    #[error("object id must be 64 hex characters, got {0}")]
    Length(usize),
    /// A character outside `[0-9a-fA-F]` was present.
    #[error("object id contains a non-hex character")]
    NonHex,
}

/// Why a string is not a valid [`crate::RepoPath`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PathError {
    /// The path was the empty string.
    #[error("path is empty")]
    Empty,
    /// Two slashes in a row.
    #[error("path has an empty component")]
    EmptyComponent,
    /// A `.` or `..` component.
    #[error("path has a `.` or `..` component")]
    DotComponent,
    /// The path started or ended with `/`.
    #[error("path starts or ends with `/`")]
    LeadingOrTrailingSlash,
    /// A NUL byte was present.
    #[error("path contains a NUL byte")]
    Nul,
    /// A single path component (a tree entry's name) contains `/`.
    #[error("a single path component contains `/`")]
    Slash,
}

/// Why a check key or an input digest cannot be computed ([`crate::check_key`]): what is asked
/// to be hashed is not what the recipe takes. Nothing is hashed then, and nothing panics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum KeyError {
    /// More input entries than [`crate::check_key::MAX_KEY_INPUT_ENTRIES`]; carries the count.
    #[error("{0} input entries, more than {max}", max = crate::check_key::MAX_KEY_INPUT_ENTRIES)]
    TooManyEntries(usize),
    /// A list that must be sorted bytewise by its names, none twice, is not; carries its name.
    #[error("the {0} are not sorted bytewise, each once")]
    Unsorted(&'static str),
    /// An optional field is given but empty, where the recipe leaves an absent one out; carries
    /// its name.
    #[error("the {0} are given but empty: leave them out")]
    Empty(&'static str),
    /// An environment stamp of more than 128 bytes; carries its length.
    #[error("an environment stamp of {0} bytes, more than 128")]
    StampTooLong(usize),
}
