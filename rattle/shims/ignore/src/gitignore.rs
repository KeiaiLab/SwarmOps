//! Gitignore lines and the paths they match, as the `ignore` crate's module of this name reads
//! them.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::glob;
use super::{Error, Match};

/// How many steps the patterns of one matcher may compile to. The crate bounds the size of its
/// compiled patterns too (at ten mebibytes of automaton); no ignore file comes near either.
const MAX_STEPS: usize = 1 << 22;

/// One pattern of a matcher: a line that was no comment and not blank.
#[derive(Clone, Debug)]
pub struct Glob {
    /// The file the line came from, when it came from one.
    from: Option<PathBuf>,
    /// The line, its trailing spaces cut.
    original: String,
    /// The glob the line stands for, matched against a path below the matcher's root.
    actual: String,
    /// Whether the line began with `!`.
    is_whitelist: bool,
    /// Whether the line ended with `/`.
    is_only_dir: bool,
}

impl Glob {
    /// The file the line came from, when it came from one.
    #[must_use]
    pub fn from(&self) -> Option<&Path> {
        self.from.as_deref()
    }

    /// The line as written, its trailing spaces cut.
    #[must_use]
    pub fn original(&self) -> &str {
        &self.original
    }

    /// The glob the line stands for.
    #[must_use]
    pub fn actual(&self) -> &str {
        &self.actual
    }

    /// Whether the line keeps what it matches (it began with `!`).
    #[must_use]
    pub fn is_whitelist(&self) -> bool {
        self.is_whitelist
    }

    /// Whether the line matches directories alone (it ended with `/`).
    #[must_use]
    pub fn is_only_dir(&self) -> bool {
        self.is_only_dir
    }
}

/// The patterns of one directory, in the order they were added: the last one that matches a
/// path decides.
#[derive(Clone, Debug)]
pub struct Gitignore {
    /// The directory the patterns are relative to.
    root: PathBuf,
    /// The patterns, each with its compiled glob.
    globs: Vec<(Glob, glob::Glob)>,
}

impl Gitignore {
    /// A matcher with no pattern, which matches nothing.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            root: PathBuf::new(),
            globs: Vec::new(),
        }
    }

    /// Whether the matcher has no pattern.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.globs.is_empty()
    }

    /// What the patterns say of `path` itself, a directory when `is_dir`. The path is below the
    /// root, or relative to it; its parents are not looked at.
    pub fn matched<P: AsRef<Path>>(&self, path: P, is_dir: bool) -> Match<&Glob> {
        self.matched_stripped(self.strip(path.as_ref()), is_dir)
    }

    /// What the patterns say of `path` or, when nothing, of the nearest directory above it that
    /// they say something of.
    ///
    /// # Panics
    ///
    /// When `path`, the root cut from its front, is still absolute.
    pub fn matched_path_or_any_parents<P: AsRef<Path>>(
        &self,
        path: P,
        is_dir: bool,
    ) -> Match<&Glob> {
        if self.is_empty() {
            return Match::None;
        }
        let mut path = self.strip(path.as_ref());
        assert!(!path.has_root(), "path is expected to be under the root");
        let own = self.matched_stripped(path, is_dir);
        if !own.is_none() {
            return own;
        }
        while let Some(parent) = path.parent() {
            let above = self.matched_stripped(parent, true);
            if !above.is_none() {
                return above;
            }
            path = parent;
        }
        Match::None
    }

    /// What the patterns say of `path`, which is relative to the root.
    fn matched_stripped(&self, path: &Path, is_dir: bool) -> Match<&Glob> {
        if self.is_empty() {
            return Match::None;
        }
        let candidate = glob::Candidate::new(path.as_os_str().as_bytes());
        for (glob, compiled) in self.globs.iter().rev() {
            if (is_dir || !glob.is_only_dir) && compiled.is_match(&candidate) {
                return if glob.is_whitelist {
                    Match::Whitelist(glob)
                } else {
                    Match::Ignore(glob)
                };
            }
        }
        Match::None
    }

    /// `path` without a leading `./` and, when it has a directory part, without the root at its
    /// front. The root is cut as bytes, as the crate cuts it.
    fn strip<'a>(&self, path: &'a Path) -> &'a Path {
        let mut bytes = path.as_os_str().as_bytes();
        if let Some(rest) = bytes.strip_prefix(b"./") {
            bytes = rest;
        }
        if self.root != Path::new(".")
            && bytes.contains(&b'/')
            && let Some(rest) = bytes.strip_prefix(self.root.as_os_str().as_bytes())
        {
            bytes = rest.strip_prefix(b"/").unwrap_or(rest);
        }
        Path::new(OsStr::from_bytes(bytes))
    }
}

