//! What a child's standard streams are.

use std::fmt;
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;

use super::child::{ChildStderr, ChildStdin, ChildStdout};

/// What one of a child's standard streams is.
pub struct Stdio(pub(super) Source);

/// The kinds of [`Stdio`].
pub(super) enum Source {
    /// This process's own stream.
    Inherit,
    /// `/dev/null`.
    Null,
    /// A new pipe, whose other end the [`Child`](super::Child) holds.
    Piped,
    /// This descriptor.
    Descriptor(OwnedFd),
}

impl Stdio {
    /// A new pipe between this process and the child.
    #[must_use]
    pub fn piped() -> Self {
        Self(Source::Piped)
    }

    /// The child shares this process's stream.
    #[must_use]
    pub fn inherit() -> Self {
        Self(Source::Inherit)
    }

    /// The stream is `/dev/null`: nothing to read, and what is written is dropped.
    #[must_use]
    pub fn null() -> Self {
        Self(Source::Null)
    }
}

impl fmt::Debug for Stdio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            Source::Inherit => "Stdio(Inherit)",
            Source::Null => "Stdio(Null)",
            Source::Piped => "Stdio(Piped)",
            Source::Descriptor(_) => "Stdio(Descriptor)",
        })
    }
}

impl From<OwnedFd> for Stdio {
    fn from(descriptor: OwnedFd) -> Self {
        Self(Source::Descriptor(descriptor))
    }
}

impl From<File> for Stdio {
    fn from(file: File) -> Self {
        Self(Source::Descriptor(file.into()))
    }
}

impl From<io::PipeReader> for Stdio {
    fn from(pipe: io::PipeReader) -> Self {
        Self(Source::Descriptor(pipe.into()))
    }
}

impl From<io::PipeWriter> for Stdio {
    fn from(pipe: io::PipeWriter) -> Self {
        Self(Source::Descriptor(pipe.into()))
    }
}

impl From<ChildStdin> for Stdio {
    fn from(pipe: ChildStdin) -> Self {
        Self(Source::Descriptor(pipe.into()))
    }
}

impl From<ChildStdout> for Stdio {
    fn from(pipe: ChildStdout) -> Self {
        Self(Source::Descriptor(pipe.into()))
    }
}

impl From<ChildStderr> for Stdio {
    fn from(pipe: ChildStderr) -> Self {
        Self(Source::Descriptor(pipe.into()))
    }
}
