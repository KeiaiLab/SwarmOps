//! Reading git pack files and their indexes.
//!
//! A pack (`.pack`) holds many objects one after another, each either whole or as a delta
//! against another object; its index (`.idx`) maps object ids to offsets in the pack. This
//! module parses both index layouts (version 2 and the legacy version 1), and reads objects out
//! of a pack on demand with positional reads, never loading the pack whole. All input is
//! treated as hostile: every length is checked before use, every inflate is bounded by the size
//! the entry declares, and delta chains are walked without recursion up to [`MAX_CHAIN`].

use std::cell::RefCell;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::zlib::{self, ZlibError};

/// The greatest number of deltas that may lie between an object and its whole base.
pub const MAX_CHAIN: usize = 4096;

/// Bytes in an object id (SHA-1).
const OID_LEN: usize = 20;
/// Bytes of the checksum that ends a pack.
const PACK_TRAILER_LEN: u64 = 20;
/// Bytes of the pack header: magic, version, object count.
const PACK_HEADER_LEN: u64 = 12;
/// Bytes of the two checksums that end an index.
const IDX_TRAILER_LEN: usize = 40;
/// Bytes of the fan-out table.
const FANOUT_LEN: usize = 1024;
/// The magic that starts an index of version 2 or later.
const IDX_MAGIC: [u8; 4] = [0xff, b't', b'O', b'c'];
/// Bytes read to parse one entry header: 10 for the size, then at most 20 for the base.
const ENTRY_HEAD_LEN: u64 = 32;
/// Bytes of a delta that are sure to hold its two size fields.
const DELTA_HEAD_LEN: usize = 20;
/// The first window read when only the start of an entry's data is wanted.
const HEAD_WINDOW: u64 = 512;
/// Added to the declared size to get the first window read for a whole entry.
const BODY_WINDOW: u64 = 4096;
/// Slack added to the cap on an entry's compressed length.
const WINDOW_SLACK: u64 = 65536;
/// No deflate stream expands by more than about 1032 to 1; this is a safe upper bound.
const MAX_RATIO: u64 = 2048;

/// The four kinds of git object.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A commit.
    Commit,
    /// A tree (directory listing).
    Tree,
    /// A blob (file content).
    Blob,
    /// An annotated tag.
    Tag,
}

/// Why a pack or an index could not be read.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackError {
    /// The data is damaged or not what it claims to be.
    Corrupt(String),
    /// The filesystem refused an operation.
    Io(String),
    /// An object, or something needed to rebuild it, is larger than the caller allows.
    TooLong {
        /// The size that was declared.
        size: u64,
        /// The limit it exceeds.
        max: u64,
    },
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackError::Corrupt(what) => write!(f, "corrupt pack data: {what}"),
            PackError::Io(what) => write!(f, "pack i/o failure: {what}"),
            PackError::TooLong { size, max } => {
                write!(
                    f,
                    "packed object of {size} bytes exceeds the limit of {max} bytes"
                )
            }
        }
    }
}

impl std::error::Error for PackError {}

/// The kind and inflated size of an object.
pub type Header = (Kind, u64);

/// The kind and content of an object.
pub type Object = (Kind, Vec<u8>);

/// What reading an object gives: the object, or why it could not be read.
pub type ReadResult = Result<Object, PackError>;

/// Makes a `Corrupt` error out of a fixed message.
fn corrupt(what: &str) -> PackError {
    PackError::Corrupt(what.to_owned())
}

/// Turns an inflate failure into a pack error.
fn zlib_error(error: &ZlibError) -> PackError {
    match error {
        ZlibError::Truncated => corrupt("zlib stream is cut short"),
        ZlibError::Corrupt(what) => PackError::Corrupt(format!("zlib stream is damaged: {what}")),
        ZlibError::TooLong => corrupt("zlib stream inflates to more than the declared size"),
        ZlibError::Checksum => corrupt("zlib stream fails its checksum"),
    }
}

/// Fails with `TooLong` when `size` exceeds `max`.
fn gate(size: u64, max: u64) -> Result<(), PackError> {
    if size > max {
        return Err(PackError::TooLong { size, max });
    }
    Ok(())
}

/// Reads a big-endian u32 at `at`, if the bytes are there.
fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    let four: [u8; 4] = bytes.get(at..end)?.try_into().ok()?;
    Some(u32::from_be_bytes(four))
}

/// Reads a big-endian u64 at `at`, if the bytes are there.
fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    let end = at.checked_add(8)?;
    let eight: [u8; 8] = bytes.get(at..end)?.try_into().ok()?;
    Some(u64::from_be_bytes(eight))
}

/// Which layout an index uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// Fan-out, then entries of a 4-byte offset and an id.
    V1,
    /// Magic, version, fan-out, ids, checksums, offsets, wide offsets.
    V2,
}

/// A parsed pack index: the sorted object ids of one pack and where each object starts.
#[non_exhaustive]
#[derive(Clone)]
pub struct Index {
    /// The whole index file.
    bytes: Vec<u8>,
    /// The layout the bytes use.
    layout: Layout,
    /// How many objects the index lists.
    count: usize,
    /// Where the fan-out table starts.
    fanout: usize,
    /// How many entries the 64-bit offset table has (version 2 only).
    wide: usize,
}

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Index {{ layout: {:?}, count: {} }}",
            self.layout, self.count
        )
    }
}