/// Collects the lines of a [`Gitignore`].
#[derive(Clone, Debug)]
pub struct GitignoreBuilder {
    /// The directory the patterns are relative to.
    root: PathBuf,
    /// The patterns so far.
    globs: Vec<(Glob, glob::Glob)>,
}

impl GitignoreBuilder {
    /// A builder of the patterns of directory `root`.
    pub fn new<P: AsRef<Path>>(root: P) -> Self {
        let root = root.as_ref();
        let bytes = root.as_os_str().as_bytes();
        let bytes = bytes.strip_prefix(b"./").unwrap_or(bytes);
        Self {
            root: PathBuf::from(OsStr::from_bytes(bytes)),
            globs: Vec::new(),
        }
    }

    /// The matcher of the lines added so far.
    ///
    /// # Errors
    ///
    /// When the patterns are too large to compile.
    pub fn build(&self) -> Result<Gitignore, Error> {
        let steps: usize = self
            .globs
            .iter()
            .map(|(_, compiled)| compiled.steps())
            .sum();
        if steps > MAX_STEPS {
            return Err(Error::Glob {
                glob: None,
                err: format!("the patterns compile to {steps} steps, more than {MAX_STEPS}"),
            });
        }
        Ok(Gitignore {
            root: self.root.clone(),
            globs: self.globs.clone(),
        })
    }

    /// Adds every line of the file `path`. A line that is no pattern is left out and reported,
    /// with its number; reading stops at a line that is not UTF-8.
    pub fn add<P: AsRef<Path>>(&mut self, path: P) -> Option<Error> {
        let path = path.as_ref();
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) => return Some(Error::Io(error).with_path(path)),
        };
        let mut errors = Vec::new();
        for (at, line) in BufReader::new(file).lines().enumerate() {
            let number = u64::try_from(at).map_or(u64::MAX, |at| at.saturating_add(1));
            let line = match line {
                Ok(line) => line,
                Err(error) => {
                    errors.push(Error::Io(error).tagged(path, number));
                    break;
                }
            };
            let line = if at == 0 {
                line.trim_start_matches('\u{feff}')
            } else {
                &line
            };
            if let Err(error) = self.add_line(Some(path.to_path_buf()), line) {
                errors.push(error.tagged(path, number));
            }
        }
        Error::fold(errors)
    }

    /// Adds one line, which came from the file `from` if from one. A comment or a blank line
    /// adds nothing.
    ///
    /// # Errors
    ///
    /// When the line is no pattern.
    pub fn add_line(&mut self, from: Option<PathBuf>, line: &str) -> Result<&mut Self, Error> {
        // 1. Comments, trailing spaces unless the last is escaped, blank lines.
        if line.starts_with('#') {
            return Ok(self);
        }
        let line = if line.ends_with("\\ ") {
            line
        } else {
            line.trim_end()
        };
        if line.is_empty() {
            return Ok(self);
        }
        let original = line.to_owned();

        // 2. The marks around the glob: an escaped first character, `!`, a leading `/`, and a
        //    trailing `/`.
        let mut line = line;
        let mut is_whitelist = false;
        let mut anchored = false;
        if line.starts_with("\\!") || line.starts_with("\\#") {
            line = &line[1..];
            anchored = line.starts_with('/');
        } else {
            if let Some(rest) = line.strip_prefix('!') {
                is_whitelist = true;
                line = rest;
            }
            if let Some(rest) = line.strip_prefix('/') {
                anchored = true;
                line = rest;
            }
        }
        let mut is_only_dir = false;
        if let Some(rest) = line.strip_suffix('/') {
            is_only_dir = true;
            line = rest.strip_suffix('\\').unwrap_or(rest);
        }

        // 3. The glob: a line with no `/` matches at any depth, and `dir/**` what is inside.
        let mut actual = line.to_owned();
        let anywhere = actual.starts_with("**/") || actual == "**";
        if !anchored && !line.contains('/') && !anywhere {
            actual = format!("**/{actual}");
        }
        if actual.ends_with("/**") {
            actual.push_str("/*");
        }
        let compiled = glob::Glob::new(&actual).map_err(|error| Error::Glob {
            glob: Some(original.clone()),
            err: error.to_string(),
        })?;
        let glob = Glob {
            from,
            original,
            actual,
            is_whitelist,
            is_only_dir,
        };
        self.globs.push((glob, compiled));
        Ok(self)
    }
}
