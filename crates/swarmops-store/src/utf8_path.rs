//! Host paths as UTF-8 text.
//!
//! Every path this program holds is valid UTF-8, which nothing in the types says: they are
//! [`Path`] and [`PathBuf`]. A path that comes from the operating system (a directory entry, a
//! canonical path, the working directory, a temporary directory) passes one of the checks of this
//! module where it comes in ([`from_path`], [`from_path_buf`], [`read_dir`],
//! [`canonicalize`]), and every other path is built from checked paths and from `&str` names.
//! So the functions that read a path as text ([`text`], [`into_string`], [`part`], [`file_name`],
//! [`extension`]) cannot fail; a path that broke the rule stops the program there.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What holds when a path is read as text.
const CHECKED: &str = "a path of this program is UTF-8: checked where the operating system gave \
                       it, or built from checked paths and text";

/// `path` if it is UTF-8, the check of a borrowed path from the operating system.
#[must_use]
pub fn from_path(path: &Path) -> Option<&Path> {
    path.to_str().map(|_| path)
}

/// `path` if it is UTF-8, the check of an owned path from the operating system; one that is not
/// comes back as the error.
///
/// # Errors
/// `path` itself, when it is not UTF-8.
pub fn from_path_buf(path: PathBuf) -> Result<PathBuf, PathBuf> {
    if path.to_str().is_some() {
        Ok(path)
    } else {
        Err(path)
    }
}

/// The text of `path`.
///
/// # Panics
/// When `path` is not UTF-8, which no path that passed this module's checks is.
#[must_use]
pub fn text(path: &Path) -> &str {
    part(path.as_os_str())
}

/// The text of `part`, one part of a path: a component, a name or an extension.
///
/// # Panics
/// When `part` is not UTF-8, as [`text`] does.
#[must_use]
pub fn part(part: &OsStr) -> &str {
    part.to_str().expect(CHECKED)
}

/// The text of `path`, owned.
///
/// # Panics
/// When `path` is not UTF-8, as [`text`] does.
#[must_use]
pub fn into_string(path: PathBuf) -> String {
    path.into_os_string().into_string().expect(CHECKED)
}

/// The last name of `path`, as [`Path::file_name`] gives it.
///
/// # Panics
/// When the name is not UTF-8, as [`text`] does.
#[must_use]
pub fn file_name(path: &Path) -> Option<&str> {
    path.file_name().map(part)
}

/// The extension of `path`, as [`Path::extension`] gives it.
///
/// # Panics
/// When the extension is not UTF-8, as [`text`] does.
#[must_use]
pub fn extension(path: &Path) -> Option<&str> {
    path.extension().map(part)
}

/// The canonical form of `path`, checked.
///
/// # Errors
/// [`fs::canonicalize`]'s; and [`io::ErrorKind::InvalidData`] when the canonical path is not
/// UTF-8.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    from_path_buf(path.canonicalize()?).map_err(|path| not_utf8(&path))
}

/// The entries of the directory `path`, each checked.
///
/// # Errors
/// [`fs::read_dir`]'s.
pub fn read_dir(path: &Path) -> io::Result<ReadDir> {
    Ok(ReadDir {
        inner: fs::read_dir(path)?,
    })
}

/// The entries of a directory ([`read_dir`]): an entry whose name is not UTF-8 is an error of
/// the kind [`io::ErrorKind::InvalidData`], and the entries after it still come.
#[derive(Debug)]
pub struct ReadDir {
    inner: fs::ReadDir,
}

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        let entry = self.inner.next()?;
        Some(entry.and_then(|inner| {
            let path = from_path_buf(inner.path()).map_err(|path| not_utf8(&path))?;
            Ok(DirEntry { inner, path })
        }))
    }
}

/// An entry of a directory whose path is UTF-8 ([`ReadDir`]).
#[derive(Debug)]
pub struct DirEntry {
    inner: fs::DirEntry,
    path: PathBuf,
}

impl DirEntry {
    /// The entry's path: the directory's, joined with the entry's name.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The entry's path, owned.
    #[must_use]
    pub fn into_path(self) -> PathBuf {
        self.path
    }

    /// The entry's name.
    ///
    /// # Panics
    /// Never: the path of an entry ends in its name, which was checked.
    #[must_use]
    pub fn file_name(&self) -> &str {
        file_name(&self.path).expect("a directory entry's path ends in its name")
    }

    /// The entry's file type, as [`fs::DirEntry::file_type`] gives it.
    ///
    /// # Errors
    /// [`fs::DirEntry::file_type`]'s.
    pub fn file_type(&self) -> io::Result<fs::FileType> {
        self.inner.file_type()
    }
}

/// The error for a path from the operating system that is not UTF-8.
fn not_utf8(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("PathBuf contains invalid UTF-8: {}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn not_text() -> PathBuf {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(vec![b'a', 0xff]))
    }

    #[test]
    fn a_utf8_path_passes_the_checks_and_reads_as_text() {
        let path = Path::new("/a/b c/d.tar.gz");
        assert_eq!(from_path(path), Some(path));
        assert_eq!(from_path_buf(path.to_owned()), Ok(path.to_owned()));
        assert_eq!(text(path), "/a/b c/d.tar.gz");
        assert_eq!(into_string(path.to_owned()), "/a/b c/d.tar.gz");
        assert_eq!(file_name(path), Some("d.tar.gz"));
        assert_eq!(extension(path), Some("gz"));
        let parts: Vec<&str> = path.iter().map(part).collect();
        assert_eq!(parts, ["/", "a", "b c", "d.tar.gz"]);
        assert_eq!(file_name(Path::new("/")), None);
        assert_eq!(extension(Path::new("/a/b")), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_fails_the_checks() {
        let path = not_text();
        assert_eq!(from_path(&path), None);
        assert_eq!(from_path_buf(path.clone()), Err(path.clone()));
        let error = not_utf8(&path);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            format!("PathBuf contains invalid UTF-8: {}", path.display())
        );
    }

    #[test]
    fn read_dir_gives_each_entry_with_its_name_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonicalize(dir.path()).unwrap();
        fs::write(root.join("file"), b"x").unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        let mut seen: Vec<(String, PathBuf, bool)> = read_dir(&root)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let is_dir = entry.file_type().unwrap().is_dir();
                (
                    entry.file_name().to_owned(),
                    entry.path().to_owned(),
                    is_dir,
                )
            })
            .collect();
        seen.sort();
        assert_eq!(
            seen,
            [
                ("file".to_owned(), root.join("file"), false),
                ("sub".to_owned(), root.join("sub"), true),
            ]
        );
        assert!(read_dir(&root.join("absent")).is_err());
    }
}