impl Index {
    /// Parses the bytes of an `.idx` file of version 2 or of the legacy version 1.
    ///
    /// Checks the sizes of all tables, that the fan-out never decreases and ends at the object
    /// count, that ids are in order and in their fan-out bucket, and that every offset can be
    /// resolved. The checksums at the end are not verified.
    pub fn parse(bytes: Vec<u8>) -> Result<Index, PackError> {
        let (layout, fanout) = if bytes.get(..4) == Some(&IDX_MAGIC[..]) {
            if be32(&bytes, 4) != Some(2) {
                return Err(corrupt("index version is not 2"));
            }
            (Layout::V2, 8)
        } else {
            (Layout::V1, 0)
        };
        let count = be32(&bytes, fanout + FANOUT_LEN - 4)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| corrupt("index is too short for its fan-out table"))?;
        let per_entry = match layout {
            Layout::V1 => 24,
            Layout::V2 => 28,
        };
        let fixed = count
            .checked_mul(per_entry)
            .and_then(|n| n.checked_add(fanout + FANOUT_LEN + IDX_TRAILER_LEN))
            .ok_or_else(|| corrupt("index object count overflows"))?;
        let extra = bytes
            .len()
            .checked_sub(fixed)
            .ok_or_else(|| corrupt("index is too short for its object count"))?;
        let wide = match layout {
            Layout::V1 if extra == 0 => 0,
            Layout::V2 if extra % 8 == 0 && extra / 8 <= count => extra / 8,
            _ => return Err(corrupt("index size does not match its object count")),
        };
        let index = Index {
            bytes,
            layout,
            count,
            fanout,
            wide,
        };
        index.check()?;
        Ok(index)
    }

    /// Checks the fan-out, the order of ids and the offsets.
    fn check(&self) -> Result<(), PackError> {
        let mut start = 0usize;
        let mut previous: Option<&[u8]> = None;
        for bucket in 0..=255u8 {
            let end = self
                .bucket_end(bucket)
                .ok_or_else(|| corrupt("index fan-out is cut short"))?;
            if end < start || end > self.count {
                return Err(corrupt("index fan-out is not monotonic"));
            }
            for position in start..end {
                let oid = self
                    .oid_bytes(position)
                    .ok_or_else(|| corrupt("index ids are cut short"))?;
                if oid.first() != Some(&bucket) {
                    return Err(corrupt("index id is in the wrong fan-out bucket"));
                }
                if previous.is_some_and(|before| before > oid) {
                    return Err(corrupt("index ids are not sorted"));
                }
                previous = Some(oid);
                if self.offset_at(position).is_none() {
                    return Err(corrupt(
                        "index offset points outside the 64-bit offset table",
                    ));
                }
            }
            start = end;
        }
        Ok(())
    }

    /// The number of objects whose first id byte is at most `bucket`.
    fn bucket_end(&self, bucket: u8) -> Option<usize> {
        let at = self.fanout + usize::from(bucket) * 4;
        usize::try_from(be32(&self.bytes, at)?).ok()
    }

    /// Where the table of ids (version 2) or of entries (version 1) starts.
    fn table(&self) -> usize {
        self.fanout + FANOUT_LEN
    }

    /// The id at `position` as a slice of the index.
    fn oid_bytes(&self, position: usize) -> Option<&[u8]> {
        if position >= self.count {
            return None;
        }
        let at = match self.layout {
            Layout::V1 => self.table() + position * 24 + 4,
            Layout::V2 => self.table() + position * OID_LEN,
        };
        self.bytes.get(at..at + OID_LEN)
    }

    /// The number of objects in the index.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the index lists no objects.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The object id at `position` in index order, or `None` past the end.
    #[cfg(test)]
    pub fn oid_at(&self, position: usize) -> Option<[u8; 20]> {
        self.oid_bytes(position)?.try_into().ok()
    }

    /// The pack offset of the object at `position` in index order, or `None` past the end.
    pub fn offset_at(&self, position: usize) -> Option<u64> {
        if position >= self.count {
            return None;
        }
        match self.layout {
            Layout::V1 => be32(&self.bytes, self.table() + position * 24).map(u64::from),
            Layout::V2 => {
                let narrow = self.table() + self.count * 24;
                let raw = be32(&self.bytes, narrow + position * 4)?;
                if raw & 0x8000_0000 == 0 {
                    return Some(u64::from(raw));
                }
                let slot = usize::try_from(raw & 0x7fff_ffff).ok()?;
                if slot >= self.wide {
                    return None;
                }
                be64(&self.bytes, narrow + self.count * 4 + slot * 8)
            }
        }
    }

    /// The pack offset of the object with this id, if the index lists it.
    pub fn find(&self, oid: &[u8; 20]) -> Option<u64> {
        let bucket = oid[0];
        let mut low = match bucket.checked_sub(1) {
            Some(before) => self.bucket_end(before)?,
            None => 0,
        };
        let mut high = self.bucket_end(bucket)?;
        while low < high {
            let middle = low + (high - low) / 2;
            let found = self.oid_bytes(middle)?;
            match found.cmp(&oid[..]) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return self.offset_at(middle),
            }
        }
        None
    }

    /// All object ids in index order, which is ascending.
    #[cfg(test)]
    pub fn oids(&self) -> Oids<'_> {
        Oids {
            index: self,
            next: 0,
        }
    }
}

/// An iterator over the object ids of an [`Index`] in index order.
#[cfg(test)]
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct Oids<'a> {
    /// The index being walked.
    index: &'a Index,
    /// The position of the id to give next.
    next: usize,
}

#[cfg(test)]
impl Iterator for Oids<'_> {
    type Item = [u8; 20];

    fn next(&mut self) -> Option<[u8; 20]> {
        let oid = self.index.oid_at(self.next)?;
        self.next += 1;
        Some(oid)
    }
}

/// What an entry's data is to be applied to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    /// Nothing: the data is the object itself.
    Whole(Kind),
    /// The entry at this smaller offset of the same pack.
    Offset(u64),
    /// The object with this id, in this pack or elsewhere.
    Id([u8; 20]),
}

/// One parsed entry header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    /// Whether the entry is whole or a delta, and against what.
    base: Base,
    /// The inflated size of the entry's data.
    size: u64,
    /// The pack offset at which the entry's zlib stream starts.
    data: u64,
}

/// Parses the entry header that starts `bytes`, which were read at pack offset `offset`.
fn parse_entry(bytes: &[u8], offset: u64) -> Result<Entry, PackError> {
    let cut = || corrupt("entry header is cut short");
    let mut rest = bytes.iter().copied();
    let first = rest.next().ok_or_else(cut)?;
    let kind = (first >> 4) & 7;
    let mut size = u64::from(first & 0x0f);
    let mut shift = 4u32;
    let mut used = 1u64;
    let mut more = first & 0x80 != 0;
    while more {
        let byte = rest.next().ok_or_else(cut)?;
        used += 1;
        let bits = u64::from(byte & 0x7f);
        if shift >= 64 || (bits << shift) >> shift != bits {
            return Err(corrupt("entry size overflows 64 bits"));
        }
        size |= bits << shift;
        shift += 7;
        more = byte & 0x80 != 0;
    }
    let base = match kind {
        1 => Base::Whole(Kind::Commit),
        2 => Base::Whole(Kind::Tree),
        3 => Base::Whole(Kind::Blob),
        4 => Base::Whole(Kind::Tag),
        6 => {
            let mut byte = rest.next().ok_or_else(cut)?;
            used += 1;
            let mut distance = u64::from(byte & 0x7f);
            while byte & 0x80 != 0 {
                byte = rest.next().ok_or_else(cut)?;
                used += 1;
                if distance >= (u64::MAX >> 7) {
                    return Err(corrupt("delta base distance overflows 64 bits"));
                }
                distance = ((distance + 1) << 7) | u64::from(byte & 0x7f);
            }
            if distance == 0 || distance > offset {
                return Err(corrupt("delta base offset is not before the delta"));
            }
            Base::Offset(offset - distance)
        }
        7 => {
            let mut oid = [0u8; OID_LEN];
            for slot in &mut oid {
                *slot = rest.next().ok_or_else(cut)?;
            }
            used += 20;
            Base::Id(oid)
        }
        _ => return Err(corrupt("entry has an invalid object type")),
    };
    let data = offset
        .checked_add(used)
        .ok_or_else(|| corrupt("entry offset overflows"))?;
    Ok(Entry { base, size, data })
}

/// Reads one little-endian base-128 number of a delta header starting at `*at`.
fn delta_size(delta: &[u8], at: &mut usize) -> Result<u64, PackError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *delta
            .get(*at)
            .ok_or_else(|| corrupt("delta header is cut short"))?;
        *at += 1;
        let bits = u64::from(byte & 0x7f);
        if shift >= 64 || (bits << shift) >> shift != bits {
            return Err(corrupt("delta size overflows 64 bits"));
        }
        value |= bits << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
}

/// Reads the little-endian number a copy instruction spreads over the bytes its flags select.
fn copy_field(delta: &[u8], at: &mut usize, flags: u8, count: u32) -> Result<usize, PackError> {
    let mut value = 0usize;
    for bit in 0..count {
        if flags & (1 << bit) != 0 {
            let byte = *delta
                .get(*at)
                .ok_or_else(|| corrupt("delta copy instruction is cut short"))?;
            *at += 1;
            value |= usize::from(byte) << (8 * bit);
        }
    }
    Ok(value)
}

