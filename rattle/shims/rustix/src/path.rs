//! Paths as the calls here take them.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::io::{Errno, Result};

/// A path a call takes: a string, an OS string or a path, borrowed or owned.
pub trait Arg {
    /// The path's bytes, then the zero byte that ends a C string.
    ///
    /// # Errors
    ///
    /// `EINVAL` if the path itself holds a zero byte: Linux would read it as shorter.
    fn into_c_bytes(self) -> Result<Vec<u8>>;
}

/// `bytes` and the zero byte that ends them.
fn ended(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.contains(&0) {
        return Err(Errno::INVAL);
    }
    let mut path = Vec::with_capacity(bytes.len() + 1);
    path.extend_from_slice(bytes);
    path.push(0);
    Ok(path)
}

impl Arg for &str {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_bytes())
    }
}

impl Arg for &String {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_bytes())
    }
}

impl Arg for String {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_bytes())
    }
}

impl Arg for &OsStr {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_bytes())
    }
}

impl Arg for &OsString {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_os_str().as_bytes())
    }
}

impl Arg for OsString {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_os_str().as_bytes())
    }
}

impl Arg for &Path {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_os_str().as_bytes())
    }
}

impl Arg for &PathBuf {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_os_str().as_bytes())
    }
}

impl Arg for PathBuf {
    fn into_c_bytes(self) -> Result<Vec<u8>> {
        ended(self.as_os_str().as_bytes())
    }
}
