//! A snapshot: where its file is, what the file holds, and whether a value matches it.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// How many assertions without a name each function has made so far, by module and name.
static UNNAMED: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// Whether each name that a function gave a snapshot came from a function `test_<name>`.
static PREFIXED: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());

/// Where an assertion stands.
#[derive(Clone, Copy, Debug)]
pub struct Site<'a> {
    /// The name of a type declared where the assertion is, which has the function's path.
    type_name: &'a str,
    /// The path of the module, the crate first.
    module_path: &'a str,
    /// The file, as the compiler names it.
    file: &'a str,
    /// The line.
    line: u32,
    /// The folder of the package, if the build told the crate.
    manifest_dir: Option<&'a str>,
    /// The name Cargo gives the crate, if the build told the crate.
    crate_name: Option<&'a str>,
}

impl<'a> Site<'a> {
    /// The place of `line` of `file`, in the module `module_path`, where a type is named
    /// `type_name`.
    #[must_use]
    pub const fn new(type_name: &'a str, module_path: &'a str, file: &'a str, line: u32) -> Self {
        Self {
            type_name,
            module_path,
            file,
            line,
            manifest_dir: None,
            crate_name: None,
        }
    }

    /// The same place, in the package whose folder is `manifest_dir` and in the crate that
    /// Cargo names `crate_name`.
    #[must_use]
    pub const fn in_package(
        mut self,
        manifest_dir: Option<&'a str>,
        crate_name: Option<&'a str>,
    ) -> Self {
        self.manifest_dir = manifest_dir;
        self.crate_name = crate_name;
        self
    }

    /// The name of the function the assertion is in: the last part of the type's path that is a
    /// function, and neither the type itself nor a closure or a block.
    fn function(&self) -> &'a str {
        self.type_name
            .rsplit("::")
            .skip(1)
            .find(|part| {
                let block = part
                    .strip_prefix("block-")
                    .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()));
                !block && *part != "{{closure}}"
            })
            .unwrap_or("")
    }

    /// The module as a snapshot's file names it: its path with `__` between the parts, and the
    /// crate under the name Cargo gives it.
    fn module(&self) -> String {
        let (krate, rest) = match self.module_path.split_once("::") {
            Some((krate, rest)) => (krate, Some(rest)),
            None => (self.module_path, None),
        };
        let mut parts = vec![self.crate_name.unwrap_or(krate)];
        parts.extend(rest.into_iter().flat_map(|rest| rest.split("::")));
        parts.join("__")
    }

    /// The name of the function's next snapshot without a name: the function's, less a leading
    /// `test_`, and from the second one on a count after it.
    fn next_name(&self) -> String {
        let function = self.function();
        let (name, prefixed) = match function.strip_prefix("test_") {
            Some(name) => (name, true),
            None => (function, false),
        };
        let key = format!("{}::{name}", self.module());

        let mut names = PREFIXED.lock().unwrap_or_else(PoisonError::into_inner);
        let before = *names.entry(key.clone()).or_insert(prefixed);
        drop(names);
        assert!(
            before == prefixed,
            "Insta snapshot name clash detected between '{name}' and 'test_{name}' in '{}'. \
             Rename one function.",
            self.module_path
        );

        let mut counts = UNNAMED.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(key).or_insert(0);
        *count += 1;
        if *count == 1 {
            name.to_owned()
        } else {
            format!("{name}-{count}")
        }
    }

    /// The folder the file's path starts from: nothing for a path from the root, and else the
    /// nearest folder at or above the package's that has the file, which under Cargo is the
    /// workspace's.
    fn root(&self) -> PathBuf {
        let file = Path::new(self.file);
        if file.is_absolute() {
            return PathBuf::new();
        }
        let mut folder = self.manifest_dir.map(Path::new);
        while let Some(above) = folder {
            if above.join(file).is_file() {
                return above.to_path_buf();
            }
            folder = above.parent();
        }
        PathBuf::new()
    }

    /// The file of the snapshot `name`.
    fn snapshot_file(&self, name: &str) -> PathBuf {
        let beside = Path::new(self.file).parent().unwrap_or(Path::new(""));
        let file_name = format!(
            "{}__{}.snap",
            self.module(),
            name.replace(['/', '\\'], "__")
        );
        self.root().join(beside).join("snapshots").join(file_name)
    }
}

