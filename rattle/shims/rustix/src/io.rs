//! Errors of the system, and a call on any descriptor.

use std::fmt;
use std::os::fd::{AsFd, OwnedFd};
use std::os::linux;

use super::call::{descriptor, number};

/// What a call here returns: its value, or the error Linux gave.
pub type Result<T> = std::result::Result<T, Errno>;

/// An error number of Linux, such as `ENOENT`. The constants are x86-64 Linux's.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Errno(i32);

impl Errno {
    /// `EPERM`: the operation is not permitted.
    pub const PERM: Self = Self(1);
    /// `ENOENT`: no such file or directory.
    pub const NOENT: Self = Self(2);
    /// `ESRCH`: no such process.
    pub const SRCH: Self = Self(3);
    /// `EIO`: an input or output error.
    pub const IO: Self = Self(5);
    /// `EBADF`: not an open descriptor.
    pub const BADF: Self = Self(9);
    /// `ECHILD`: no child process to wait for.
    pub const CHILD: Self = Self(10);
    /// `EACCES`: permission denied.
    pub const ACCESS: Self = Self(13);
    /// `EEXIST`: the file exists.
    pub const EXIST: Self = Self(17);
    /// `ENOTDIR`: not a directory.
    pub const NOTDIR: Self = Self(20);
    /// `EINVAL`: an invalid argument.
    pub const INVAL: Self = Self(22);
    /// `EMLINK`: too many links.
    pub const MLINK: Self = Self(31);
    /// `ENOTEMPTY`: the directory is not empty.
    pub const NOTEMPTY: Self = Self(39);
    /// `ELOOP`: too many symbolic links, or a link where `O_NOFOLLOW` allows none.
    pub const LOOP: Self = Self(40);
    /// `ENOTSUP`: the operation is not supported.
    pub const NOTSUP: Self = Self(95);

    /// The error's number, as `errno` holds it.
    #[must_use]
    pub const fn raw_os_error(self) -> i32 {
        self.0
    }

    /// The error whose number is `raw`.
    #[must_use]
    pub const fn from_raw_os_error(raw: i32) -> Self {
        Self(raw)
    }

    /// The kind of error the standard library gives this number.
    #[must_use]
    pub fn kind(self) -> std::io::ErrorKind {
        std::io::Error::from(self).kind()
    }
}

impl fmt::Display for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&std::io::Error::from(*self), f)
    }
}

impl fmt::Debug for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&std::io::Error::from(*self), f)
    }
}

impl std::error::Error for Errno {}

impl From<Errno> for std::io::Error {
    fn from(error: Errno) -> Self {
        Self::from_raw_os_error(error.raw_os_error())
    }
}

/// A second descriptor of the open file `fd` names (`dup`). It shares the file's position and
/// flags, and a process this one starts inherits it: it is not close-on-exec.
///
/// # Errors
///
/// The error Linux gave, `EMFILE` when the process has no descriptor left.
pub fn dup<Fd: AsFd>(fd: Fd) -> Result<OwnedFd> {
    descriptor(linux::dup(number(&fd)))
}
