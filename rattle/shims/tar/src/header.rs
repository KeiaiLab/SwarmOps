//! One header: 512 bytes whose fields are text, or numbers in octal or in GNU's binary form.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::io;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};
use std::str;

use super::{BLOCK, EntryType, other};

/// The entry's path, or its first bytes when the path is longer.
const NAME: Range<usize> = 0..100;
/// The permission bits.
const MODE: Range<usize> = 100..108;
/// The owner's number.
const UID: Range<usize> = 108..116;
/// The group's number.
const GID: Range<usize> = 116..124;
/// How many bytes of data follow the header.
const SIZE: Range<usize> = 124..136;
/// When the entry was last modified, in seconds since 1970.
const MTIME: Range<usize> = 136..148;
/// The sum of the header's bytes.
const CKSUM: Range<usize> = 148..156;
/// The byte of the entry's type.
const TYPE: usize = 156;
/// What says which format the header has, and its version after it.
const MAGIC: Range<usize> = 257..265;
/// The owner's name.
const UNAME: Range<usize> = 265..297;
/// The group's name.
const GNAME: Range<usize> = 297..329;
/// In a ustar header, what goes before the name and a slash.
const PREFIX: Range<usize> = 345..500;
/// In a GNU header of a sparse file, the size of the file itself.
const REAL_SIZE: Range<usize> = 483..495;

/// The magic and version of a GNU header.
const GNU: &[u8; 8] = b"ustar  \0";
/// The magic and version of a ustar header.
const USTAR: &[u8; 8] = b"ustar\x0000";

/// The smallest number that no 12-byte field holds in octal: eleven digits hold less.
const WIDE_LIMIT: u64 = 1 << 33;
/// The smallest number that no 8-byte field holds in octal: seven digits hold less.
const NARROW_LIMIT: u64 = 1 << 21;

/// The header of one entry of an archive.
pub struct Header {
    /// The header as it is in the archive.
    bytes: [u8; BLOCK],
}

/// The part of `field` before its first nul byte.
fn text(field: &[u8]) -> &[u8] {
    let end = field.iter().position(|byte| *byte == 0);
    end.map_or(field, |end| &field[..end])
}

/// Writes `value` in octal at the end of `field`, a nul byte after it and zeros before it.
/// Digits that do not fit are left out, the highest first.
fn write_octal(field: &mut [u8], value: u64) {
    let mut left = value;
    let mut slots = field.iter_mut().rev();
    if let Some(last) = slots.next() {
        *last = 0;
    }
    for slot in slots {
        *slot = b'0' + left.to_le_bytes()[0] % 8;
        left >>= 3;
    }
}

/// Writes `value` into `field`: in octal when that has the room, and else in GNU's binary form,
/// the high bit of the first byte set and the number in the last eight bytes.
fn write_number(field: &mut [u8], value: u64) {
    if value >= WIDE_LIMIT || (value >= NARROW_LIMIT && field.len() == 8) {
        let start = field.len().saturating_sub(8);
        field[..start].fill(0);
        for (slot, byte) in field[start..].iter_mut().zip(value.to_be_bytes()) {
            *slot = byte;
        }
        field[0] |= 0x80;
    } else {
        write_octal(field, value);
    }
}

/// The octal number that `field` holds as text, spaces around it left out.
fn read_octal(field: &[u8]) -> io::Result<u64> {
    let field = text(field);
    let Ok(digits) = str::from_utf8(field) else {
        let shown = String::from_utf8_lossy(field);
        return Err(other(&format!(
            "numeric field did not have utf-8 text: {shown}"
        )));
    };
    u64::from_str_radix(digits.trim(), 8)
        .map_err(|_| other(&format!("numeric field was not a number: {digits}")))
}

/// The number that `field` holds, in octal or in GNU's binary form.
fn read_number(field: &[u8]) -> io::Result<u64> {
    if field[0] & 0x80 == 0 {
        return read_octal(field);
    }
    let start = field.len().saturating_sub(8);
    let mut value = 0_u64;
    for (index, byte) in field[start..].iter().enumerate() {
        // An 8-byte field has the flag in the number's own first byte.
        let byte = if index == 0 && start == 0 {
            byte ^ 0x80
        } else {
            *byte
        };
        value = (value << 8) | u64::from(byte);
    }
    Ok(value)
}

