//! Random bytes from the operating system: the part of the `getrandom` crate's interface that
//! SwarmOps calls, `fill`, read from `/dev/urandom`.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};

/// The operating system gave no random bytes.
#[derive(Debug)]
pub struct Error(io::Error);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "reading /dev/urandom: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// Fills `dest` with random bytes. On an error, `dest` may be filled in part.
pub fn fill(dest: &mut [u8]) -> Result<(), Error> {
    if dest.is_empty() {
        return Ok(());
    }
    let mut source = File::open("/dev/urandom").map_err(Error)?;
    let mut filled = 0;
    while filled < dest.len() {
        // A read may give fewer bytes than asked for, and a signal may interrupt it.
        match source.read(&mut dest[filled..]) {
            Ok(0) => return Err(Error(io::ErrorKind::UnexpectedEof.into())),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Error(error)),
        }
    }
    Ok(())
}
