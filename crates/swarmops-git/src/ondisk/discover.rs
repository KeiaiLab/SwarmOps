//! Where a git repository's files are: the git directory behind a path, the common directory a
//! linked work tree shares with its main one, and whether a work tree belongs to it.
//!
//! A path names a repository as git's own lookup of one directory does, with no walk upwards:
//! `<path>/.git` first (a directory, or a file that says `gitdir: <path>`), then the path itself.

use std::ffi::OsStr;
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

/// The name of the git directory inside a work tree.
pub const DOT_GIT: &str = ".git";

/// The most bytes read of a file that holds one path (`.git` as a file, `commondir`, `gitdir`).
const MAX_PATH_FILE: u64 = 64 << 10;

/// A repository's directories, as [`locate`] found them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Found {
    /// The git directory: `HEAD` and whatever else belongs to this work tree alone.
    pub git_dir: PathBuf,
    /// The common directory: `config`, `refs/`, `packed-refs` and `objects/`. The git directory
    /// itself unless that is a linked work tree's.
    pub common_dir: PathBuf,
    /// Whether the layout says a work tree belongs to the git directory: it is named `.git`,
    /// or it is a linked work tree's or a submodule's. The repository's `core.bare` decides
    /// first where it is set.
    pub has_work_tree: bool,
}

/// The repository `path` names: `<path>/.git` when that is one, or else `path` itself (`path`
/// alone when its last component is `.git`). The error says why neither is a repository.
pub fn locate(path: &Path) -> Result<Found, String> {
    if !path.ends_with(DOT_GIT)
        && let Ok(found) = is_git(&path.join(DOT_GIT))
    {
        return Ok(found);
    }
    is_git(path).map_err(|reason| {
        format!(
            "\"{}\" does not appear to be a git repository: {reason}",
            path.display()
        )
    })
}

/// The repository whose git directory is `candidate`, a directory or a `gitdir:` file: one that
/// has a `HEAD` file, and an `objects` and a `refs` directory in its common directory. The error
/// says what is missing.
pub fn is_git(candidate: &Path) -> Result<Found, String> {
    let metadata = fs::metadata(candidate).map_err(|error| {
        format!(
            "Could not retrieve metadata of \"{}\": {error}",
            candidate.display()
        )
    })?;
    let from_file = metadata.is_file();
    let git_dir = if from_file {
        gitdir_file(candidate)?
    } else {
        candidate.to_owned()
    };

    // 1. A HEAD that reads.
    let head = git_dir.join("HEAD");
    match fs::metadata(&head) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(format!("\"{}\" is not a file", head.display())),
        Err(_) => return Err(format!("missing HEAD at \"{}\"", head.display())),
    }
    fs::File::open(&head).map_err(|error| format!("\"{}\": {error}", head.display()))?;

    // 2. The common directory, and what the layout says of a work tree.
    let pointer = git_dir.join("commondir");
    let (common_dir, has_work_tree) = if from_file {
        match plain_file(&pointer) {
            Some(Err(reason)) => return Err(reason),
            Some(Ok(common)) => (git_dir.join(common), true),
            // A submodule's git directory, named by the `.git` file of its work tree.
            None => (git_dir.clone(), true),
        }
    } else {
        let linked = plain_file(&pointer)
            .and_then(Result::ok)
            .filter(|_| matches!(plain_file(&git_dir.join("gitdir")), Some(Ok(_))));
        match linked {
            // The git directory of a linked work tree (`<common>/worktrees/<id>`), opened directly.
            Some(common) => (git_dir.join(common), true),
            None => (git_dir.clone(), named_dot_git(&git_dir)),
        }
    };

    // 3. Its objects and its refs.
    for name in ["objects", "refs"] {
        let dir = common_dir.join(name);
        if !dir.is_dir() {
            return Err(format!("expected a directory at \"{}\"", dir.display()));
        }
    }
    Ok(Found {
        git_dir,
        common_dir,
        has_work_tree,
    })
}