/// The low 32 bits of `value`.
fn low_half(value: u64) -> u32 {
    let bytes = value.to_le_bytes();
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// The path that `bytes` are. On Unix any bytes are a path; the error is that of a system
/// where some are not, which the crate's signature has room for.
pub(super) fn path_of(bytes: Cow<'_, [u8]>) -> io::Result<Cow<'_, Path>> {
    if cfg!(not(unix)) {
        return Err(other("only the paths of Unix are supported"));
    }
    Ok(match bytes {
        Cow::Borrowed(bytes) => Cow::Borrowed(Path::new(OsStr::from_bytes(bytes))),
        Cow::Owned(bytes) => Cow::Owned(Path::new(OsStr::from_bytes(&bytes)).to_path_buf()),
    })
}

/// A field that is filled a piece at a time.
struct Slot<'a> {
    /// The whole field.
    field: &'a mut [u8],
    /// How many of its bytes are written.
    at: usize,
}

impl Slot<'_> {
    /// Writes `bytes` after what is written, and a nul byte after them if one fits. Nothing is
    /// written of bytes that do not fit, or that hold a nul byte.
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        let end = self.at + bytes.len();
        if end > self.field.len() {
            return Err(other("provided value is too long"));
        }
        if bytes.contains(&0) {
            return Err(other("provided value contains a nul byte"));
        }
        self.field[self.at..end].copy_from_slice(bytes);
        if let Some(after) = self.field.get_mut(end) {
            *after = 0;
        }
        self.at = end;
        Ok(())
    }
}

/// Writes `path` into `field` a component at a time, a slash between two, and stops at the
/// first that does not fit or that an archive may not hold. `cut` says that `path` is the start
/// of a longer one, whose last component may then be the start of another name than `..`.
fn write_path(field: &mut [u8], path: &Path, cut: bool) -> io::Result<()> {
    let alone = path.components().count() == 1;
    let mut slot = Slot { field, at: 0 };
    let mut written = false;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::Prefix(_) | Component::RootDir => {
                return Err(other("paths in archives must be relative"));
            }
            Component::ParentDir => {
                if !cut || parts.peek().is_some() {
                    return Err(other("paths in archives must not have `..`"));
                }
            }
            // A path that is `.` alone is kept; a leading `.` of a longer one is left out.
            Component::CurDir => {
                if !alone {
                    continue;
                }
            }
            Component::Normal(_) => {}
        }
        if written {
            slot.put(b"/")?;
        }
        slot.put(part.as_os_str().as_bytes())?;
        written = true;
    }
    if !written {
        return Err(other("paths in archives must have at least one component"));
    }
    if path.as_os_str().as_bytes().ends_with(b"/") {
        slot.put(b"/")?;
    }
    Ok(())
}

impl Header {
    /// A header that is all zeros.
    pub(super) const fn zeroed() -> Self {
        Self { bytes: [0; BLOCK] }
    }

    /// A GNU header with nothing set but a modification time of 0.
    #[must_use]
    pub fn new_gnu() -> Self {
        let mut header = Self::zeroed();
        header.bytes[MAGIC].copy_from_slice(GNU);
        header.set_mtime(0);
        header
    }

