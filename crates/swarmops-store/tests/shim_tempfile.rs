//! The tempfile shim of the Rattle build (`rattle/shims/tempfile`) against the `tempfile` crate it
//! stands in for there: the same assertions run on both, in a directory of their own.

#[path = "../../../rattle/shims/tempfile/src/lib.rs"]
mod mine;

use std::collections::HashSet;
use std::fmt::Debug;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// A file's or directory's permission bits.
fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// The mode that the process's umask leaves a new directory, which is what the crate gives a
/// temporary directory.
fn plain_dir_mode(base: &Path) -> u32 {
    let plain = base.join("plain");
    fs::create_dir(&plain).unwrap();
    let mode = mode(&plain);
    fs::remove_dir(&plain).unwrap();
    mode
}

/// Whether `name` is `prefix`, `random` letters and digits, and `suffix`.
fn shaped(name: &str, prefix: &str, random: usize, suffix: &str) -> bool {
    name.len() == prefix.len() + random + suffix.len()
        && name.starts_with(prefix)
        && name.ends_with(suffix)
        && name[prefix.len()..prefix.len() + random]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric())
}

/// The last component of `path`.
fn name_of(path: &Path) -> &str {
    path.file_name().unwrap().to_str().unwrap()
}

/// A value's `Debug` text, with `base` cut out of it.
fn shown(value: &impl Debug, base: &Path) -> String {
    format!("{value:?}").replace(base.to_str().unwrap(), "BASE")
}

/// What an I/O error says, with `base` cut out of it, so that two runs in two directories say
/// the same.
fn said(error: &io::Error, base: &Path) -> (io::ErrorKind, String, Option<String>) {
    let cut = |text: String| text.replace(base.to_str().unwrap(), "BASE");
    (
        error.kind(),
        cut(error.to_string()),
        error.get_ref().map(|inner| cut(format!("{inner:?}"))),
    )
}

