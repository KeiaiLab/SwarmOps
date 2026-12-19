//! Reading an archive: its entries in order, and their files and directories unpacked.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::fs::{self, File, FileTimes, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{error, fmt, str};

use super::header::path_of;
use super::{BLOCK, EntryType, Header, other};

/// [`BLOCK`] as a position in an archive.
const BLOCK_U64: u64 = 512;

/// An error with what was being done when it happened, which is what is shown of it.
#[derive(Debug)]
struct TarError {
    /// What was being done.
    desc: String,
    /// What went wrong.
    io: io::Error,
}

impl fmt::Display for TarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.desc)
    }
}

impl error::Error for TarError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        Some(&self.io)
    }
}

/// `error`, of the same kind, under the text `desc`.
fn context(desc: String, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), TarError { desc, io: error })
}

/// `error`, of the same kind, with `more` after its text.
fn with_text(error: &io::Error, more: fmt::Arguments<'_>) -> io::Error {
    io::Error::new(error.kind(), format!("{error} {more}"))
}

/// An archive, read from `R`.
pub struct Archive<R: Read> {
    /// Where the archive is read from.
    obj: RefCell<R>,
    /// How many bytes have been read.
    pos: Cell<u64>,
    /// Whether an unpacked file gets the time its entry holds.
    preserve_mtime: bool,
}

/// The entries of an archive, in its order.
pub struct Entries<'a, R: Read> {
    /// The archive.
    archive: &'a Archive<R>,
    /// Where the next header is.
    next: u64,
    /// Whether the archive has ended, or an entry could not be read.
    done: bool,
}

/// One entry of an archive: its header, and its data to read.
pub struct Entry<'a, R: Read> {
    /// The archive.
    archive: &'a Archive<R>,
    /// The entry's header.
    header: Header,
    /// How many bytes of data the entry has.
    size: u64,
    /// How many of them are still to read.
    left: u64,
    /// The data of a long-name entry before this one.
    long_name: Option<Vec<u8>>,
    /// The data of a pax entry before this one.
    pax: Option<Vec<u8>>,
}

/// The records of a pax entry's data, as a key and a value each; a record that is not
/// `LENGTH KEY=VALUE` and a newline, with its own length, is none. An empty line ends them.
fn pax_records(data: &[u8]) -> impl Iterator<Item = Option<(&[u8], &[u8])>> {
    data.split(|byte| *byte == b'\n')
        .take_while(|line| !line.is_empty())
        .map(|line| {
            let space = line.iter().position(|byte| *byte == b' ')?;
            let length: usize = str::from_utf8(&line[..space]).ok()?.parse().ok()?;
            if line.len() + 1 != length {
                return None;
            }
            let record = &line[space + 1..];
            let equals = record.iter().position(|byte| *byte == b'=')?;
            Some((&record[..equals], &record[equals + 1..]))
        })
}

/// The number that the first record of `data` with the key `key` holds; none if a record
/// before it is malformed, or if it is no number.
fn pax_number(data: &[u8], key: &str) -> Option<u64> {
    for record in pax_records(data) {
        let (name, value) = record?;
        if name == key.as_bytes() {
            return str::from_utf8(value).ok()?.parse().ok();
        }
    }
    None
}

impl<R: Read> Archive<R> {
    /// An archive that is read from `obj`.
    pub const fn new(obj: R) -> Self {
        Self {
            obj: RefCell::new(obj),
            pos: Cell::new(0),
            preserve_mtime: true,
        }
    }

    /// Whether [`Archive::unpack`] gives a file the modification time its entry holds, which
    /// it does unless told otherwise. A directory never gets one.
    pub fn set_preserve_mtime(&mut self, preserve: bool) {
        self.preserve_mtime = preserve;
    }