/// Rebuilds an object from its base and a delta (the inflated data of a delta entry).
///
/// Fails with `Corrupt` when the delta names another base size, copies from outside the base,
/// uses the reserved instruction 0, is cut short, or does not produce exactly the size it
/// declares; and with `TooLong` when that size exceeds `max_len`. Never produces more than the
/// declared size.
pub fn apply_delta(base: &[u8], delta: &[u8], max_len: u64) -> Result<Vec<u8>, PackError> {
    let mut at = 0usize;
    let base_size = delta_size(delta, &mut at)?;
    let result_size = delta_size(delta, &mut at)?;
    if usize::try_from(base_size).ok() != Some(base.len()) {
        return Err(corrupt("delta was made for a base of another size"));
    }
    gate(result_size, max_len)?;
    let result_len = usize::try_from(result_size)
        .map_err(|_| corrupt("delta result size does not fit in memory"))?;
    let mut out = Vec::with_capacity(result_len.min(base.len().saturating_add(delta.len())));
    while let Some(&command) = delta.get(at) {
        at += 1;
        let room = result_len - out.len();
        if command & 0x80 != 0 {
            let from = copy_field(delta, &mut at, command, 4)?;
            let mut len = copy_field(delta, &mut at, command >> 4, 3)?;
            if len == 0 {
                len = 0x1_0000;
            }
            let source = from
                .checked_add(len)
                .and_then(|end| base.get(from..end))
                .ok_or_else(|| corrupt("delta copies from outside its base"))?;
            if len > room {
                return Err(corrupt("delta produces more than its declared size"));
            }
            out.extend_from_slice(source);
        } else if command != 0 {
            let len = usize::from(command);
            let source = at
                .checked_add(len)
                .and_then(|end| delta.get(at..end))
                .ok_or_else(|| corrupt("delta insert instruction is cut short"))?;
            if len > room {
                return Err(corrupt("delta produces more than its declared size"));
            }
            out.extend_from_slice(source);
            at += len;
        } else {
            return Err(corrupt("delta uses the reserved instruction 0"));
        }
    }
    if out.len() != result_len {
        return Err(corrupt("delta produces less than its declared size"));
    }
    Ok(out)
}

/// An open pack file, read piece by piece as objects are asked for.
///
/// It keeps one file handle and seeks in it, so it cannot be shared between threads; open the
/// pack once per thread instead.
#[non_exhaustive]
#[derive(Debug)]
pub struct Pack {
    /// The open file; borrowed only for the length of one positional read.
    file: RefCell<File>,
    /// Where entry data ends: the file length less the trailing checksum.
    data_end: u64,
    /// The number of objects the header declares.
    count: u32,
}

impl Pack {
    /// Opens a `.pack` file, checking that it is a regular file, starts with `PACK` and has
    /// version 2 or 3.
    pub fn open(path: &Path) -> Result<Pack, PackError> {
        let io = |error: std::io::Error| PackError::Io(format!("{}: {error}", path.display()));
        let mut file = File::open(path).map_err(io)?;
        let metadata = file.metadata().map_err(io)?;
        if !metadata.is_file() {
            return Err(PackError::Io(format!(
                "{}: not a regular file",
                path.display()
            )));
        }
        let data_end = metadata
            .len()
            .checked_sub(PACK_TRAILER_LEN)
            .filter(|end| *end >= PACK_HEADER_LEN)
            .ok_or_else(|| corrupt("pack is too short for its header and checksum"))?;
        let mut header = [0u8; 12];
        file.read_exact(&mut header).map_err(io)?;
        if header.get(..4) != Some(&b"PACK"[..]) {
            return Err(corrupt("pack does not start with PACK"));
        }
        let version = be32(&header, 4).unwrap_or(0);
        if version != 2 && version != 3 {
            return Err(corrupt("pack version is neither 2 nor 3"));
        }
        let count = be32(&header, 8).unwrap_or(0);
        Ok(Pack {
            file: RefCell::new(file),
            data_end,
            count,
        })
    }

    /// The number of objects the pack header declares.
    pub fn object_count(&self) -> u32 {
        self.count
    }

