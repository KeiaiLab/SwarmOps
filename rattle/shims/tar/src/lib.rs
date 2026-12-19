//! Tar archives, written and read: the part of the `tar` crate's interface that SwarmOps
//! calls, for Unix, under the same paths and names. A [`Builder`] writes GNU headers, and a
//! path that does not fit the header's name goes before it in a GNU long-name entry, byte for
//! byte as the crate writes them. An [`Archive`] reads GNU, ustar and old headers, long names
//! and the pax records for a path, a size, a user and a group, and unpacks directories and
//! regular files; it refuses links and sparse files, which the crate unpacks.

use std::io;

mod archive;
mod builder;
mod header;

pub use self::archive::{Archive, Entries, Entry};
pub use self::builder::Builder;
pub use self::header::Header;

/// The size of a header, and the unit an entry's data is padded to.
const BLOCK: usize = 512;

/// An error of this crate's own, which has no kind of its own.
fn other(text: &str) -> io::Error {
    io::Error::other(text.to_owned())
}

/// What an entry is, as the byte of its header says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum EntryType {
    /// A regular file.
    Regular,
    /// A hard link.
    Link,
    /// A symbolic link.
    Symlink,
    /// A character device.
    Char,
    /// A block device.
    Block,
    /// A directory.
    Directory,
    /// A named pipe.
    Fifo,
    /// A contiguous file.
    Continuous,
    /// The long name of the entry after it, as GNU tar writes it.
    GNULongName,
    /// The long link name of the entry after it, as GNU tar writes it.
    GNULongLink,
    /// A sparse file, as GNU tar writes it.
    GNUSparse,
    /// Pax records for every entry after it.
    XGlobalHeader,
    /// Pax records for the entry after it.
    XHeader,
    /// A byte that names none of the above.
    Unknown(u8),
}

impl EntryType {
    /// The type that `byte` names in a header.
    #[must_use]
    pub const fn new(byte: u8) -> Self {
        match byte {
            0 | b'0' => Self::Regular,
            b'1' => Self::Link,
            b'2' => Self::Symlink,
            b'3' => Self::Char,
            b'4' => Self::Block,
            b'5' => Self::Directory,
            b'6' => Self::Fifo,
            b'7' => Self::Continuous,
            b'x' => Self::XHeader,
            b'g' => Self::XGlobalHeader,
            b'L' => Self::GNULongName,
            b'K' => Self::GNULongLink,
            b'S' => Self::GNUSparse,
            byte => Self::Unknown(byte),
        }
    }

    /// The byte that names this type in a header.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Regular => b'0',
            Self::Link => b'1',
            Self::Symlink => b'2',
            Self::Char => b'3',
            Self::Block => b'4',
            Self::Directory => b'5',
            Self::Fifo => b'6',
            Self::Continuous => b'7',
            Self::XHeader => b'x',
            Self::XGlobalHeader => b'g',
            Self::GNULongName => b'L',
            Self::GNULongLink => b'K',
            Self::GNUSparse => b'S',
            Self::Unknown(byte) => byte,
        }
    }
}
