//! The expander's error: what went wrong and where.

use std::fmt;

/// A failure to expand a source: a message, with the file and line when they are known.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Error {
    /// The file the error is in, when the caller has named one.
    file: Option<String>,
    /// The 1-based line, when the error has a place in the source.
    line: Option<usize>,
    /// What is wrong.
    message: String,
}

impl Error {
    /// An error at byte offset `offset` of `src`.
    pub(crate) fn at(src: &str, offset: usize, message: impl Into<String>) -> Self {
        let upto = src.get(..offset.min(src.len())).unwrap_or(src);
        Self {
            file: None,
            line: Some(upto.bytes().filter(|byte| *byte == b'\n').count() + 1),
            message: message.into(),
        }
    }

    /// The same error, naming `file` unless it names one already.
    #[must_use]
    pub fn in_file(mut self, file: &str) -> Self {
        if self.file.is_none() {
            self.file = Some(file.to_owned());
        }
        self
    }

    /// The 1-based line the error is on, when it has one.
    pub fn line(&self) -> Option<usize> {
        self.line
    }

    /// What is wrong, without the place.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => write!(f, "{file}:{line}: {}", self.message),
            (Some(file), None) => write!(f, "{file}: {}", self.message),
            (None, Some(line)) => write!(f, "line {line}: {}", self.message),
            (None, None) => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Error {}