    /// Reads exactly `len` bytes at `offset`; callers keep `len` within the file.
    fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, PackError> {
        let len =
            usize::try_from(len).map_err(|_| corrupt("read length does not fit in memory"))?;
        let mut bytes = vec![0u8; len];
        let mut file = self.file.borrow_mut();
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| PackError::Io(error.to_string()))?;
        file.read_exact(&mut bytes)
            .map_err(|error| PackError::Io(error.to_string()))?;
        Ok(bytes)
    }

    /// Parses the entry header at `offset`.
    fn entry_at(&self, offset: u64) -> Result<Entry, PackError> {
        if offset < PACK_HEADER_LEN || offset >= self.data_end {
            return Err(corrupt("entry offset is outside the pack"));
        }
        let head = self.read_at(offset, ENTRY_HEAD_LEN.min(self.data_end - offset))?;
        let entry = parse_entry(&head, offset)?;
        if matches!(entry.base, Base::Offset(base) if base < PACK_HEADER_LEN) {
            return Err(corrupt("delta base offset is inside the pack header"));
        }
        Ok(entry)
    }

    /// The most compressed bytes an entry of this declared size may span, after checking that
    /// the bytes left in the pack could inflate to that size at all.
    fn window_cap(&self, entry: &Entry) -> Result<u64, PackError> {
        let left = self
            .data_end
            .checked_sub(entry.data)
            .ok_or_else(|| corrupt("entry header runs past the end of the pack"))?;
        if entry.size / MAX_RATIO > left {
            return Err(corrupt(
                "entry declares more than the rest of the pack can hold",
            ));
        }
        Ok(left.min(entry.size.saturating_mul(4).saturating_add(WINDOW_SLACK)))
    }

    /// Inflates the whole data of an entry, which must come to exactly the declared size.
    fn inflate(&self, entry: &Entry) -> Result<Vec<u8>, PackError> {
        let cap = self.window_cap(entry)?;
        let want = usize::try_from(entry.size)
            .map_err(|_| corrupt("entry size does not fit in memory"))?;
        let mut window = cap.min(entry.size.saturating_add(BODY_WINDOW));
        loop {
            let bytes = self.read_at(entry.data, window)?;
            match zlib::inflate(&bytes, want) {
                Ok(inflated) => {
                    if inflated.bytes.len() != want {
                        return Err(corrupt("entry inflates to less than its declared size"));
                    }
                    return Ok(inflated.bytes);
                }
                Err(ZlibError::Truncated) if window < cap => {
                    window = cap.min(window.saturating_mul(2));
                }
                Err(error) => return Err(zlib_error(&error)),
            }
        }
    }

    /// Inflates only the first bytes of a delta entry and reads the result size from them.
    fn delta_result_size(&self, entry: &Entry) -> Result<u64, PackError> {
        let cap = self.window_cap(entry)?;
        let mut window = cap.min(HEAD_WINDOW);
        let head = loop {
            let bytes = self.read_at(entry.data, window)?;
            match zlib::inflate_head(&bytes, DELTA_HEAD_LEN) {
                Ok(head) => break head,
                Err(ZlibError::Truncated) if window < cap => {
                    window = cap.min(window.saturating_mul(2));
                }
                Err(error) => return Err(zlib_error(&error)),
            }
        };
        let mut at = 0usize;
        delta_size(&head, &mut at)?;
        delta_size(&head, &mut at)
    }

    /// The kind and inflated size of the object at `offset`, without inflating the object.
    ///
    /// For a delta the size comes from the delta's own header and the kind from walking the
    /// chain of bases. A base named by id is looked up in `index` (the index of this pack)
    /// first and otherwise through `resolve`, which answers for objects stored elsewhere with
    /// their kind and size; when it answers `None` the base is missing and the result is
    /// `Corrupt`.
    pub fn header(
        &self,
        offset: u64,
        index: &Index,
        resolve: &mut dyn FnMut(&[u8; 20]) -> Option<Header>,
    ) -> Result<(Kind, u64), PackError> {
        let mut entry = self.entry_at(offset)?;
        let size = match entry.base {
            Base::Whole(kind) => return Ok((kind, entry.size)),
            Base::Offset(_) | Base::Id(_) => self.delta_result_size(&entry)?,
        };
        for _ in 0..MAX_CHAIN {
            let next = match entry.base {
                Base::Whole(kind) => return Ok((kind, size)),
                Base::Offset(base) => base,
                Base::Id(oid) => match index.find(&oid) {
                    Some(base) => base,
                    None => {
                        return match resolve(&oid) {
                            Some((kind, _)) => Ok((kind, size)),
                            None => Err(corrupt("delta base object is missing")),
                        };
                    }
                },
            };
            entry = self.entry_at(next)?;
        }
        match entry.base {
            Base::Whole(kind) => Ok((kind, size)),
            Base::Offset(_) | Base::Id(_) => Err(corrupt("delta chain is too deep")),
        }
    }

    /// Reads the object at `offset`: its kind and its full content.
    ///
    /// Delta chains are resolved without recursion: the chain is collected down to its base and
    /// then applied from the base up. A base named by id is looked up in `index` (the index of
    /// this pack) first and otherwise through `resolve`, which answers for objects stored
    /// elsewhere; when it answers `None` the base is missing and the result is `Corrupt`.
    ///
    /// Fails with `TooLong` before inflating anything when the object's declared size exceeds
    /// `max_len`, and likewise when any delta or intermediate object of its chain does.
    pub fn read(
        &self,
        offset: u64,
        max_len: u64,
        index: &Index,
        resolve: &mut dyn FnMut(&[u8; 20]) -> Option<ReadResult>,
    ) -> Result<(Kind, Vec<u8>), PackError> {
        let mut entry = self.entry_at(offset)?;
        gate(entry.size, max_len)?;
        if let Base::Offset(_) | Base::Id(_) = entry.base {
            gate(self.delta_result_size(&entry)?, max_len)?;
        }
        let mut deltas: Vec<Entry> = Vec::new();
        let (kind, mut body) = loop {
            let next = match entry.base {
                Base::Whole(kind) => break (kind, self.inflate(&entry)?),
                Base::Offset(base) => base,
                Base::Id(oid) => {
                    if let Some(base) = index.find(&oid) {
                        base
                    } else {
                        deltas.push(entry);
                        match resolve(&oid) {
                            Some(found) => break found?,
                            None => return Err(corrupt("delta base object is missing")),
                        }
                    }
                }
            };
            if deltas.len() >= MAX_CHAIN {
                return Err(corrupt("delta chain is too deep"));
            }
            deltas.push(entry);
            entry = self.entry_at(next)?;
            gate(entry.size, max_len)?;
        };
        while let Some(delta) = deltas.pop() {
            let instructions = self.inflate(&delta)?;
            body = apply_delta(&body, &instructions, max_len)?;
        }
        Ok((kind, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const COMMIT: u8 = 1;
    const TREE: u8 = 2;
    const BLOB: u8 = 3;
    const TAG: u8 = 4;

    fn adler32(data: &[u8]) -> u32 {
        let (mut low, mut high) = (1u32, 0u32);
        for &byte in data {
            low = (low + u32::from(byte)) % 65521;
            high = (high + low) % 65521;
        }
        (high << 16) | low
    }

    /// A zlib stream of `empty` empty stored blocks and then the data in stored blocks.
    fn stored_padded(data: &[u8], empty: usize) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        for _ in 0..empty {
            out.extend_from_slice(&[0, 0, 0, 0xff, 0xff]);
        }
        let mut chunks = data.chunks(0xffff).peekable();
        if chunks.peek().is_none() {
            out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
        }
        while let Some(chunk) = chunks.next() {
            let len = u16::try_from(chunk.len()).unwrap();
            out.push(u8::from(chunks.peek().is_none()));
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        out.extend_from_slice(&adler32(data).to_be_bytes());
        out
    }

    fn stored(data: &[u8]) -> Vec<u8> {
        stored_padded(data, 0)
    }

    fn entry_head(kind: u8, size: u64) -> Vec<u8> {
        let mut rest = size >> 4;
        let mut out = vec![(kind << 4) | u8::try_from(size & 15).unwrap()];
        while rest > 0 {
            *out.last_mut().unwrap() |= 0x80;
            out.push(u8::try_from(rest & 0x7f).unwrap());
            rest >>= 7;
        }
        out
    }

    fn distance_bytes(distance: u64) -> Vec<u8> {
        let mut rest = distance;
        let mut out = vec![u8::try_from(rest & 0x7f).unwrap()];
        rest >>= 7;
        while rest > 0 {
            rest -= 1;
            out.push(0x80 | u8::try_from(rest & 0x7f).unwrap());
            rest >>= 7;
        }
        out.reverse();
        out
    }

    fn varint(value: u64) -> Vec<u8> {
        let mut rest = value;
        let mut out = Vec::new();
        loop {
            let byte = u8::try_from(rest & 0x7f).unwrap();
            rest >>= 7;
            if rest == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    /// A copy instruction with all four offset bytes and all three length bytes written out.
    fn copy(from: u32, len: u32) -> Vec<u8> {
        let mut out = vec![0xff];
        out.extend_from_slice(&from.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes()[..3]);
        out
    }

    fn insert(data: &[u8]) -> Vec<u8> {
        let mut out = vec![u8::try_from(data.len()).unwrap()];
        out.extend_from_slice(data);
        out
    }

    fn delta(base: u64, result: u64, instructions: &[Vec<u8>]) -> Vec<u8> {
        let mut out = varint(base);
        out.extend(varint(result));
        for instruction in instructions {
            out.extend_from_slice(instruction);
        }
        out
    }

    /// A delta that reproduces a base of `len` bytes unchanged.
    fn same(len: u32) -> Vec<u8> {
        delta(u64::from(len), u64::from(len), &[copy(0, len)])
    }

    struct Builder {
        bytes: Vec<u8>,
        count: u32,
    }

    impl Builder {
        fn new() -> Builder {
            Builder {
                bytes: b"PACK\0\0\0\x02\0\0\0\0".to_vec(),
                count: 0,
            }
        }

        fn raw(&mut self, entry: &[u8]) -> u64 {
            let offset = self.bytes.len() as u64;
            self.bytes.extend_from_slice(entry);
            self.count += 1;
            offset
        }

        fn whole(&mut self, kind: u8, data: &[u8]) -> u64 {
            let mut entry = entry_head(kind, data.len() as u64);
            entry.extend(stored(data));
            self.raw(&entry)
        }

        fn ofs(&mut self, base: u64, delta: &[u8]) -> u64 {
            let mut entry = entry_head(6, delta.len() as u64);
            entry.extend(distance_bytes(self.bytes.len() as u64 - base));
            entry.extend(stored(delta));
            self.raw(&entry)
        }

        fn by_id(&mut self, base: &[u8; 20], delta: &[u8]) -> u64 {
            let mut entry = entry_head(7, delta.len() as u64);
            entry.extend_from_slice(base);
            entry.extend(stored(delta));
            self.raw(&entry)
        }

        fn finish(mut self) -> Vec<u8> {
            self.bytes[8..12].copy_from_slice(&self.count.to_be_bytes());
            self.bytes.extend_from_slice(&[0u8; 20]);
            self.bytes
        }
    }

    struct Temp {
        path: PathBuf,
    }

    impl Temp {
        fn new(name: &str, bytes: &[u8]) -> Temp {
            let file = format!("swarmops-git-pack-{}-{name}.pack", std::process::id());
            let path = std::env::temp_dir().join(file);
            std::fs::write(&path, bytes).unwrap();
            Temp { path }
        }

        fn open(&self) -> Pack {
            Pack::open(&self.path).unwrap()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn oid(first: u8, fill: u8) -> [u8; 20] {
        let mut out = [fill; 20];
        out[0] = first;
        out
    }

    fn fanout_of(entries: &[([u8; 20], u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        for bucket in 0..=255u8 {
            let below = entries.iter().filter(|(id, _)| id[0] <= bucket).count();
            out.extend_from_slice(&u32::try_from(below).unwrap().to_be_bytes());
        }
        out
    }

    fn idx_v2(entries: &[([u8; 20], u64)]) -> Vec<u8> {
        let mut entries = entries.to_vec();
        entries.sort_unstable();
        let mut out = vec![0xff, b't', b'O', b'c', 0, 0, 0, 2];
        out.extend(fanout_of(&entries));
        for (id, _) in &entries {
            out.extend_from_slice(id);
        }
        out.extend(std::iter::repeat_n(0u8, entries.len() * 4));
        let mut wide = Vec::new();
        for (_, offset) in &entries {
            match u32::try_from(*offset) {
                Ok(narrow) if narrow < 0x8000_0000 => out.extend_from_slice(&narrow.to_be_bytes()),
                _ => {
                    let slot = u32::try_from(wide.len() / 8).unwrap();
                    out.extend_from_slice(&(0x8000_0000 | slot).to_be_bytes());
                    wide.extend_from_slice(&offset.to_be_bytes());
                }
            }
        }
        out.extend(wide);
        out.extend_from_slice(&[0u8; 40]);
        out
    }

    fn idx_v1(entries: &[([u8; 20], u32)]) -> Vec<u8> {
        let mut entries = entries.to_vec();
        entries.sort_unstable();
        let wide: Vec<([u8; 20], u64)> = entries
            .iter()
            .map(|(id, at)| (*id, u64::from(*at)))
            .collect();
        let mut out = fanout_of(&wide);
        for (id, offset) in &entries {
            out.extend_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(id);
        }
        out.extend_from_slice(&[0u8; 40]);
        out
    }

    fn empty_index() -> Index {
        Index::parse(idx_v2(&[])).unwrap()
    }

    fn read_all(pack: &Pack, index: &Index, offset: u64) -> Result<(Kind, Vec<u8>), PackError> {
        pack.read(offset, u64::MAX, index, &mut |_| None)
    }

    fn head(pack: &Pack, index: &Index, offset: u64) -> Result<(Kind, u64), PackError> {
        pack.header(offset, index, &mut |_| None)
    }

    fn assert_corrupt<T: fmt::Debug>(result: Result<T, PackError>, needle: &str) {
        match result {
            Err(PackError::Corrupt(what)) => {
                assert!(what.contains(needle), "{what:?} lacks {needle:?}");
            }
            other => panic!("expected Corrupt({needle:?}), got {other:?}"),
        }
    }

    fn put32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }

    #[test]
    fn index_v2_finds_every_id() {
        let entries = [
            (oid(0xff, 9), 0x1_2345_6789u64),
            (oid(0, 2), 100),
            (oid(0, 1), 12),
            (oid(0x7f, 3), 0x7fff_ffff),
            (oid(0x7f, 4), 0x8000_0000),
        ];
        let index = Index::parse(idx_v2(&entries)).unwrap();
        assert_eq!(index.len(), 5);
        assert!(!index.is_empty());
        for (id, offset) in &entries {
            assert_eq!(index.find(id), Some(*offset));
        }
        assert_eq!(index.find(&oid(0, 3)), None);
        assert_eq!(index.find(&oid(0x80, 3)), None);
        assert_eq!(index.find(&oid(0xff, 8)), None);
        let listed: Vec<[u8; 20]> = index.oids().collect();
        assert_eq!(
            listed,
            vec![
                oid(0, 1),
                oid(0, 2),
                oid(0x7f, 3),
                oid(0x7f, 4),
                oid(0xff, 9)
            ]
        );
        assert_eq!(index.oid_at(4), Some(oid(0xff, 9)));
        assert_eq!(index.offset_at(4), Some(0x1_2345_6789));
        assert_eq!(index.oid_at(5), None);
        assert_eq!(index.offset_at(5), None);
    }

    #[test]
    fn index_v1_finds_every_id() {
        let entries = [
            (oid(0xfe, 9), 0xffff_fff0u32),
            (oid(1, 2), 100),
            (oid(1, 1), 12),
        ];
        let index = Index::parse(idx_v1(&entries)).unwrap();
        assert_eq!(index.len(), 3);
        for (id, offset) in &entries {
            assert_eq!(index.find(id), Some(u64::from(*offset)));
        }
        assert_eq!(index.find(&oid(0, 0)), None);
        assert_eq!(index.find(&oid(0xff, 0)), None);
        let listed: Vec<[u8; 20]> = index.oids().collect();
        assert_eq!(listed, vec![oid(1, 1), oid(1, 2), oid(0xfe, 9)]);
    }

    #[test]
    fn index_without_objects() {
        for bytes in [idx_v2(&[]), idx_v1(&[])] {
            let index = Index::parse(bytes).unwrap();
            assert!(index.is_empty());
            assert_eq!(index.find(&oid(0, 0)), None);
            assert_eq!(index.oids().count(), 0);
        }
    }

    #[test]
    fn index_rejects_bad_framing() {
        let good = idx_v2(&[(oid(0x10, 1), 12), (oid(0x20, 2), 40)]);
        let mut version = good.clone();
        put32(&mut version, 4, 3);
        assert_corrupt(Index::parse(version), "version");
        assert_corrupt(Index::parse(good[..100].to_vec()), "too short");
        assert_corrupt(Index::parse(Vec::new()), "too short");
        let mut longer = good.clone();
        longer.extend_from_slice(&[0; 4]);
        assert_corrupt(Index::parse(longer), "size");
        let mut too_wide = good.clone();
        too_wide.extend_from_slice(&[0; 24]);
        assert_corrupt(Index::parse(too_wide), "size");
        let mut count = good.clone();
        put32(&mut count, 8 + 255 * 4, 3);
        assert_corrupt(Index::parse(count), "too short");
        let mut huge = good;
        put32(&mut huge, 8 + 255 * 4, u32::MAX);
        assert_corrupt(Index::parse(huge), "object count");
        let mut legacy = idx_v1(&[(oid(1, 1), 12)]);
        legacy.push(0);
        assert_corrupt(Index::parse(legacy), "size");
    }

    #[test]
    fn index_rejects_bad_tables() {
        let good = idx_v2(&[(oid(0x10, 1), 12), (oid(0x10, 2), 40), (oid(0x20, 2), 80)]);
        let mut dips = good.clone();
        put32(&mut dips, 8 + 0x15 * 4, 0);
        assert_corrupt(Index::parse(dips), "monotonic");
        let mut beyond = good.clone();
        put32(&mut beyond, 8 + 0x30 * 4, 9);
        assert_corrupt(Index::parse(beyond), "monotonic");
        let mut short = good.clone();
        for bucket in 0x20..255 {
            put32(&mut short, 8 + bucket * 4, 2);
        }
        assert_corrupt(Index::parse(short), "bucket");
        let mut unsorted = good.clone();
        unsorted[1032 + 1] = 7;
        assert_corrupt(Index::parse(unsorted), "sorted");
        let mut misplaced = good.clone();
        misplaced[1032 + 40] = 0x21;
        assert_corrupt(Index::parse(misplaced), "bucket");
        let mut dangling = good;
        put32(&mut dangling, 1032 + 3 * 24, 0x8000_0000);
        assert_corrupt(Index::parse(dangling), "64-bit");
        let mut legacy = idx_v1(&[(oid(1, 2), 12), (oid(1, 3), 40)]);
        legacy[1024 + 4 + 1] = 9;
        assert_corrupt(Index::parse(legacy), "sorted");
    }

    #[test]
    fn open_checks_the_file() {
        let good = Temp::new("open-good", &Builder::new().finish());
        assert_eq!(good.open().object_count(), 0);
        let mut three = Builder::new();
        three.whole(BLOB, b"x");
        let mut bytes = three.finish();
        bytes[7] = 3;
        let third = Temp::new("open-v3", &bytes);
        assert_eq!(third.open().object_count(), 1);
        bytes[7] = 4;
        let fourth = Temp::new("open-v4", &bytes);
        assert_corrupt(Pack::open(&fourth.path), "version");
        bytes[0] = b'p';
        let magic = Temp::new("open-magic", &bytes);
        assert_corrupt(Pack::open(&magic.path), "PACK");
        let short = Temp::new("open-short", b"PACK\0\0\0\x02\0\0\0\0");
        assert_corrupt(Pack::open(&short.path), "too short");
        let missing = std::env::temp_dir().join("swarmops-git-pack-no-such-file.pack");
        assert!(matches!(Pack::open(&missing), Err(PackError::Io(_))));
        assert!(matches!(
            Pack::open(&std::env::temp_dir()),
            Err(PackError::Io(_))
        ));
    }

    #[test]
    fn whole_objects_of_every_kind() {
        let mut builder = Builder::new();
        let big = vec![b'z'; 70_000];
        let commit = builder.whole(COMMIT, b"tree 1234\n\nmessage\n");
        let tree = builder.whole(TREE, b"100644 a\0aaaaaaaaaaaaaaaaaaaa");
        let blob = builder.whole(BLOB, &big);
        let empty = builder.whole(BLOB, b"");
        let tag = builder.whole(TAG, b"object 1234\n");
        let temp = Temp::new("whole", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        assert_eq!(pack.object_count(), 5);
        assert_eq!(
            read_all(&pack, &index, commit),
            Ok((Kind::Commit, b"tree 1234\n\nmessage\n".to_vec()))
        );
        assert_eq!(head(&pack, &index, commit), Ok((Kind::Commit, 19)));
        assert_eq!(read_all(&pack, &index, tree).unwrap().0, Kind::Tree);
        assert_eq!(read_all(&pack, &index, blob), Ok((Kind::Blob, big)));
        assert_eq!(head(&pack, &index, blob), Ok((Kind::Blob, 70_000)));
        assert_eq!(read_all(&pack, &index, empty), Ok((Kind::Blob, Vec::new())));
        assert_eq!(head(&pack, &index, empty), Ok((Kind::Blob, 0)));
        assert_eq!(
            read_all(&pack, &index, tag),
            Ok((Kind::Tag, b"object 1234\n".to_vec()))
        );
        assert_eq!(head(&pack, &index, tag), Ok((Kind::Tag, 12)));
    }

    #[test]
    fn offset_deltas_and_chains() {
        let mut builder = Builder::new();
        let base = builder.whole(TREE, b"hello world, hello pack");
        let first = builder.ofs(
            base,
            &delta(23, 16, &[copy(0, 6), insert(b"there"), copy(18, 5)]),
        );
        let second = builder.ofs(
            first,
            &delta(16, 22, &[copy(6, 10), insert(b"; "), copy(0, 10)]),
        );
        let third = builder.ofs(second, &delta(22, 3, &[insert(b"end")]));
        let temp = Temp::new("ofs", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        assert_eq!(
            read_all(&pack, &index, first),
            Ok((Kind::Tree, b"hello there pack".to_vec()))
        );
        assert_eq!(head(&pack, &index, first), Ok((Kind::Tree, 16)));
        assert_eq!(
            read_all(&pack, &index, second),
            Ok((Kind::Tree, b"there pack; hello ther".to_vec()))
        );
        assert_eq!(head(&pack, &index, second), Ok((Kind::Tree, 22)));
        assert_eq!(
            read_all(&pack, &index, third),
            Ok((Kind::Tree, b"end".to_vec()))
        );
        assert_eq!(head(&pack, &index, third), Ok((Kind::Tree, 3)));
    }

    #[test]
    fn id_deltas_inside_the_pack() {
        let mut builder = Builder::new();
        let early = builder.by_id(&oid(5, 5), &delta(4, 8, &[copy(0, 4), copy(0, 4)]));
        let base = builder.whole(COMMIT, b"abcd");
        let late = builder.by_id(&oid(5, 6), &delta(8, 2, &[copy(3, 2)]));
        let temp = Temp::new("ref", &builder.finish());
        let pack = temp.open();
        let index = Index::parse(idx_v2(&[
            (oid(5, 5), base),
            (oid(5, 6), early),
            (oid(5, 7), late),
        ]))
        .unwrap();
        assert_eq!(
            read_all(&pack, &index, early),
            Ok((Kind::Commit, b"abcdabcd".to_vec()))
        );
        assert_eq!(head(&pack, &index, early), Ok((Kind::Commit, 8)));
        assert_eq!(
            read_all(&pack, &index, late),
            Ok((Kind::Commit, b"da".to_vec()))
        );
        assert_eq!(head(&pack, &index, late), Ok((Kind::Commit, 2)));
        let narrow = |offset: u64| u32::try_from(offset).unwrap();
        let legacy = Index::parse(idx_v1(&[
            (oid(5, 5), narrow(base)),
            (oid(5, 6), narrow(early)),
        ]))
        .unwrap();
        assert_eq!(
            read_all(&pack, &legacy, late),
            Ok((Kind::Commit, b"da".to_vec()))
        );
    }

    #[test]
    fn id_deltas_with_a_base_elsewhere() {
        let mut builder = Builder::new();
        let thin = builder.by_id(&oid(9, 9), &delta(6, 9, &[copy(0, 6), insert(b"!!!")]));
        let above = builder.ofs(thin, &delta(9, 4, &[copy(5, 4)]));
        let temp = Temp::new("thin", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        let mut asked = Vec::new();
        let mut elsewhere = |id: &[u8; 20]| {
            asked.push(*id);
            Some(Ok((Kind::Tag, b"abcdef".to_vec())))
        };
        assert_eq!(
            pack.read(above, 100, &index, &mut elsewhere),
            Ok((Kind::Tag, b"f!!!".to_vec()))
        );
        assert_eq!(asked, vec![oid(9, 9)]);
        assert_eq!(
            pack.header(above, &index, &mut |_| Some((Kind::Tag, 6))),
            Ok((Kind::Tag, 4))
        );
        assert_eq!(
            pack.header(thin, &index, &mut |_| Some((Kind::Blob, 6))),
            Ok((Kind::Blob, 9))
        );
        assert_corrupt(read_all(&pack, &index, above), "missing");
        assert_corrupt(head(&pack, &index, thin), "missing");
        let failed = pack.read(thin, 100, &index, &mut |_| {
            Some(Err(PackError::Io("gone".to_owned())))
        });
        assert_eq!(failed, Err(PackError::Io("gone".to_owned())));
        let wrong = pack.read(thin, 100, &index, &mut |_| {
            Some(Ok((Kind::Blob, b"abc".to_vec())))
        });
        assert_corrupt(wrong, "another size");
    }

    #[test]
    fn entry_headers_are_validated() {
        assert_corrupt(parse_entry(&[0x05, 0, 0], 12), "invalid object type");
        assert_corrupt(parse_entry(&[0x55, 0, 0], 12), "invalid object type");
        assert_corrupt(parse_entry(&[], 12), "cut short");
        assert_corrupt(parse_entry(&[0xb5], 12), "cut short");
        assert_corrupt(parse_entry(&[0x70, 1, 2, 3], 12), "cut short");
        assert_corrupt(parse_entry(&[0x60], 12), "cut short");
        let mut greatest = vec![0xbf];
        greatest.extend_from_slice(&[0xff; 8]);
        greatest.push(0x0f);
        let parsed = parse_entry(&greatest, 12).unwrap();
        assert_eq!(
            (parsed.base, parsed.size, parsed.data),
            (Base::Whole(Kind::Blob), u64::MAX, 22)
        );
        *greatest.last_mut().unwrap() = 0x1f;
        assert_corrupt(parse_entry(&greatest, 12), "size overflows");
        assert_corrupt(parse_entry(&[0xbf; 32], 12), "size overflows");
        assert_corrupt(parse_entry(&[0x60, 0], 100), "not before");
        assert_corrupt(parse_entry(&[0x60, 101], 100), "not before");
        assert_eq!(
            parse_entry(&[0x60, 100], 100).unwrap().base,
            Base::Offset(0)
        );
        assert_eq!(
            parse_entry(&[0x60, 0x80, 0], 500).unwrap().base,
            Base::Offset(500 - 128)
        );
        let mut far = vec![0x60];
        far.extend_from_slice(&[0xff; 20]);
        assert_corrupt(parse_entry(&far, u64::MAX), "distance overflows");
        assert_eq!(distance_bytes(128), vec![0x80, 0]);
    }

    #[test]
    fn offsets_outside_the_pack_are_rejected() {
        let mut builder = Builder::new();
        let blob = builder.whole(BLOB, b"abc");
        let mut entry = entry_head(6, 5);
        entry.extend(distance_bytes(builder.bytes.len() as u64 - 4));
        entry.extend(stored(&same(3)));
        let into_header = builder.raw(&entry);
        let bytes = builder.finish();
        let end = bytes.len() as u64 - 20;
        let temp = Temp::new("range", &bytes);
        let (pack, index) = (temp.open(), empty_index());
        assert!(read_all(&pack, &index, blob).is_ok());
        for offset in [0, 11, end, end + 5, u64::MAX] {
            assert_corrupt(read_all(&pack, &index, offset), "outside the pack");
            assert_corrupt(head(&pack, &index, offset), "outside the pack");
        }
        assert_corrupt(read_all(&pack, &index, into_header), "pack header");
        let dangling = Index::parse(idx_v2(&[(oid(1, 1), end + 100)])).unwrap();
        let mut builder = Builder::new();
        let lost = builder.by_id(&oid(1, 1), &same(3));
        let temp = Temp::new("range-ref", &builder.finish());
        assert_corrupt(read_all(&temp.open(), &dangling, lost), "outside the pack");
        assert_corrupt(head(&temp.open(), &dangling, lost), "outside the pack");
    }

    #[test]
    fn damaged_streams_are_rejected() {
        let mut builder = Builder::new();
        let mut checksum = entry_head(BLOB, 4);
        checksum.extend(stored(b"abcd"));
        *checksum.last_mut().unwrap() ^= 1;
        let checksum = builder.raw(&checksum);
        let mut longer = entry_head(BLOB, 5);
        longer.extend(stored(b"abcd"));
        let longer = builder.raw(&longer);
        let mut shorter = entry_head(BLOB, 3);
        shorter.extend(stored(b"abcd"));
        let shorter = builder.raw(&shorter);
        let mut garbage = entry_head(BLOB, 3);
        garbage.extend_from_slice(&[0x12, 0x34, 0x56, 0x78, 0x9a]);
        let garbage = builder.raw(&garbage);
        let mut cut = entry_head(BLOB, 4);
        cut.extend_from_slice(&stored(b"abcd")[..8]);
        let cut = builder.raw(&cut);
        let temp = Temp::new("damaged", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        assert_corrupt(read_all(&pack, &index, checksum), "zlib");
        assert_corrupt(
            read_all(&pack, &index, longer),
            "less than its declared size",
        );
        assert_corrupt(read_all(&pack, &index, shorter), "zlib");
        assert_corrupt(read_all(&pack, &index, garbage), "zlib");
        assert_corrupt(read_all(&pack, &index, cut), "zlib");
        assert_eq!(head(&pack, &index, cut), Ok((Kind::Blob, 4)));
    }

    #[test]
    fn deltas_are_validated() {
        let base = b"0123456789";
        let ok = apply_delta(base, &delta(10, 5, &[copy(2, 3), insert(b"ab")]), 5);
        assert_eq!(ok, Ok(b"234ab".to_vec()));
        assert_eq!(apply_delta(base, &delta(10, 0, &[]), 0), Ok(Vec::new()));
        assert_eq!(
            apply_delta(base, &[10, 2, 0x91, 4, 2], 9),
            Ok(b"45".to_vec())
        );
        assert_corrupt(
            apply_delta(base, &delta(9, 3, &[copy(0, 3)]), 99),
            "another size",
        );
        assert_corrupt(
            apply_delta(base, &delta(10, 4, &[copy(0, 3)]), 99),
            "less than",
        );
        assert_corrupt(
            apply_delta(base, &delta(10, 2, &[copy(0, 3)]), 99),
            "more than",
        );
        assert_corrupt(
            apply_delta(base, &delta(10, 2, &[insert(b"abc")]), 99),
            "more than",
        );
        assert_corrupt(
            apply_delta(base, &delta(10, 3, &[copy(8, 3)]), 99),
            "outside its base",
        );
        assert_corrupt(
            apply_delta(base, &delta(10, 3, &[copy(u32::MAX, 3)]), 99),
            "outside its base",
        );
        assert_corrupt(apply_delta(base, &[10, 3, 0x80], 99), "outside its base");
        assert_corrupt(apply_delta(base, &delta(10, 3, &[vec![0]]), 99), "reserved");
        assert_corrupt(
            apply_delta(base, &[10, 3, 3, b'a'], 99),
            "insert instruction is cut short",
        );
        assert_corrupt(
            apply_delta(base, &[10, 3, 0x93, 1], 99),
            "copy instruction is cut short",
        );
        assert_corrupt(apply_delta(base, &[10], 99), "header is cut short");
        assert_corrupt(apply_delta(base, &[0x8a], 99), "header is cut short");
        assert_corrupt(apply_delta(base, &[0xff; 12], 99), "size overflows");
        let too_long = apply_delta(base, &delta(10, 6, &[copy(0, 6)]), 5);
        assert_eq!(too_long, Err(PackError::TooLong { size: 6, max: 5 }));
        let wide = vec![7u8; 0x1_0000];
        assert_eq!(
            apply_delta(&wide, &[0x80, 0x80, 4, 0x80, 0x80, 4, 0x80], u64::MAX),
            Ok(wide.clone())
        );
    }

    #[test]
    fn a_damaged_delta_in_a_pack_is_rejected() {
        let mut builder = Builder::new();
        let base = builder.whole(BLOB, b"0123456789");
        let outside = builder.ofs(base, &delta(10, 3, &[copy(9, 3)]));
        let reserved = builder.ofs(base, &delta(10, 3, &[vec![0]]));
        let headless = builder.ofs(base, &[10]);
        let temp = Temp::new("bad-delta", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        assert_corrupt(read_all(&pack, &index, outside), "outside its base");
        assert_eq!(head(&pack, &index, outside), Ok((Kind::Blob, 3)));
        assert_corrupt(read_all(&pack, &index, reserved), "reserved");
        assert_corrupt(read_all(&pack, &index, headless), "header is cut short");
        assert_corrupt(head(&pack, &index, headless), "header is cut short");
    }

    #[test]
    fn chains_are_capped() {
        let mut builder = Builder::new();
        let mut offsets = vec![builder.whole(TAG, b"abc")];
        for _ in 0..=MAX_CHAIN {
            let last = *offsets.last().unwrap();
            offsets.push(builder.ofs(last, &same(3)));
        }
        let temp = Temp::new("deep", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        let deepest_allowed = offsets[MAX_CHAIN];
        assert_eq!(
            read_all(&pack, &index, deepest_allowed),
            Ok((Kind::Tag, b"abc".to_vec()))
        );
        assert_eq!(head(&pack, &index, deepest_allowed), Ok((Kind::Tag, 3)));
        let too_deep = offsets[MAX_CHAIN + 1];
        assert_corrupt(read_all(&pack, &index, too_deep), "too deep");
        assert_corrupt(head(&pack, &index, too_deep), "too deep");
    }

    #[test]
    fn cycles_of_id_deltas_end() {
        let mut builder = Builder::new();
        let one = builder.by_id(&oid(2, 2), &same(3));
        let two = builder.by_id(&oid(1, 1), &same(3));
        let own = builder.by_id(&oid(3, 3), &same(3));
        let temp = Temp::new("cycle", &builder.finish());
        let pack = temp.open();
        let index = Index::parse(idx_v2(&[
            (oid(1, 1), one),
            (oid(2, 2), two),
            (oid(3, 3), own),
        ]))
        .unwrap();
        for offset in [one, two, own] {
            assert_corrupt(read_all(&pack, &index, offset), "too deep");
            assert_corrupt(head(&pack, &index, offset), "too deep");
        }
    }

    #[test]
    fn sizes_are_gated_before_inflating() {
        let mut builder = Builder::new();
        let blob = builder.whole(BLOB, &[b'a'; 100]);
        let grows = builder.ofs(
            blob,
            &delta(100, 300, &[copy(0, 100), copy(0, 100), copy(0, 100)]),
        );
        let shrinks = builder.ofs(grows, &delta(300, 2, &[copy(0, 2)]));
        let mut liar = entry_head(BLOB, 1 << 40);
        liar.extend(stored(b"abcd"));
        let liar = builder.raw(&liar);
        let temp = Temp::new("gates", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        let read = |offset: u64, max: u64| pack.read(offset, max, &index, &mut |_| None);
        assert_eq!(
            read(blob, 99),
            Err(PackError::TooLong { size: 100, max: 99 })
        );
        assert_eq!(read(blob, 100).unwrap().1.len(), 100);
        assert_eq!(
            read(grows, 299),
            Err(PackError::TooLong {
                size: 300,
                max: 299
            })
        );
        assert_eq!(read(grows, 300).unwrap().1.len(), 300);
        assert_eq!(
            read(shrinks, 299),
            Err(PackError::TooLong {
                size: 300,
                max: 299
            })
        );
        assert_eq!(read(shrinks, 300), Ok((Kind::Blob, b"aa".to_vec())));
        assert_eq!(
            read(liar, 1 << 39),
            Err(PackError::TooLong {
                size: 1 << 40,
                max: 1 << 39
            })
        );
        assert_corrupt(read(liar, u64::MAX), "rest of the pack");
        assert_eq!(head(&pack, &index, liar), Ok((Kind::Blob, 1 << 40)));
    }

    #[test]
    fn long_compressed_data_is_read_in_growing_windows() {
        let mut builder = Builder::new();
        let mut padded = entry_head(BLOB, 4);
        padded.extend(stored_padded(b"abcd", 3000));
        let padded = builder.raw(&padded);
        let instructions = delta(4, 2, &[copy(1, 2)]);
        let mut slow = entry_head(6, instructions.len() as u64);
        slow.extend(distance_bytes(builder.bytes.len() as u64 - padded));
        slow.extend(stored_padded(&instructions, 3000));
        let slow = builder.raw(&slow);
        let mut endless = entry_head(BLOB, 4);
        endless.extend(stored_padded(b"abcd", 20_000));
        let endless = builder.raw(&endless);
        let temp = Temp::new("windows", &builder.finish());
        let (pack, index) = (temp.open(), empty_index());
        assert_eq!(
            read_all(&pack, &index, padded),
            Ok((Kind::Blob, b"abcd".to_vec()))
        );
        assert_eq!(head(&pack, &index, slow), Ok((Kind::Blob, 2)));
        assert_eq!(
            read_all(&pack, &index, slow),
            Ok((Kind::Blob, b"bc".to_vec()))
        );
        assert_corrupt(read_all(&pack, &index, endless), "cut short");
    }

    #[test]
    fn errors_describe_themselves() {
        assert_eq!(corrupt("x").to_string(), "corrupt pack data: x");
        assert_eq!(
            PackError::Io("y".to_owned()).to_string(),
            "pack i/o failure: y"
        );
        let long = PackError::TooLong { size: 9, max: 8 };
        assert_eq!(
            long.to_string(),
            "packed object of 9 bytes exceeds the limit of 8 bytes"
        );
        let boxed: Box<dyn std::error::Error> = Box::new(long);
        assert!(boxed.source().is_none());
    }
}