/// The checks, written once over the names that the crate and the shim share. Each expands in a
/// module that brings one of the two into scope, and returns what it saw that the other must
/// have seen too.
macro_rules! checks {
    () => {
        /// Directories: where they are, how they are named, their mode, and their removal.
        pub fn directories(base: &Path) -> Vec<String> {
            let mut seen = Vec::new();
            let plain = plain_dir_mode(base);

            let dir = tempdir_in(base).unwrap();
            let path = dir.path().to_path_buf();
            assert!(path.is_dir());
            assert!(path.is_absolute());
            assert_eq!(path.parent(), Some(base));
            assert!(shaped(name_of(&path), ".tmp", 6, ""), "{path:?}");
            assert_eq!(mode(&path), plain, "a temporary directory's mode");
            seen.push(shown(&dir, base).replace(name_of(&path), "NAME"));
            // The drop removes the directory with all it holds.
            fs::create_dir(path.join("sub")).unwrap();
            fs::write(path.join("sub/file"), b"x").unwrap();
            drop(dir);
            assert!(!path.exists());

            let dir = TempDir::new_in(base).unwrap();
            let path = dir.path().to_path_buf();
            assert!(shaped(name_of(&path), ".tmp", 6, ""), "{path:?}");
            // A directory that is gone already is no error for the drop.
            fs::remove_dir(&path).unwrap();
            drop(dir);

            // The default directory is the environment's.
            let temp = std::env::temp_dir();
            for dir in [
                tempdir().unwrap(),
                TempDir::new().unwrap(),
                Builder::new().tempdir().unwrap(),
            ] {
                assert_eq!(dir.path().parent(), Some(temp.as_path()));
                assert!(shaped(name_of(dir.path()), ".tmp", 6, ""));
                let path = dir.path().to_path_buf();
                drop(dir);
                assert!(!path.exists());
            }

            // A relative directory is read from the current one, and the path is absolute.
            let dir = tempdir_in(".").unwrap();
            assert!(dir.path().is_absolute());
            assert_eq!(
                dir.path().parent().unwrap(),
                std::env::current_dir().unwrap().join(".")
            );

            // A missing parent is an error that names the path tried.
            let missing = base.join("missing");
            let error = tempdir_in(&missing).unwrap_err();
            let (kind, text, inner) = said(&error, base);
            assert_eq!(kind, io::ErrorKind::NotFound);
            let tried = text.rsplit('/').next().unwrap().trim_end_matches('"');
            assert!(shaped(tried, ".tmp", 6, ""), "{text}");
            seen.push(text.replace(tried, "NAME"));
            seen.push(inner.unwrap().replace(tried, "NAME"));
            seen
        }

        /// The builder's prefix, suffix and count of random characters, for both kinds.
        pub fn builder_options(base: &Path) -> Vec<String> {
            let mut seen = Vec::new();
            let mut builder = Builder::default();
            builder.prefix("pre-").suffix(".suf").rand_bytes(9);

            let dir = builder.tempdir_in(base).unwrap();
            assert!(shaped(name_of(dir.path()), "pre-", 9, ".suf"), "{dir:?}");
            let file = builder.tempfile_in(base).unwrap();
            assert!(shaped(name_of(file.path()), "pre-", 9, ".suf"), "{file:?}");
            assert_eq!(file.path().parent(), Some(base));
            let made = builder
                .make_in(base, |path| File::create_new(path))
                .unwrap();
            assert!(shaped(name_of(made.path()), "pre-", 9, ".suf"), "{made:?}");
            drop((dir, file, made));

            // With no random part there is one name: it is made once, and a second time is an
            // error at once.
            let mut fixed = Builder::new();
            fixed.prefix("fixed").rand_bytes(0);
            let dir = fixed.tempdir_in(base).unwrap();
            assert_eq!(dir.path(), base.join("fixed"));
            for error in [
                fixed.tempdir_in(base).unwrap_err(),
                fixed.tempfile_in(base).unwrap_err(),
            ] {
                assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
                seen.push(format!("{:?}", said(&error, base)));
            }
            let mut calls = 0;
            let error = fixed
                .make_in(base, |path| {
                    calls += 1;
                    File::create_new(path)
                })
                .unwrap_err();
            assert_eq!(calls, 1);
            // The error of the caller's function comes back as it is.
            assert!(error.get_ref().is_none(), "{error:?}");
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            drop(dir);
            let file = fixed.tempfile_in(base).unwrap();
            assert_eq!(file.path(), base.join("fixed"));
            drop(file);
            assert!(!base.join("fixed").exists());

            // A taken name is passed over: the function is called until it makes a file. An
            // error of another kind ends the calls.
            let mut calls = 0;
            let made = Builder::new()
                .make_in(base, |path| {
                    calls += 1;
                    if calls < 4 {
                        let kind = if calls % 2 == 0 {
                            io::ErrorKind::AlreadyExists
                        } else {
                            io::ErrorKind::AddrInUse
                        };
                        return Err(io::Error::from(kind));
                    }
                    File::create_new(path)
                })
                .unwrap();
            assert_eq!(calls, 4);
            assert!(made.path().is_file());
            let mut calls = 0;
            let error = Builder::new()
                .make_in(base, |_| {
                    calls += 1;
                    Err::<File, _>(io::Error::from(io::ErrorKind::PermissionDenied))
                })
                .unwrap_err();
            assert_eq!((calls, error.kind()), (1, io::ErrorKind::PermissionDenied));
            // The file is the one the function made, and it is removed with the value.
            let path = made.path().to_path_buf();
            drop(made);
            assert!(!path.exists());
            seen
        }

        /// Named files: their mode, writing through them, keeping, and the drop.
        pub fn named_files(base: &Path) -> Vec<String> {
            let mut seen = Vec::new();
            let mut file = NamedTempFile::new_in(base).unwrap();
            let path = file.path().to_path_buf();
            assert!(path.is_absolute());
            assert_eq!(path.parent(), Some(base));
            assert!(shaped(name_of(&path), ".tmp", 6, ""), "{path:?}");
            assert_eq!(mode(&path), 0o600);
            seen.push(shown(&file, base).replace(name_of(&path), "NAME"));

            // The value writes, and so does the file in it; the file reads what both wrote.
            file.write_all(b"one ").unwrap();
            assert_eq!(file.write(b"two ").unwrap(), 4);
            file.flush().unwrap();
            write!(file, "{}", "three ").unwrap();
            file.as_file_mut().write_all(b"four").unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"one two three four");
            assert_eq!(file.as_file().metadata().unwrap().len(), 18);
            file.as_file_mut().seek(SeekFrom::Start(4)).unwrap();
            let mut text = String::new();
            file.as_file_mut().read_to_string(&mut text).unwrap();
            assert_eq!(text, "two three four");
            assert_eq!(
                file.as_file().metadata().unwrap().ino(),
                fs::metadata(&path).unwrap().ino()
            );
            drop(file);
            assert!(!path.exists(), "the drop removes the file");

            // A file that is gone already is no error for the drop.
            let file = NamedTempFile::new_in(base).unwrap();
            fs::remove_file(file.path()).unwrap();
            drop(file);

            // A kept file stays, with its content and its handle.
            let mut file = Builder::new().prefix("kept.").tempfile_in(base).unwrap();
            file.write_all(b"kept").unwrap();
            let path = file.path().to_path_buf();
            let (mut handle, kept) = file.keep().unwrap();
            assert_eq!(kept, path);
            handle.write_all(b" on").unwrap();
            drop(handle);
            assert_eq!(fs::read(&path).unwrap(), b"kept on");
            assert_eq!(mode(&path), 0o600);
            fs::remove_file(&path).unwrap();

            // A write that fails says where: the error wraps the system's with the path.
            let made = Builder::new()
                .make_in(base, |path| {
                    File::create_new(path)?;
                    File::open(path)
                })
                .unwrap();
            let mut made = made;
            let name = name_of(made.path()).to_owned();
            for error in [
                made.write(b"x").unwrap_err(),
                made.write_all(b"x").unwrap_err(),
            ] {
                let (kind, text, inner) = said(&error, base);
                assert!(error.get_ref().unwrap().source().is_none());
                seen.push(format!("{kind:?} {text} {inner:?}").replace(&name, "NAME"));
            }
            made.flush().unwrap();
            assert!(
                made.as_file_mut()
                    .write(b"x")
                    .unwrap_err()
                    .get_ref()
                    .is_none()
            );

            // A missing directory is an error that names the path tried.
            let error = NamedTempFile::new_in(base.join("missing")).unwrap_err();
            let (kind, text, _) = said(&error, base);
            assert_eq!(kind, io::ErrorKind::NotFound);
            let tried = text.rsplit('/').next().unwrap().trim_end_matches('"');
            assert!(shaped(tried, ".tmp", 6, ""), "{text}");
            seen.push(text.replace(tried, "NAME"));
            seen
        }

        /// Persisting: over nothing, over a file, and where it cannot be done.
        pub fn persisting(base: &Path) -> Vec<String> {
            let mut seen = Vec::new();
            let target = base.join("target");

            let mut file = NamedTempFile::new_in(base).unwrap();
            file.write_all(b"first").unwrap();
            let from = file.path().to_path_buf();
            let inode = fs::metadata(&from).unwrap().ino();
            let mut handle = file.persist(&target).unwrap();
            assert!(!from.exists());
            assert_eq!(fs::read(&target).unwrap(), b"first");
            assert_eq!(fs::metadata(&target).unwrap().ino(), inode, "a rename");
            handle.write_all(b"!").unwrap();
            assert_eq!(fs::read(&target).unwrap(), b"first!");
            assert_eq!(mode(&target), 0o600);

            // Over an existing file: the target is replaced in one step, and a handle that was
            // open on the old file still reads the old content.
            let mut old = File::open(&target).unwrap();
            let mut file = NamedTempFile::new_in(base).unwrap();
            file.write_all(b"second").unwrap();
            let from = file.path().to_path_buf();
            file.persist(&target).unwrap();
            assert!(!from.exists());
            assert_eq!(fs::read(&target).unwrap(), b"second");
            let mut text = String::new();
            old.read_to_string(&mut text).unwrap();
            assert_eq!(text, "first!");
            let left: Vec<PathBuf> = fs::read_dir(base)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            assert_eq!(
                left,
                std::slice::from_ref(&target),
                "only the target is left"
            );

            // Where it cannot be done, the error holds the file as it was, and the system's
            // error as it is.
            let mut file = NamedTempFile::new_in(base).unwrap();
            file.write_all(b"third").unwrap();
            let from = file.path().to_path_buf();
            let error = file.persist(base.join("missing/target")).unwrap_err();
            assert_eq!(error.error.kind(), io::ErrorKind::NotFound);
            assert!(error.error.get_ref().is_none(), "no path is added");
            seen.push(format!("{error:?}"));
            seen.push(error.error.to_string());
            assert!(from.exists());
            let mut file = error.file;
            assert_eq!(file.path(), from);
            file.write_all(b"!").unwrap();
            assert_eq!(fs::read(&from).unwrap(), b"third!");
            // Over a directory that holds something, too.
            fs::create_dir_all(base.join("full/inner")).unwrap();
            let error = file.persist(base.join("full")).unwrap_err();
            assert!(error.error.get_ref().is_none(), "no path is added");
            seen.push(format!("{:?}", error.error.kind()));
            seen.push(format!("{:?}", error.error.raw_os_error()));
            drop(error);
            assert!(!from.exists(), "the file in a dropped error is removed");
            seen
        }

        /// One random character leaves 62 names. Each is found, however many of the others are
        /// taken; and with all taken, the tries run out with an error that names the directory.
        pub fn every_name_is_found(base: &Path) -> String {
            let mut builder = Builder::new();
            builder.prefix("only-").rand_bytes(1);
            // A file system that folds case, as this test's host may have, tells 36 of them apart.
            fs::write(base.join("x"), b"").unwrap();
            let count = if base.join("X").exists() { 36 } else { 62 };
            fs::remove_file(base.join("x")).unwrap();
            let dirs: Vec<TempDir> = (0..count)
                .map(|_| builder.tempdir_in(base).unwrap())
                .collect();
            let names: HashSet<&str> = dirs.iter().map(|dir| name_of(dir.path())).collect();
            assert_eq!(names.len(), count);
            let error = builder.tempdir_in(base).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert!(builder.tempfile_in(base).is_err());
            format!("{:?}", said(&error, base))
        }

        /// A thousand names in one directory: all different, all of the default shape; and
        /// the letters and digits all turn up.
        pub fn names(base: &Path) -> HashSet<String> {
            let mut names = HashSet::new();
            let mut held = Vec::new();
            for _ in 0..500 {
                let file = NamedTempFile::new_in(base).unwrap();
                let name = name_of(file.path()).to_owned();
                assert!(shaped(&name, ".tmp", 6, ""), "{name}");
                assert!(names.insert(name));
                held.push(file);
            }
            let mut dirs = Vec::new();
            for _ in 0..500 {
                let dir = tempdir_in(base).unwrap();
                let name = name_of(dir.path()).to_owned();
                assert!(shaped(&name, ".tmp", 6, ""), "{name}");
                assert!(names.insert(name));
                dirs.push(dir);
            }
            assert_eq!(fs::read_dir(base).unwrap().count(), 1000);
            drop((held, dirs));
            assert_eq!(fs::read_dir(base).unwrap().count(), 0);
            let letters: HashSet<char> = names.iter().flat_map(|name| name[4..].chars()).collect();
            assert_eq!(letters.len(), 62, "6000 draws from 62 characters miss none");
            names
        }

        /// A file with no name: open for reading and writing, with one link fewer than a file
        /// has, and nothing left in the temporary directory under its name.
        pub fn unnamed() {
            let mut file = tempfile().unwrap();
            let meta = file.metadata().unwrap();
            assert_eq!(meta.nlink(), 0, "unlinked already");
            assert_eq!(meta.len(), 0);
            file.write_all(b"gone").unwrap();
            file.seek(SeekFrom::Start(0)).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            assert_eq!(text, "gone");
            let other = tempfile().unwrap();
            assert_ne!(other.metadata().unwrap().ino(), meta.ino());
        }
    };
}

