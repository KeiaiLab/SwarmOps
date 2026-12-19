//! Writing an archive, an entry after another.

use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::str;

use super::{BLOCK, EntryType, Header, other};

/// The name GNU tar gives the entry that holds the long name of the next.
const LONG_NAME: &[u8] = b"././@LongLink";

/// How many bytes of a path a header's name holds.
const NAME_LEN: usize = 100;

/// Writes an archive into `W`: the entries appended, and two blocks of zeros to end it.
pub struct Builder<W: Write> {
    /// Where the archive goes; none once [`Builder::into_inner`] has taken it.
    obj: Option<W>,
    /// Whether the two last blocks are written.
    finished: bool,
}

/// Writes `header` and `data` to `dst`, and zeros up to the next block.
fn append(dst: &mut impl Write, header: &Header, data: &mut impl Read) -> io::Result<()> {
    dst.write_all(header.as_bytes())?;
    let written = io::copy(data, dst)?;
    let block = u64::try_from(BLOCK).unwrap_or(u64::MAX);
    let padding = usize::try_from((block - written % block) % block).unwrap_or(0);
    dst.write_all(&[0; BLOCK][..padding])
}

/// The entry that says the next entry's path is `path`: its bytes and a nul byte.
fn append_long_name(dst: &mut impl Write, path: &[u8]) -> io::Result<()> {
    let mut header = Header::new_gnu();
    header.set_raw_name(LONG_NAME);
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    let size = u64::try_from(path.len()).unwrap_or(u64::MAX);
    header.set_size(size.saturating_add(1));
    header.set_entry_type(EntryType::GNULongName);
    header.set_cksum();
    append(dst, &header, &mut path.chain(&[0_u8][..]))
}

impl<W: Write> Builder<W> {
    /// A builder of an archive that goes into `obj`.
    pub const fn new(obj: W) -> Self {
        Self {
            obj: Some(obj),
            finished: false,
        }
    }

    /// Appends an entry: `header` with `path` as its name and its checksum set, then `data`.
    /// A relative path of 100 bytes or more that the name cannot hold goes into a GNU long-name
    /// entry before it, and the name holds its start. How much `data` gives is not compared
    /// with the size in `header`.
    ///
    /// # Errors
    ///
    /// A path that is empty or absolute, or has a `..` component or a nul byte, where the
    /// header's name would hold it; and what writing gives.
    pub fn append_data<P: AsRef<Path>, R: Read>(
        &mut self,
        header: &mut Header,
        path: P,
        mut data: R,
    ) -> io::Result<()> {
        let path = path.as_ref();
        let Some(dst) = self.obj.as_mut() else {
            return Err(other("the archive is taken"));
        };
        if let Err(error) = header.set_name(path, false) {
            let bytes = path.as_os_str().as_bytes();
            if bytes.len() < NAME_LEN {
                return Err(error);
            }
            // The name holds the start of the path, cut where its text is still whole.
            let start = match str::from_utf8(&bytes[..NAME_LEN]) {
                Ok(start) => start,
                Err(error) => str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
            };
            header.set_name(Path::new(start), true)?;
            append_long_name(dst, bytes)?;
        }
        header.set_cksum();
        append(dst, header, &mut data)
    }

    /// Ends the archive with two blocks of zeros, once.
    pub fn finish(&mut self) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        match self.obj.as_mut() {
            Some(dst) => dst.write_all(&[0; 2 * BLOCK]),
            None => Ok(()),
        }
    }

    /// Ends the archive, and gives back what it went into.
    pub fn into_inner(mut self) -> io::Result<W> {
        self.finish()?;
        self.obj.take().ok_or_else(|| other("the archive is taken"))
    }
}

impl<W: Write> Drop for Builder<W> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