    /// The archive's entries. A long name, and the pax records for a path, a size, a user and
    /// a group, are folded into the entry they describe.
    ///
    /// # Errors
    ///
    /// When the archive has been read from already.
    pub fn entries(&mut self) -> io::Result<Entries<'_, R>> {
        if self.pos.get() != 0 {
            return Err(other("cannot call entries unless archive is at position 0"));
        }
        Ok(Entries {
            archive: self,
            next: 0,
            done: false,
        })
    }

    /// Unpacks every entry below `dst`, which is made if it is missing: the files first, in
    /// the archive's order, then the directories, the deepest first. A file replaces what its
    /// path names. Each gets the permission bits of its entry, and neither its owner nor its
    /// group. An entry whose path has a `..` component is left out, and a leading `/` or `.`
    /// of a path is dropped.
    ///
    /// # Errors
    ///
    /// An entry that cannot be read; a link or a sparse file, which this crate does not
    /// unpack; a path that leads outside `dst` through a link that is already there; and what
    /// the file system refuses.
    pub fn unpack<P: AsRef<Path>>(&mut self, dst: P) -> io::Result<()> {
        let dst = dst.as_ref();
        if dst.symlink_metadata().is_err() {
            fs::create_dir_all(dst)
                .map_err(|error| context(format!("failed to create `{}`", dst.display()), error))?;
        }
        let dst = &dst.canonicalize().unwrap_or_else(|_| dst.to_path_buf());
        let preserve_mtime = self.preserve_mtime;
        let mut directories = Vec::new();
        for entry in self.entries()? {
            let mut entry = entry
                .map_err(|error| context("failed to iterate over archive".to_owned(), error))?;
            if entry.header.entry_type() == EntryType::Directory {
                directories.push(entry);
            } else {
                entry.unpack_in(dst, preserve_mtime)?;
            }
        }
        // A directory's permissions come after all that goes into it.
        directories.sort_by(|a, b| b.path_bytes().cmp(&a.path_bytes()));
        for mut directory in directories {
            directory.unpack_in(dst, preserve_mtime)?;
        }
        Ok(())
    }

    /// Reads into `into`, and counts what was read.
    fn read(&self, into: &mut [u8]) -> io::Result<usize> {
        let count = self.obj.borrow_mut().read(into)?;
        self.pos
            .set(self.pos.get() + u64::try_from(count).unwrap_or(0));
        Ok(count)
    }

    /// Fills `block`, or reads nothing and says false where the archive ends.
    fn read_block(&self, block: &mut [u8]) -> io::Result<bool> {
        let mut filled = 0;
        while filled < block.len() {
            match self.read(&mut block[filled..])? {
                0 if filled == 0 => return Ok(false),
                0 => return Err(other("failed to read entire block")),
                count => filled += count,
            }
        }
        Ok(true)
    }

    /// Reads up to `self.pos == to`.
    fn skip_to(&self, to: u64) -> io::Result<()> {
        let mut buffer = [0_u8; 8 * BLOCK];
        while self.pos.get() < to {
            let wanted = usize::try_from(to - self.pos.get()).unwrap_or(usize::MAX);
            let wanted = wanted.min(buffer.len());
            if self.read(&mut buffer[..wanted])? == 0 {
                return Err(other("unexpected EOF during skip"));
            }
        }
        Ok(())
    }
}

impl<'a, R: Read> Entries<'a, R> {
    /// The entry of the next header, whatever its type; none where the archive ends, which is
    /// at its end or at a block of zeros. `pax` holds the records of a pax entry before it.
    fn next_raw(&mut self, pax: Option<&[u8]>) -> io::Result<Option<Entry<'a, R>>> {
        let mut header = Header::zeroed();
        self.archive.skip_to(self.next)?;
        if !self.archive.read_block(header.as_mut_bytes())? {
            return Ok(None);
        }
        if header.as_bytes().iter().all(|byte| *byte == 0) {
            return Ok(None);
        }
        self.next += BLOCK_U64;
        if header.sum() != header.cksum()? {
            return Err(other("archive header checksum mismatch"));
        }
        let describes = matches!(
            header.entry_type(),
            EntryType::GNULongName
                | EntryType::GNULongLink
                | EntryType::XHeader
                | EntryType::XGlobalHeader
        );
        let mut pax_size = None;
        if let Some(pax) = pax.filter(|_| !describes) {
            pax_size = pax_number(pax, "size");
            if let Some(uid) = pax_number(pax, "uid") {
                header.set_uid(uid);
            }
            if let Some(gid) = pax_number(pax, "gid") {
                header.set_gid(gid);
            }
        }
        let size = match (header.entry_size()?, pax_size) {
            (_, Some(size)) | (size, None) => size,
        };
        let padded = size
            .checked_add(BLOCK_U64 - 1)
            .ok_or_else(|| other("size overflow"))?
            & !(BLOCK_U64 - 1);
        self.next = self
            .next
            .checked_add(padded)
            .ok_or_else(|| other("size overflow"))?;
        Ok(Some(Entry {
            archive: self.archive,
            header,
            size,
            left: size,
            long_name: None,
            pax: None,
        }))
    }

    /// The next entry that is a member of the archive, with what the entries before it say of
    /// it; none where the archive ends.
    fn next_member(&mut self) -> io::Result<Option<Entry<'a, R>>> {
        let mut long_name = None;
        let mut long_link = None;
        let mut pax: Option<Vec<u8>> = None;
        let mut first = true;
        loop {
            let Some(mut entry) = self.next_raw(pax.as_deref())? else {
                if first {
                    return Ok(None);
                }
                return Err(other(
                    "members found describing a future member but no future member found",
                ));
            };
            first = false;
            let known = entry.header.is_gnu() || entry.header.is_ustar();
            let slot = match entry.header.entry_type() {
                EntryType::GNULongName if known => &mut long_name,
                EntryType::GNULongLink if known => &mut long_link,
                EntryType::XHeader if known => &mut pax,
                EntryType::GNUSparse => {
                    return Err(other("sparse entries are not supported"));
                }
                _ => {
                    entry.long_name = long_name;
                    entry.pax = pax;
                    return Ok(Some(entry));
                }
            };
            if slot.is_some() {
                let what = if entry.header.entry_type() == EntryType::XHeader {
                    "two pax extensions entries describing the same member"
                } else {
                    "two long name entries describing the same member"
                };
                return Err(other(what));
            }
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            *slot = Some(data);
        }
    }
}