    /// The header's bytes, as they are in an archive.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; BLOCK] {
        &self.bytes
    }

    /// The header's bytes, to be read from an archive.
    pub(super) fn as_mut_bytes(&mut self) -> &mut [u8; BLOCK] {
        &mut self.bytes
    }

    /// Whether this is a GNU header.
    pub(super) fn is_gnu(&self) -> bool {
        self.bytes[MAGIC] == GNU[..]
    }

    /// Whether this is a ustar header.
    pub(super) fn is_ustar(&self) -> bool {
        self.bytes[MAGIC] == USTAR[..]
    }

    /// The entry's path as text, for an error's message.
    fn path_lossy(&self) -> String {
        String::from_utf8_lossy(&self.path_bytes()).into_owned()
    }

    /// The owner's and the group's names as text, as an error about a GNU field shows them.
    fn names_lossy(&self) -> String {
        format!(
            "{}:{}",
            String::from_utf8_lossy(text(&self.bytes[GNAME])),
            String::from_utf8_lossy(text(&self.bytes[UNAME])),
        )
    }

    /// The number in the field at `range`, which an error calls `name`.
    fn number(&self, range: Range<usize>, name: &str) -> io::Result<u64> {
        read_number(&self.bytes[range]).map_err(|error| {
            let path = self.path_lossy();
            io::Error::new(
                error.kind(),
                format!("{error} when getting {name} for {path}"),
            )
        })
    }

    /// The octal number in the field at `range`, which an error calls `name`.
    fn octal(&self, range: Range<usize>, name: &str) -> io::Result<u32> {
        read_octal(&self.bytes[range])
            .map(low_half)
            .map_err(|error| {
                let path = self.path_lossy();
                io::Error::new(
                    error.kind(),
                    format!("{error} when getting {name} for {path}"),
                )
            })
    }

    /// How many bytes of data the entry has in the archive.
    pub fn entry_size(&self) -> io::Result<u64> {
        self.number(SIZE, "size")
    }

    /// The size of the entry's file: that of its data, or what a sparse file's header says.
    pub fn size(&self) -> io::Result<u64> {
        if self.entry_type() != EntryType::GNUSparse {
            return self.entry_size();
        }
        if !self.is_gnu() {
            return Err(other("sparse header was not a gnu header"));
        }
        read_number(&self.bytes[REAL_SIZE]).map_err(|error| {
            let names = self.names_lossy();
            io::Error::new(
                error.kind(),
                format!("{error} when getting real_size for {names}"),
            )
        })
    }

    /// Sets how many bytes of data the entry has.
    pub fn set_size(&mut self, size: u64) {
        write_number(&mut self.bytes[SIZE], size);
    }

    /// The entry's path as the header alone has it: a long name is in an entry before it.
    pub fn path(&self) -> io::Result<Cow<'_, Path>> {
        path_of(self.path_bytes())
    }

    /// The bytes of [`Header::path`].
    #[must_use]
    pub fn path_bytes(&self) -> Cow<'_, [u8]> {
        let name = text(&self.bytes[NAME]);
        let prefix = text(&self.bytes[PREFIX]);
        if !self.is_ustar() || prefix.is_empty() {
            return Cow::Borrowed(name);
        }
        let mut bytes = prefix.to_vec();
        bytes.push(b'/');
        bytes.extend_from_slice(name);
        Cow::Owned(bytes)
    }

    /// Writes `path` into the name, as [`write_path`] does.
    pub(super) fn set_name(&mut self, path: &Path, cut: bool) -> io::Result<()> {
        write_path(&mut self.bytes[NAME], path, cut).map_err(|error| {
            let path = self.path_lossy();
            io::Error::new(
                error.kind(),
                format!("{error} when setting path for {path}"),
            )
        })
    }

    /// Makes the name `name`, with no check; the rest of the field stays as it is.
    pub(super) fn set_raw_name(&mut self, name: &[u8]) {
        for (slot, byte) in self.bytes[NAME].iter_mut().zip(name) {
            *slot = *byte;
        }
    }

    /// The permission bits.
    pub fn mode(&self) -> io::Result<u32> {
        self.octal(MODE, "mode")
    }

    /// Sets the permission bits.
    pub fn set_mode(&mut self, mode: u32) {
        write_octal(&mut self.bytes[MODE], u64::from(mode));
    }

    /// The owner's number.
    pub fn uid(&self) -> io::Result<u64> {
        self.number(UID, "uid")
    }

    /// Sets the owner's number.
    pub fn set_uid(&mut self, uid: u64) {
        write_number(&mut self.bytes[UID], uid);
    }

    /// The group's number.
    pub fn gid(&self) -> io::Result<u64> {
        self.number(GID, "gid")
    }

    /// Sets the group's number.
    pub fn set_gid(&mut self, gid: u64) {
        write_number(&mut self.bytes[GID], gid);
    }

    /// When the entry was last modified, in seconds since 1970.
    pub fn mtime(&self) -> io::Result<u64> {
        self.number(MTIME, "mtime")
    }

    /// Sets when the entry was last modified, in seconds since 1970.
    pub fn set_mtime(&mut self, mtime: u64) {
        write_number(&mut self.bytes[MTIME], mtime);
    }

    /// The owner's name, or none in a header of the old format, which has no such field.
    pub fn username(&self) -> Result<Option<&str>, str::Utf8Error> {
        self.username_bytes().map(str::from_utf8).transpose()
    }

    /// The bytes of [`Header::username`].
    #[must_use]
    pub fn username_bytes(&self) -> Option<&[u8]> {
        (self.is_ustar() || self.is_gnu()).then(|| text(&self.bytes[UNAME]))
    }

    /// The group's name, or none in a header of the old format, which has no such field.
    pub fn groupname(&self) -> Result<Option<&str>, str::Utf8Error> {
        self.groupname_bytes().map(str::from_utf8).transpose()
    }

    /// The bytes of [`Header::groupname`].
    #[must_use]
    pub fn groupname_bytes(&self) -> Option<&[u8]> {
        (self.is_ustar() || self.is_gnu()).then(|| text(&self.bytes[GNAME]))
    }

    /// What the entry is.
    #[must_use]
    pub const fn entry_type(&self) -> EntryType {
        EntryType::new(self.bytes[TYPE])
    }

    /// Sets what the entry is.
    pub fn set_entry_type(&mut self, ty: EntryType) {
        self.bytes[TYPE] = ty.as_byte();
    }

    /// The checksum the header holds.
    pub fn cksum(&self) -> io::Result<u32> {
        self.octal(CKSUM, "cksum")
    }

    /// The sum of the header's bytes, its checksum's own counted as spaces.
    pub(super) fn sum(&self) -> u32 {
        let before = &self.bytes[..CKSUM.start];
        let after = &self.bytes[CKSUM.end..];
        let bytes = before.iter().chain(after);
        bytes.fold(8 * u32::from(b' '), |sum, byte| sum + u32::from(*byte))
    }

    /// Sets the checksum to what the header's bytes now give.
    pub fn set_cksum(&mut self) {
        let sum = self.sum();
        write_octal(&mut self.bytes[CKSUM], u64::from(sum));
    }
}