/// The checks over the crate.
mod theirs_checks {
    use super::*;
    use tempfile::{Builder, NamedTempFile, TempDir, tempdir, tempdir_in, tempfile};
    checks!();
}

/// The checks over the shim.
mod mine_checks {
    use super::mine::{Builder, NamedTempFile, TempDir, tempdir, tempdir_in, tempfile};
    use super::*;
    checks!();
}

/// Runs one check on the shim and on the crate, each in an empty directory of its own, and
/// holds what the two saw together.
fn both<T: PartialEq + Debug>(check_mine: fn(&Path) -> T, check_theirs: fn(&Path) -> T) -> T {
    // The directories come from the crate: the shim is the one under test.
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (
        a.path().canonicalize().unwrap(),
        b.path().canonicalize().unwrap(),
    );
    let (got, want) = (check_mine(&a), check_theirs(&b));
    assert_eq!(got, want, "the shim and the crate saw different things");
    got
}

#[test]
fn directories_match() {
    let seen = both(mine_checks::directories, theirs_checks::directories);
    assert_eq!(seen.len(), 3, "{seen:?}");
}

#[test]
fn builder_options_match() {
    let seen = both(mine_checks::builder_options, theirs_checks::builder_options);
    assert_eq!(seen.len(), 2, "{seen:?}");
}

