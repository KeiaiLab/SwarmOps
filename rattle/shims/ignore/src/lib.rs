//! The part of the `ignore` crate that SwarmOps calls: a walk of a directory tree that leaves out
//! what the tree's ignore files name, and a matcher of gitignore lines.
//!
//! It walks as the crate does with the settings SwarmOps gives it, and with those alone: no
//! hidden-file filter, no `.ignore` files, no rules from above the root, no `.git/info/exclude`,
//! no global excludes, no link followed. A walker built with one of those on panics rather than
//! walk another way. `.gitignore` files, when asked for, apply with or without a repository
//! (`require_git(false)`); files of other names can be read beside them, and win over them.
//!
//! A pattern is read as the crate reads it, which is close to git and not git: `{a,b}` is an
//! alternation, a class matches one byte, and a `[` that nothing closes is a literal.

pub mod gitignore;
mod glob;
mod walk;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

pub use walk::{DirEntry, Walk, WalkBuilder, WalkParallel, WalkState};

/// What went wrong in a walk or in reading patterns. The variants and their text are the
/// crate's; those the shim never makes are left out.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Several errors of one ignore file, or of the ignore files above a root.
    Partial(Vec<Error>),
    /// An error at a line of an ignore file.
    WithLineNumber {
        /// The line, counted from 1.
        line: u64,
        /// The error.
        err: Box<Error>,
    },
    /// An error at a path.
    WithPath {
        /// The path.
        path: PathBuf,
        /// The error.
        err: Box<Error>,
    },
    /// An error at a depth of the walk, the root being at 0.
    WithDepth {
        /// The depth.
        depth: usize,
        /// The error.
        err: Box<Error>,
    },
    /// The host refused a read.
    Io(io::Error),
    /// A line that is no pattern, or patterns too large to compile.
    Glob {
        /// The line as written, when the error is one line's.
        glob: Option<String>,
        /// What is wrong with it.
        err: String,
    },
}

impl Error {
    /// The host's error below the wrappings, when this is one such error.
    #[must_use]
    pub fn io_error(&self) -> Option<&io::Error> {
        match self {
            Self::Partial(errors) => match errors.as_slice() {
                [only] => only.io_error(),
                _ => None,
            },
            Self::WithLineNumber { err, .. }
            | Self::WithPath { err, .. }
            | Self::WithDepth { err, .. } => err.io_error(),
            Self::Io(error) => Some(error),
            Self::Glob { .. } => None,
        }
    }

    /// This error, at `path`.
    fn with_path(self, path: &Path) -> Self {
        Self::WithPath {
            path: path.to_path_buf(),
            err: Box::new(self),
        }
    }

    /// This error, at `depth`.
    fn with_depth(self, depth: usize) -> Self {
        Self::WithDepth {
            depth,
            err: Box::new(self),
        }
    }

    /// This error, at line `line` of the file `path`.
    fn tagged(self, path: &Path, line: u64) -> Self {
        let at_line = Self::WithLineNumber {
            line,
            err: Box::new(self),
        };
        if path.as_os_str().is_empty() {
            return at_line;
        }
        at_line.with_path(path)
    }

    /// One error for `errors`: none, the only one, or all of them.
    fn fold(mut errors: Vec<Self>) -> Option<Self> {
        if errors.len() > 1 {
            return Some(Self::Partial(errors));
        }
        errors.pop()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Partial(errors) => {
                let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
                f.write_str(&lines.join("\n"))
            }
            Self::WithLineNumber { line, err } => write!(f, "line {line}: {err}"),
            Self::WithPath { path, err } => write!(f, "{}: {err}", path.display()),
            Self::WithDepth { err, .. } => err.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Glob { glob: None, err } => f.write_str(err),
            Self::Glob {
                glob: Some(glob),
                err,
            } => write!(f, "error parsing glob '{glob}': {err}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// What a set of patterns says of a path.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Match<T> {
    /// No pattern matches it.
    None,
    /// The last pattern that matches it ignores it.
    Ignore(T),
    /// The last pattern that matches it is a `!` pattern.
    Whitelist(T),
}

impl<T> Match<T> {
    /// Whether no pattern matches.
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Whether the path is ignored.
    pub fn is_ignore(&self) -> bool {
        matches!(self, Self::Ignore(_))
    }

    /// Whether a `!` pattern keeps the path.
    pub fn is_whitelist(&self) -> bool {
        matches!(self, Self::Whitelist(_))
    }

    /// The pattern that decided, if one did.
    pub fn inner(&self) -> Option<&T> {
        match self {
            Self::None => None,
            Self::Ignore(inner) | Self::Whitelist(inner) => Some(inner),
        }
    }
}
