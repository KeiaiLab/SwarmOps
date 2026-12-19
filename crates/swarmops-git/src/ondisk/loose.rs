//! git's loose objects: one file to an object, `objects/<2 hex>/<38 hex>`, that holds the zlib
//! stream of `<kind> <length>\0` and the object's bytes.
//!
//! Nothing here checks an object's bytes against its id: the caller hashes what it reads.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::pack::Kind;
use super::zlib::{self, ZlibError};

/// The most bytes a loose object's header takes: a kind, a space, a length of at most 20 digits
/// and the NUL.
const MAX_HEADER: usize = 32;

/// How many bytes of a loose file are read to see its header.
const HEADER_WINDOW: u64 = 4096;

/// Why a loose object did not read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LooseError {
    /// The file's bytes are no loose object: they do not inflate, or the header is malformed,
    /// or the length it states is not the length that follows.
    Corrupt(String),
    /// The filesystem refused the read.
    Io(String),
}

impl fmt::Display for LooseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LooseError::Corrupt(reason) => write!(f, "the loose object is damaged: {reason}"),
            LooseError::Io(reason) => write!(f, "the loose object does not read: {reason}"),
        }
    }
}

impl std::error::Error for LooseError {}

/// The file of the object `oid` in the object directory `objects`.
pub fn path(objects: &Path, oid: &[u8; 20]) -> PathBuf {
    let mut dir = String::with_capacity(2);
    let mut name = String::with_capacity(38);
    for (at, byte) in oid.iter().enumerate() {
        let hex = if at == 0 { &mut dir } else { &mut name };
        for nibble in [byte >> 4, byte & 0x0f] {
            hex.push(char::from(b"0123456789abcdef"[usize::from(nibble)]));
        }
    }
    objects.join(dir).join(name)
}

/// The header git writes before the bytes of an object of `kind` that is `len` bytes long:
/// `<kind> <len>\0`.
pub fn header_bytes(kind: Kind, len: u64) -> Vec<u8> {
    let name = match kind {
        Kind::Commit => "commit",
        Kind::Tree => "tree",
        Kind::Blob => "blob",
        Kind::Tag => "tag",
    };
    format!("{name} {len}\0").into_bytes()
}

/// The kind and the length a loose object's inflated bytes state at their start, and how many
/// bytes that header takes, its NUL included.
fn parse_header(inflated: &[u8]) -> Result<(Kind, u64, usize), LooseError> {
    let malformed = || LooseError::Corrupt("its header is not '<kind> <length>\\0'".to_owned());
    let head = &inflated[..inflated.len().min(MAX_HEADER)];
    let nul = head
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(malformed)?;
    let space = head[..nul]
        .iter()
        .position(|&byte| byte == b' ')
        .ok_or_else(malformed)?;
    let kind = match &head[..space] {
        b"commit" => Kind::Commit,
        b"tree" => Kind::Tree,
        b"blob" => Kind::Blob,
        b"tag" => Kind::Tag,
        _ => return Err(malformed()),
    };
    let digits = &head[space + 1..nul];
    if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') {
        return Err(malformed());
    }
    let mut len = 0u64;
    for &digit in digits {
        if !digit.is_ascii_digit() {
            return Err(malformed());
        }
        len = len
            .checked_mul(10)
            .and_then(|len| len.checked_add(u64::from(digit - b'0')))
            .ok_or_else(malformed)?;
    }
    Ok((kind, len, nul + 1))
}

fn inflating(error: &ZlibError) -> LooseError {
    LooseError::Corrupt(format!("it does not inflate: {error}"))
}

fn reading(file: &Path, error: &io::Error) -> LooseError {
    LooseError::Io(format!("{}: {error}", file.display()))
}

/// Whether `file` is a regular file. One that is not there, or that is a directory, a FIFO or
/// anything else that is no regular file, is no loose object: opening a FIFO would block.
fn is_regular(file: &Path) -> Result<bool, LooseError> {
    match fs::metadata(file) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(reading(file, &error)),
    }
}

