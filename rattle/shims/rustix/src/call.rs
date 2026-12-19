//! What every call here shares: reading Linux's answer, and naming a descriptor to it.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};

use super::io::{Errno, Result};

/// A system call's answer as the count it gives. A negative answer is minus an error's number.
pub(super) fn count(answer: isize) -> Result<usize> {
    usize::try_from(answer).map_err(|_| {
        i32::try_from(answer.unsigned_abs()).map_or(Errno::IO, Errno::from_raw_os_error)
    })
}

/// The answer of a system call that gives nothing but success.
pub(super) fn done(answer: isize) -> Result<()> {
    count(answer).map(drop)
}

/// The answer of a system call that opens a descriptor, as its owner.
pub(super) fn descriptor(answer: isize) -> Result<OwnedFd> {
    let number = i32::try_from(count(answer)?).map_err(|_| Errno::BADF)?;
    // SAFETY: Linux opened this descriptor for the call that gave `answer`, so nothing else
    // owns it, and it is not negative.
    Ok(unsafe { OwnedFd::from_raw_fd(number) })
}

/// The number Linux knows `fd` by. A negative one, as the current directory's is, wraps.
pub(super) fn number<Fd: AsFd>(fd: &Fd) -> u32 {
    fd.as_fd().as_raw_fd().cast_unsigned()
}