impl<'a, R: Read> Iterator for Entries<'a, R> {
    type Item = io::Result<Entry<'a, R>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let entry = self.next_member();
        self.done = !matches!(entry, Ok(Some(_)));
        entry.transpose()
    }
}

impl<R: Read> Read for Entry<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let wanted = usize::try_from(self.left).unwrap_or(usize::MAX);
        let wanted = wanted.min(into.len());
        if wanted == 0 {
            return Ok(0);
        }
        let count = self.archive.read(&mut into[..wanted])?;
        self.left -= u64::try_from(count).unwrap_or(0);
        Ok(count)
    }
}

/// The canonical form of `dst`, if that of `inside` is below it.
fn checked_inside(dst: &Path, inside: &Path) -> io::Result<PathBuf> {
    let canonical = |path: &Path| {
        path.canonicalize().map_err(|error| {
            with_text(
                &error,
                format_args!("while canonicalizing {}", path.display()),
            )
        })
    };
    let inside = canonical(inside)?;
    let dst = canonical(dst)?;
    if !inside.starts_with(&dst) {
        return Err(context(
            format!(
                "trying to unpack outside of destination path: {}",
                dst.display()
            ),
            other("Invalid argument"),
        ));
    }
    Ok(dst)
}

/// Makes the directory `dir` and those above it that are missing, each only below `dst`.
fn create_below(dst: &Path, dir: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut ancestor = Some(dir);
    while let Some(path) = ancestor.filter(|path| path.symlink_metadata().is_err()) {
        missing.push(path);
        ancestor = path.parent();
    }
    for path in missing.into_iter().rev() {
        if let Some(parent) = path.parent() {
            checked_inside(dst, parent)?;
        }
        fs::create_dir_all(path)?;
    }
    Ok(())
}

/// Makes the directory `dst`, unless it is one already.
fn create_dir(dst: &Path) -> io::Result<()> {
    fs::create_dir(dst).or_else(|error| {
        let is_dir = fs::symlink_metadata(dst).is_ok_and(|found| found.is_dir());
        if error.kind() == io::ErrorKind::AlreadyExists && is_dir {
            return Ok(());
        }
        Err(with_text(
            &error,
            format_args!("when creating dir {}", dst.display()),
        ))
    })
}

/// A new file at `dst`, in place of what is there: never an existing file written into.
fn create_file(dst: &Path) -> io::Result<File> {
    let open = || OpenOptions::new().write(true).create_new(true).open(dst);
    open().or_else(|error| {
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        match fs::remove_file(dst) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => open(),
        }
    })
}

/// `result`, its error under a text that says which permissions `dst` did not get.
fn permissions_set(result: io::Result<()>, mode: u32, dst: &Path) -> io::Result<()> {
    result.map_err(|error| {
        context(
            format!(
                "failed to set permissions to {mode:o} for `{}`",
                dst.display()
            ),
            error,
        )
    })
}

