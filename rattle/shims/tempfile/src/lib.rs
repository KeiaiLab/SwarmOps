//! Temporary files and directories that remove themselves: the part of the `tempfile` crate's
//! interface that SwarmOps calls, for Unix. A name is a prefix, random letters and digits from
//! `/dev/urandom`, and a suffix; a file or directory is made under it only if nothing has the
//! name yet, and another name is tried if something has.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::{error, fmt};

/// How many names are tried before giving up.
const NUM_RETRIES: u32 = 1 << 16;

/// How many random characters a name has unless the builder says otherwise.
const NUM_RAND_CHARS: usize = 6;

/// The characters of a name's random part.
const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// The mode of a new temporary file: its owner's alone.
const FILE_MODE: u32 = 0o600;

/// An I/O error with the path it happened at, which is how the crate reports its own failures.
#[derive(Debug)]
struct PathError {
    path: PathBuf,
    err: io::Error,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The crate's text: the path quoted and escaped, as its Debug form is.
        write!(f, "{} at path ", self.err)?;
        fmt::Debug::fmt(&self.path, f)
    }
}

impl error::Error for PathError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        self.err.source()
    }
}

/// `result`, with `path` added to its error.
fn at_path<T>(result: io::Result<T>, path: &Path) -> io::Result<T> {
    result.map_err(|err| {
        let kind = err.kind();
        let path = path.to_path_buf();
        io::Error::new(kind, PathError { path, err })
    })
}

/// `count` characters of [`ALPHABET`], each equally likely, from the bytes of `random`.
fn random_part(random: &mut impl Read, count: usize, name: &mut OsString) -> io::Result<()> {
    // The largest multiple of the alphabet's size that a byte can hold: a byte from there on is
    // thrown away, so that no character is more likely than another.
    const LIMIT: usize = 256 - 256 % ALPHABET.len();
    let mut left = count;
    while left > 0 {
        let mut bytes = [0_u8; 32];
        random.read_exact(&mut bytes)?;
        for byte in bytes {
            let index = usize::from(byte);
            if left > 0 && index < LIMIT {
                let mut utf8 = [0_u8; 4];
                let letter = char::from(ALPHABET[index % ALPHABET.len()]);
                name.push(letter.encode_utf8(&mut utf8));
                left -= 1;
            }
        }
    }
    Ok(())
}

/// Calls `make` with one fresh name in `base` after another until it makes something, or fails
/// for a reason other than the name being taken.
fn create<R>(
    base: &Path,
    prefix: &OsStr,
    suffix: &OsStr,
    random_len: usize,
    mut make: impl FnMut(PathBuf) -> io::Result<R>,
) -> io::Result<R> {
    let base = if base.is_absolute() {
        base.to_path_buf()
    } else {
        std::env::current_dir()?.join(base)
    };
    // Without a random part there is one name, and trying it again gives the same answer.
    let tries = if random_len == 0 { 1 } else { NUM_RETRIES };
    let mut random = None;
    for _ in 0..tries {
        let mut name = prefix.to_os_string();
        if random_len != 0 {
            let source = match &mut random {
                Some(source) => source,
                empty => empty.insert(File::open("/dev/urandom")?),
            };
            random_part(source, random_len, &mut name)?;
        }
        name.push(suffix);
        match make(base.join(name)) {
            Err(e) if tries > 1 && taken(&e) => {}
            result => return result,
        }
    }
    let exhausted = io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many temporary files exist",
    );
    at_path(Err(exhausted), &base)
}

/// Whether `error` says that the name is in use.
fn taken(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::AlreadyExists | io::ErrorKind::AddrInUse
    )
}

/// The directory for temporary files that the environment names.
fn default_dir() -> PathBuf {
    std::env::temp_dir()
}

/// A new directory in the default directory for temporary files.
pub fn tempdir() -> io::Result<TempDir> {
    Builder::new().tempdir()
}

/// A new directory in `dir`.
pub fn tempdir_in<P: AsRef<Path>>(dir: P) -> io::Result<TempDir> {
    Builder::new().tempdir_in(dir)
}

/// A new file that has no name: it is made in the default directory for temporary files and
/// unlinked at once, so it is gone when the last handle to it closes.
pub fn tempfile() -> io::Result<File> {
    create(
        &default_dir(),
        OsStr::new(".tmp"),
        OsStr::new(""),
        NUM_RAND_CHARS,
        |path| {
            let file = open_new(&path)?;
            // As in the crate, a file that cannot be unlinked is still returned.
            let _ = fs::remove_file(&path);
            Ok(file)
        },
    )
}

/// Makes the file at `path`, which must not exist, for reading and writing by its owner alone.
fn open_new(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)
}

/// How a temporary file or directory is named.
pub struct Builder<'a, 'b> {
    random_len: usize,
    prefix: &'a OsStr,
    suffix: &'b OsStr,
}

impl Default for Builder<'_, '_> {
    fn default() -> Self {
        Builder {
            random_len: NUM_RAND_CHARS,
            prefix: OsStr::new(".tmp"),
            suffix: OsStr::new(""),
        }
    }
}