/// The kind and the length the loose object in `file` states, read from the start of the file
/// alone. `None` when there is no such regular file.
pub fn header(file: &Path) -> Result<Option<(Kind, u64)>, LooseError> {
    if !is_regular(file)? {
        return Ok(None);
    }
    let opened = match File::open(file) {
        Ok(opened) => opened,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(reading(file, &error)),
    };
    let mut start = Vec::new();
    opened
        .take(HEADER_WINDOW)
        .read_to_end(&mut start)
        .map_err(|error| reading(file, &error))?;
    let head = zlib::inflate_head(&start, MAX_HEADER).map_err(|error| inflating(&error))?;
    let (kind, len, _) = parse_header(&head)?;
    Ok(Some((kind, len)))
}

/// The kind and the bytes of the loose object in `file`, without its header. `None` when there
/// is no such regular file. The bytes are as many as the header states, or the object is
/// [`LooseError::Corrupt`]: nothing past that length is inflated. A stream cut after its last
/// byte of data, in its checksum, still reads: the bytes are the caller's to hash. One whose
/// checksum is there and wrong is corrupt.
pub fn read(file: &Path) -> Result<Option<(Kind, Vec<u8>)>, LooseError> {
    if !is_regular(file)? {
        return Ok(None);
    }
    let deflated = match fs::read(file) {
        Ok(deflated) => deflated,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(reading(file, &error)),
    };
    let head = zlib::inflate_head(&deflated, MAX_HEADER).map_err(|error| inflating(&error))?;
    let (kind, len, header_len) = parse_header(&head)?;
    let whole = usize::try_from(len)
        .ok()
        .and_then(|len| len.checked_add(header_len))
        .ok_or_else(|| LooseError::Corrupt(format!("it states a length of {len} bytes")))?;
    let mut bytes = match zlib::inflate(&deflated, whole) {
        Ok(inflated) => inflated.bytes,
        Err(ZlibError::TooLong) => {
            return Err(LooseError::Corrupt(format!(
                "it is longer than the {len} bytes its header states"
            )));
        }
        // A stream cut after its data, in its checksum, still holds the object when it holds
        // every byte the header states: the caller's hash decides, as it does for every read.
        Err(ZlibError::Truncated) => {
            zlib::inflate_head(&deflated, whole).map_err(|error| inflating(&error))?
        }
        Err(error) => return Err(inflating(&error)),
    };
    if bytes.len() != whole {
        return Err(LooseError::Corrupt(format!(
            "it is {} bytes long, and its header states {len}",
            bytes.len().saturating_sub(header_len)
        )));
    }
    bytes.drain(..header_len);
    Ok(Some((kind, bytes)))
}

/// Numbers the temporary files of this process.
static TEMPORARY: AtomicU64 = AtomicU64::new(0);