/// Why a value does not hold to its snapshot.
#[derive(Debug)]
pub struct Mismatch {
    /// The snapshot's name.
    name: String,
    /// The line of the assertion.
    line: u32,
    /// The snapshot's file.
    file: PathBuf,
    /// What is wrong, for a reader.
    reason: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "snapshot assertion for '{}' failed in line {}",
            self.name, self.line
        )
    }
}

impl Mismatch {
    /// The snapshot's file and what is wrong with it or with the value.
    fn report(&self) -> String {
        format!("snapshot {}\n{}", self.file.display(), self.reason)
    }
}

/// The value a snapshot file holds, whose whole text is `text`: what follows the header, each
/// line less its line end, with `\n` between the lines.
fn stored(text: &str) -> Result<String, String> {
    let mut lines = text.split_inclusive('\n');
    let mut binary = false;
    if lines.next().is_some_and(|first| first.trim_end() == "---") {
        // The header the crate writes: YAML up to the next line of three dashes.
        for line in lines.by_ref() {
            if line.trim_end() == "---" {
                break;
            }
            binary |= line.trim_end() == "snapshot_kind: binary";
        }
    } else {
        // The header of the crate's first versions: lines up to an empty one.
        for line in lines.by_ref() {
            if line.trim_end().is_empty() {
                break;
            }
        }
    }
    if binary {
        return Err(String::from(
            "it is a binary snapshot, which this build cannot read",
        ));
    }
    let rest: String = lines.collect();
    Ok(rest.lines().collect::<Vec<_>>().join("\n"))
}

/// A value as it is compared: without the white space at its end, and with `\n` for `\r\n`.
fn normal(value: &str) -> String {
    value.trim_end().replace("\r\n", "\n")
}

/// A value as the crate's first versions compared it: also without the line ends at its start
/// and without a first line of three dashes.
fn legacy(value: &str) -> String {
    let value = normal(value);
    let value = value.trim_start_matches(['\r', '\n']);
    value.strip_prefix("---\n").unwrap_or(value).to_owned()
}

/// Whether the value `new` holds to the snapshot's value `old`.
fn matches(old: &str, new: &str) -> bool {
    normal(old) == normal(new) || legacy(old) == legacy(new)
}

/// The lines of `old` and `new` from the first that differs to the last, the snapshot's after
/// `-` and the value's after `+`, with the numbers of the lines they start at.
fn difference(old: &str, new: &str) -> String {
    let (old, new) = (normal(old), normal(new));
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same_before = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let same_after = old[same_before..]
        .iter()
        .rev()
        .zip(new[same_before..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut shown = format!(
        "the snapshot (-) and the value (+) differ from line {} on, and their last {same_after} \
         lines are the same\n",
        same_before + 1
    );
    for (mark, lines) in [('-', &old), ('+', &new)] {
        for line in &lines[same_before..lines.len() - same_after] {
            shown.push(mark);
            shown.push_str(line);
            shown.push('\n');
        }
    }
    shown
}

/// Holds `content` to the snapshot `name` of the assertion at `site`, or to the function's next
/// snapshot without a name.
///
/// # Errors
///
/// What is wrong: the snapshot has no file, the file cannot be read, or its value differs.
pub fn check(name: Option<&str>, content: &str, site: &Site<'_>) -> Result<(), Mismatch> {
    let name = name.map_or_else(|| site.next_name(), str::to_owned);
    let file = site.snapshot_file(&name);
    let outcome = match fs::read_to_string(&file) {
        Ok(text) => stored(&text).and_then(|old| {
            if matches(&old, content) {
                Ok(())
            } else {
                Err(difference(&old, content))
            }
        }),
        Err(error) => Err(format!(
            "it cannot be read ({error}); this build writes no snapshot: Cargo's does"
        )),
    };
    outcome.map_err(|reason| Mismatch {
        name,
        line: site.line,
        file,
        reason,
    })
}

/// Holds `content` to its snapshot as [`check`] does, and panics if it does not hold, after it
/// has written why to the standard error.
///
/// # Panics
///
/// If the value differs from its snapshot, or has none that can be read.
pub fn assert_snapshot(name: Option<&str>, content: &str, site: &Site<'_>) {
    if let Err(mismatch) = check(name, content, site) {
        eprintln!("{}", mismatch.report());
        panic!("{mismatch}");
    }
}