impl<'a, 'b> Builder<'a, 'b> {
    /// The default: `.tmp`, six random characters, and no suffix.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets what the name starts with.
    pub fn prefix<S: AsRef<OsStr> + ?Sized>(&mut self, prefix: &'a S) -> &mut Self {
        self.prefix = prefix.as_ref();
        self
    }

    /// Sets what the name ends with.
    pub fn suffix<S: AsRef<OsStr> + ?Sized>(&mut self, suffix: &'b S) -> &mut Self {
        self.suffix = suffix.as_ref();
        self
    }

    /// Sets how many random characters the name has between the two.
    pub fn rand_bytes(&mut self, rand: usize) -> &mut Self {
        self.random_len = rand;
        self
    }

    /// A new named file in `dir`.
    pub fn tempfile_in<P: AsRef<Path>>(&self, dir: P) -> io::Result<NamedTempFile> {
        self.make_in(dir, |path| at_path(open_new(path), path))
    }

    /// A new directory in the default directory for temporary files.
    pub fn tempdir(&self) -> io::Result<TempDir> {
        self.tempdir_in(default_dir())
    }

    /// A new directory in `dir`, with the mode that the process's umask leaves a directory.
    pub fn tempdir_in<P: AsRef<Path>>(&self, dir: P) -> io::Result<TempDir> {
        create(
            dir.as_ref(),
            self.prefix,
            self.suffix,
            self.random_len,
            |path| {
                at_path(DirBuilder::new().create(&path), &path)?;
                Ok(TempDir { path })
            },
        )
    }

    /// A new named file in `dir` that `make` makes at the path it is given. `make` is called
    /// again with another path when it fails because the path is taken.
    pub fn make_in<F, P>(&self, dir: P, mut make: F) -> io::Result<NamedTempFile>
    where
        F: FnMut(&Path) -> io::Result<File>,
        P: AsRef<Path>,
    {
        create(
            dir.as_ref(),
            self.prefix,
            self.suffix,
            self.random_len,
            |path| {
                let file = make(&path)?;
                let path = TempPath { path, kept: false };
                Ok(NamedTempFile { path, file })
            },
        )
    }
}

/// A directory that is removed, with all it holds, when this value is dropped.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// A new directory in the default directory for temporary files.
    pub fn new() -> io::Result<TempDir> {
        Builder::new().tempdir()
    }

    /// A new directory in `dir`.
    pub fn new_in<P: AsRef<Path>>(dir: P) -> io::Result<TempDir> {
        Builder::new().tempdir_in(dir)
    }

    /// The directory's path, which is absolute.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Debug for TempDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TempDir")
            .field("path", &self.path())
            .finish()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Nothing can be done about a failure here, and the crate ignores it too.
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// The path of a temporary file, which is removed when this value is dropped.
struct TempPath {
    path: PathBuf,
    kept: bool,
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if !self.kept {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A file with a name, which is removed when this value is dropped.
pub struct NamedTempFile {
    path: TempPath,
    file: File,
}

impl NamedTempFile {
    /// A new file in `dir`.
    pub fn new_in<P: AsRef<Path>>(dir: P) -> io::Result<NamedTempFile> {
        Builder::new().tempfile_in(dir)
    }

    /// The file's path, which is absolute.
    pub fn path(&self) -> &Path {
        &self.path.path
    }

    /// The open file.
    pub fn as_file(&self) -> &File {
        &self.file
    }

    /// The open file, to write through.
    pub fn as_file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    /// Moves the file to `new_path` in one step, replacing a file that is there, and gives the
    /// open file. On an error the temporary file is as it was.
    pub fn persist<P: AsRef<Path>>(self, new_path: P) -> Result<File, PersistError> {
        let NamedTempFile { mut path, file } = self;
        match fs::rename(&path.path, new_path) {
            Ok(()) => {
                path.kept = true;
                Ok(file)
            }
            Err(error) => {
                let file = NamedTempFile { path, file };
                Err(PersistError { error, file })
            }
        }
    }

    /// Leaves the file in place, and gives the open file and its path.
    pub fn keep(self) -> Result<(File, PathBuf), PersistError> {
        let NamedTempFile { mut path, file } = self;
        path.kept = true;
        // The result is the crate's: keeping can fail on Windows, and never does here.
        let kept: Result<_, PersistError> = Ok((file, std::mem::take(&mut path.path)));
        kept
    }
}

/// Writes to the file, with the file's path added to an error, as the crate adds it.
impl Write for NamedTempFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        at_path(self.file.write(buf), &self.path.path)
    }

    fn flush(&mut self) -> io::Result<()> {
        at_path(self.file.flush(), &self.path.path)
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        at_path(self.file.write_all(buf), &self.path.path)
    }
}

impl fmt::Debug for NamedTempFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NamedTempFile({:?})", self.path.path)
    }
}

/// Why a temporary file was not persisted, with the file.
#[non_exhaustive]
pub struct PersistError {
    /// What went wrong.
    pub error: io::Error,
    /// The temporary file, as it was.
    pub file: NamedTempFile,
}

impl fmt::Debug for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PersistError({:?})", self.error)
    }
}