/// Whether the directory `git_dir` is a work tree's `.git`: its name, once `.` and a trailing
/// `..` are resolved, is `.git`, and it is no submodule's git directory (`.git/modules/…`).
fn named_dot_git(git_dir: &Path) -> bool {
    let plain = matches!(git_dir.components().next_back(), Some(Component::Normal(_)));
    let resolved = if plain {
        git_dir.to_owned()
    } else {
        fs::canonicalize(git_dir).unwrap_or_else(|_| git_dir.to_owned())
    };
    resolved.file_name() == Some(OsStr::new(DOT_GIT))
}

/// The bytes of the regular file at `path`, which holds one path: at most [`MAX_PATH_FILE`] of
/// them. `None` when there is no such file.
fn path_file(path: &Path) -> Option<Result<Vec<u8>, String>> {
    let failed = |error: &dyn std::fmt::Display| format!("\"{}\": {error}", path.display());
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => return Some(Err(failed(&error))),
    };
    if !metadata.is_file() {
        return Some(Err(failed(&"not a regular file")));
    }
    if metadata.len() > MAX_PATH_FILE {
        return Some(Err(failed(&"longer than a file that holds a path")));
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => return Some(Err(failed(&error))),
    };
    let mut bytes = Vec::new();
    match file.take(MAX_PATH_FILE).read_to_end(&mut bytes) {
        Ok(_) => Some(Ok(bytes)),
        Err(error) => Some(Err(failed(&error))),
    }
}

/// The path the file at `path` holds (`commondir`, `gitdir`), its trailing whitespace dropped:
/// `None` when there is no such file, an error when it does not read, is empty or is no path.
pub fn plain_file(path: &Path) -> Option<Result<PathBuf, String>> {
    Some(path_file(path)?.and_then(|bytes| {
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("\"{}\" holds no path", path.display()))?;
        let text = text.trim_end();
        if text.is_empty() {
            return Err(format!("\"{}\" holds an empty path", path.display()));
        }
        Ok(PathBuf::from(text))
    }))
}

/// The git directory the `.git` file at `path` names (`gitdir: <path>`), a relative one taken
/// from the file's own directory.
pub fn gitdir_file(path: &Path) -> Result<PathBuf, String> {
    let bytes = match path_file(path) {
        Some(bytes) => bytes?,
        None => return Err(format!("\"{}\" is not there", path.display())),
    };
    let malformed = || format!("\"{}\" does not say 'gitdir: <path>'", path.display());
    let text = String::from_utf8(bytes).map_err(|_| malformed())?;
    let named = text.strip_prefix("gitdir: ").ok_or_else(malformed)?;
    let named = named.trim_end();
    if named.is_empty() {
        return Err(malformed());
    }
    Ok(match path.parent() {
        Some(parent) => parent.join(named),
        None => PathBuf::from(named),
    })
}

/// The object directories an `objects/info/alternates` file lists, one to a line, as written:
/// empty lines and `#` comments passed over, and a line that starts with `"` unquoted as C
/// writes a string where it reads as one (taken as it is otherwise). `None` for a line that is
/// no path (not UTF-8).
pub fn parse_alternates(mut input: &[u8]) -> Option<Vec<PathBuf>> {
    let mut listed = Vec::new();
    while !input.is_empty() {
        let line_end = input
            .iter()
            .position(|&byte| byte == b'\n')
            .unwrap_or(input.len());
        let (path, consumed) = if input.starts_with(b"#") {
            (Vec::new(), line_end)
        } else {
            match unquote(input) {
                Some(unquoted) => unquoted,
                None => (input[..line_end].to_vec(), line_end),
            }
        };
        let newline = usize::from(consumed < input.len());
        input = &input[consumed + newline..];
        if path.is_empty() {
            continue;
        }
        listed.push(PathBuf::from(String::from_utf8(path).ok()?));
    }
    Some(listed)
}