impl<R: Read> Entry<'_, R> {
    /// The entry's header. Its path is the start of the entry's own when that is a long one.
    #[must_use]
    pub const fn header(&self) -> &Header {
        &self.header
    }

    /// How many bytes of data the entry has.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The entry's path: its long name, or a pax record's, or its header's.
    pub fn path(&self) -> io::Result<Cow<'_, Path>> {
        path_of(self.path_bytes())
    }

    /// The bytes of [`Entry::path`].
    #[must_use]
    pub fn path_bytes(&self) -> Cow<'_, [u8]> {
        if let Some(name) = &self.long_name {
            return Cow::Borrowed(name.strip_suffix(&[0]).unwrap_or(name));
        }
        let pax = self.pax.as_deref().unwrap_or_default();
        let record = pax_records(pax).flatten().find(|(key, _)| *key == b"path");
        match record {
            Some((_, path)) => Cow::Borrowed(path),
            None => self.header.path_bytes(),
        }
    }

    /// Unpacks the entry at its path below `dst`, as [`Archive::unpack`] says.
    fn unpack_in(&mut self, dst: &Path, preserve_mtime: bool) -> io::Result<()> {
        let mut file_dst = dst.to_path_buf();
        let path = self.path().map_err(|error| {
            let path = self.path_bytes();
            let path = String::from_utf8_lossy(&path);
            context(format!("invalid path in entry header: {path}"), error)
        })?;
        for part in path.components() {
            match part {
                Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
                Component::ParentDir => return Ok(()),
                Component::Normal(part) => file_dst.push(part),
            }
        }
        // A path of slashes and dots names nothing.
        if *dst == *file_dst {
            return Ok(());
        }
        let Some(parent) = file_dst.parent() else {
            return Ok(());
        };
        create_below(dst, parent)
            .map_err(|error| context(format!("failed to create `{}`", parent.display()), error))?;
        checked_inside(dst, parent)?;
        self.unpack(&file_dst, preserve_mtime)
            .map_err(|error| context(format!("failed to unpack `{}`", file_dst.display()), error))
    }

    /// Makes the entry's file or directory at `dst`.
    fn unpack(&mut self, dst: &Path, preserve_mtime: bool) -> io::Result<()> {
        let kind = self.header.entry_type();
        match kind {
            EntryType::Link | EntryType::Symlink => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "links are not unpacked",
                ));
            }
            EntryType::XGlobalHeader
            | EntryType::XHeader
            | EntryType::GNULongName
            | EntryType::GNULongLink => return Ok(()),
            _ => {}
        }
        // Outside ustar, a name that ends in a slash is a directory's, whatever the type.
        let named_dir = !self.header.is_ustar() && self.path_bytes().ends_with(b"/");
        if kind == EntryType::Directory || named_dir {
            create_dir(dst)?;
            if let Ok(mode) = self.header.mode() {
                let permissions = Permissions::from_mode(mode & 0o777);
                permissions_set(fs::set_permissions(dst, permissions), mode, dst)?;
            }
            return Ok(());
        }
        let file = self.write_file(dst).map_err(|error| {
            let path = self.header.path_bytes();
            context(
                format!(
                    "failed to unpack `{}` into `{}`",
                    String::from_utf8_lossy(&path),
                    dst.display()
                ),
                error,
            )
        })?;
        let mtime = self.header.mtime().ok().filter(|_| preserve_mtime);
        if let Some(mtime) = mtime {
            // A time of 0 is made 1: some tools take 0 for no time at all. One past what a
            // signed number holds wraps to a time before 1970, as it does in the crate.
            let seconds = mtime.max(1).cast_signed();
            let distance = Duration::from_secs(seconds.unsigned_abs());
            let time = if seconds < 0 {
                SystemTime::UNIX_EPOCH.checked_sub(distance)
            } else {
                SystemTime::UNIX_EPOCH.checked_add(distance)
            };
            let time = time.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput));
            let times = time.map(|time| FileTimes::new().set_accessed(time).set_modified(time));
            times
                .and_then(|times| file.set_times(times))
                .map_err(|error| {
                    context(
                        format!("failed to set mtime for `{}`", dst.display()),
                        error,
                    )
                })?;
        }
        if let Ok(mode) = self.header.mode() {
            let permissions = Permissions::from_mode(mode & 0o777);
            permissions_set(file.set_permissions(permissions), mode, dst)?;
        }
        Ok(())
    }

    /// A new file at `dst` that holds the entry's data, all of it.
    fn write_file(&mut self, dst: &Path) -> io::Result<File> {
        let mut file = create_file(dst)?;
        let expected = self.left;
        if io::copy(self, &mut file)? != expected {
            return Err(other("failed to write entire file"));
        }
        Ok(file)
    }
}