/// Writes the object `oid`, of `kind` and `bytes`, as a loose file of the object directory
/// `objects`, as git does: deflated into a temporary file there, made read-only, and renamed
/// into its fan-out directory, which is made when it is missing. A file already there is
/// replaced. Nothing is synced.
pub fn write(objects: &Path, oid: &[u8; 20], kind: Kind, bytes: &[u8]) -> io::Result<()> {
    let mut object = header_bytes(kind, u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    object.extend_from_slice(bytes);
    let deflated = zlib::deflate(&object);
    drop(object);

    // 1. The temporary file, under a name no other writer takes.
    let (temporary, mut file) = loop {
        let number = TEMPORARY.fetch_add(1, Ordering::Relaxed);
        let name = format!("tmp_obj_{}_{number}", std::process::id());
        let temporary = objects.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };

    // 2. Its bytes, and its place.
    let placed = (|| {
        file.write_all(&deflated)?;
        let mut permissions = file.metadata()?.permissions();
        permissions.set_readonly(true);
        file.set_permissions(permissions)?;
        drop(file);
        let target = path(objects, oid);
        if let Some(fan_out) = target.parent()
            && let Err(error) = fs::create_dir(fan_out)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        fs::rename(&temporary, &target)
    })();
    if placed.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own under the system's temporary one, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("ondisk-loose-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const OID: [u8; 20] = [
        0xab, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0xff,
    ];

    #[test]
    fn an_object_has_its_fan_out_path() {
        let file = path(Path::new("objects"), &OID);
        assert_eq!(
            file,
            Path::new("objects/ab/0102030405060708090a0b0c0d0e0f101112ff")
        );
    }

    #[test]
    fn a_written_object_reads_back() {
        let scratch = Scratch::new("round");
        for (kind, bytes) in [
            (Kind::Blob, Vec::new()),
            (Kind::Commit, b"tree 1\n\nmessage\n".to_vec()),
            (Kind::Tree, vec![7u8; 100_000]),
            (Kind::Tag, (0..=255u8).cycle().take(70_000).collect()),
        ] {
            write(&scratch.0, &OID, kind, &bytes).unwrap();
            let file = path(&scratch.0, &OID);
            let len = u64::try_from(bytes.len()).unwrap();
            assert_eq!(header(&file), Ok(Some((kind, len))));
            assert_eq!(read(&file), Ok(Some((kind, bytes))));
            assert!(fs::metadata(&file).unwrap().permissions().readonly());
        }
        // No temporary file is left.
        let left: Vec<_> = fs::read_dir(&scratch.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["ab"]);
    }

    #[test]
    fn what_is_no_regular_file_is_no_object() {
        let scratch = Scratch::new("absent");
        let file = path(&scratch.0, &OID);
        assert_eq!(header(&file), Ok(None));
        assert_eq!(read(&file), Ok(None));
        fs::create_dir_all(&file).unwrap();
        assert_eq!(header(&file), Ok(None));
        assert_eq!(read(&file), Ok(None));
    }

    #[test]
    fn a_damaged_file_is_corrupt() {
        let scratch = Scratch::new("damaged");
        let file = scratch.0.join("object");
        let stream = |object: &[u8]| zlib::deflate(object);
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("empty", Vec::new()),
            ("no zlib stream", b"not deflated".to_vec()),
            ("no header", stream(b"blob")),
            ("an unknown kind", stream(b"note 1\0x")),
            ("no length", stream(b"blob \0")),
            ("a signed length", stream(b"blob -1\0")),
            ("a padded length", stream(b"blob 01\0x")),
            ("a length past u64", stream(b"blob 99999999999999999999\0")),
            ("shorter than stated", stream(b"blob 3\0ab")),
            ("longer than stated", stream(b"blob 1\0ab")),
        ];
        for (name, bytes) in cases {
            fs::write(&file, &bytes).unwrap();
            assert!(
                matches!(read(&file), Err(LooseError::Corrupt(_))),
                "{name}: {:?}",
                read(&file)
            );
        }
        // A stream cut short still states its header.
        let mut whole = b"blob 70000\0".to_vec();
        whole.resize(whole.len() + 70_000, 1);
        let mut cut = stream(&whole);
        cut.truncate(cut.len() - 5);
        fs::write(&file, &cut).unwrap();
        assert_eq!(header(&file), Ok(Some((Kind::Blob, 70_000))));
        assert!(matches!(read(&file), Err(LooseError::Corrupt(_))));

        // One that lacks its checksum, or a part of it, holds every byte; a wrong one is damage.
        let whole = stream(b"blob 3\0abc");
        for damaged in [&whole[..whole.len() - 4], &whole[..whole.len() - 1]] {
            fs::write(&file, damaged).unwrap();
            assert_eq!(read(&file), Ok(Some((Kind::Blob, b"abc".to_vec()))));
        }
        let mut wrong = whole.clone();
        let last = wrong.len() - 1;
        wrong[last] ^= 0xff;
        fs::write(&file, &wrong).unwrap();
        assert!(matches!(read(&file), Err(LooseError::Corrupt(_))));
    }
}