#[test]
fn named_files_match() {
    let seen = both(mine_checks::named_files, theirs_checks::named_files);
    assert_eq!(seen.len(), 4, "{seen:?}");
}

#[test]
fn persisting_matches() {
    let seen = both(mine_checks::persisting, theirs_checks::persisting);
    assert_eq!(seen.len(), 4, "{seen:?}");
}

#[test]
fn a_thousand_names_are_unique() {
    // The names are random, so the two sets are not compared: each is checked by itself, and
    // the two share no name.
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let ours = mine_checks::names(a.path());
    let theirs = theirs_checks::names(b.path());
    assert_eq!((ours.len(), theirs.len()), (1000, 1000));
    assert!(ours.is_disjoint(&theirs));
}

#[test]
fn unnamed_files_match() {
    mine_checks::unnamed();
    theirs_checks::unnamed();
}

/// Where the two differ: on Linux the crate's unnamed file has the mode the umask leaves it
/// (it is opened with `O_TMPFILE`), and the shim's is its owner's alone everywhere.
#[test]
fn an_unnamed_file_of_the_shim_is_its_owners_alone() {
    let meta = mine::tempfile().unwrap().metadata().unwrap();
    assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
}

#[test]
fn every_name_is_found_and_the_tries_run_out() {
    let seen = both(
        mine_checks::every_name_is_found,
        theirs_checks::every_name_is_found,
    );
    assert!(seen.contains("too many temporary files exist"), "{seen}");
}