/// The bytes that `input` quotes at its start, between two `"`, with C's escapes undone, and how
/// many bytes of `input` the quoted form takes. `None` when it does not start with such a string.
fn unquote(input: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut rest = input.strip_prefix(b"\"")?;
    let mut out = Vec::new();
    loop {
        let (&byte, after) = rest.split_first()?;
        rest = after;
        match byte {
            b'"' => return Some((out, input.len() - rest.len())),
            b'\\' => {
                let (&escaped, after) = rest.split_first()?;
                rest = after;
                out.push(match escaped {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'"' | b'\\' => escaped,
                    b'0'..=b'3' => {
                        let (digits, after) = rest.split_at_checked(2)?;
                        rest = after;
                        let mut value = u32::from(escaped - b'0');
                        for &digit in digits {
                            if !(b'0'..=b'7').contains(&digit) {
                                return None;
                            }
                            value = value * 8 + u32::from(digit - b'0');
                        }
                        u8::try_from(value).ok()?
                    }
                    _ => return None,
                });
            }
            byte => out.push(byte),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own under the system's temporary one, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("ondisk-discover-{name}-{}", std::process::id()));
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

    /// The least a git directory holds.
    fn make_git_dir(dir: &Path) {
        fs::create_dir_all(dir.join("objects")).unwrap();
        fs::create_dir_all(dir.join("refs")).unwrap();
        fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    #[test]
    fn a_bare_directory_and_a_work_tree_are_found() {
        let scratch = Scratch::new("plain");
        let bare = scratch.0.join("repo.git");
        make_git_dir(&bare);
        let found = locate(&bare).unwrap();
        assert_eq!(found.git_dir, bare);
        assert_eq!(found.common_dir, bare);
        assert!(!found.has_work_tree);

        let tree = scratch.0.join("tree");
        make_git_dir(&tree.join(DOT_GIT));
        for path in [tree.clone(), tree.join(DOT_GIT)] {
            let found = locate(&path).unwrap();
            assert_eq!(found.git_dir, tree.join(DOT_GIT));
            assert!(found.has_work_tree);
        }
    }

    #[test]
    fn what_lacks_a_part_is_no_repository() {
        let scratch = Scratch::new("lacking");
        for missing in ["HEAD", "objects", "refs"] {
            let dir = scratch.0.join(missing);
            make_git_dir(&dir);
            let path = dir.join(missing);
            if path.is_dir() {
                fs::remove_dir_all(&path).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
            assert!(locate(&dir).is_err(), "{missing}");
        }
        assert!(locate(&scratch.0.join("absent")).is_err());
    }

    #[test]
    fn a_linked_work_tree_names_its_common_directory() {
        let scratch = Scratch::new("linked");
        let main = scratch.0.join("main").join(DOT_GIT);
        make_git_dir(&main);
        let private = main.join("worktrees").join("w");
        fs::create_dir_all(&private).unwrap();
        fs::write(private.join("HEAD"), "ref: refs/heads/w\n").unwrap();
        fs::write(private.join("commondir"), "../..\n").unwrap();
        let linked = scratch.0.join("w");
        fs::create_dir_all(&linked).unwrap();
        fs::write(
            private.join("gitdir"),
            format!("{}\n", linked.join(DOT_GIT).display()),
        )
        .unwrap();
        fs::write(
            linked.join(DOT_GIT),
            format!("gitdir: {}\n", private.display()),
        )
        .unwrap();

        for path in [linked.clone(), private.clone()] {
            let found = locate(&path).unwrap();
            assert_eq!(found.git_dir, private);
            assert_eq!(found.common_dir, private.join("../.."));
            assert!(found.has_work_tree);
        }
    }

    #[test]
    fn a_gitdir_file_is_read_strictly() {
        let scratch = Scratch::new("gitdir");
        let file = scratch.0.join(DOT_GIT);
        for bad in ["", "gitdir:x\n", "gitdir: \n", "elsewhere\n"] {
            fs::write(&file, bad).unwrap();
            assert!(gitdir_file(&file).is_err(), "{bad:?}");
        }
        fs::write(&file, "gitdir: there  \n").unwrap();
        assert_eq!(gitdir_file(&file), Ok(scratch.0.join("there")));
    }

    #[test]
    fn alternates_are_listed_as_written() {
        let listed =
            parse_alternates(b"# note\n\n../a/objects\n\"with \\\"quote\\\" \\101\"\n/abs")
                .unwrap();
        let want: Vec<PathBuf> = ["../a/objects", "with \"quote\" A", "/abs"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(listed, want);
        assert_eq!(parse_alternates(b""), Some(Vec::new()));
        assert_eq!(parse_alternates(b"\xff\n"), None);
        // A quote that does not close is a path as written.
        assert_eq!(
            parse_alternates(b"\"open\n"),
            Some(vec![PathBuf::from("\"open")])
        );
    }
}
