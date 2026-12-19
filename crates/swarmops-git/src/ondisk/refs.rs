//! Reads a repository's references ("refs") straight from its files: the loose ref files under
//! the git directory and the `packed-refs` table.
//!
//! The answers are meant to be the ones gix-ref's file store gives through gix: the same lookup
//! order for short names, the same split between the per-work-tree git directory and the common
//! directory, the same tolerance when parsing loose ref files and `packed-refs`, and the same
//! iteration order. Only SHA-1 repositories are read. Names and symbolic targets are kept as
//! `String`, so a name that is not UTF-8 is reported as malformed instead of being returned.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use super::refname;

/// The number of hexadecimal digits of an object id.
const HEX_LEN: usize = 40;
/// The largest loose ref file that is read.
const MAX_LOOSE_BYTES: u64 = 16 * 1024 * 1024;
/// The largest `packed-refs` file that is read.
const MAX_PACKED_BYTES: u64 = 1024 * 1024 * 1024;
/// How many bytes of a name or of bad content an error quotes at most.
const QUOTE_LIMIT: usize = 200;
/// How many symbolic references are followed before giving up.
const MAX_REF_DEPTH: usize = 5;
/// How many malformed `packed-refs` lines one listing reports before it stops reading the table.
const MAX_BAD_PACKED_LINES: usize = 1024;
/// The start of the header line of `packed-refs`.
const PACKED_HEADER: &[u8] = b"# pack-refs with: ";

/// What a reference points at.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Target {
    /// The reference names this object id directly.
    Object([u8; 20]),
    /// The reference points at another reference, given by its full name.
    Symbolic(String),
}

/// A reference as it was found: its name and what it points at.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Reference {
    /// The full name the reference was found under.
    pub name: String,
    /// What the reference points at.
    pub target: Target,
}

/// Why a reference could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefError {
    /// The given name or prefix is not acceptable as a reference name.
    InvalidName(String),
    /// A reference that had to exist does not: the name is the missing one.
    NotFound(String),
    /// A ref file or a `packed-refs` record does not have the expected form.
    Malformed {
        /// The reference, or the file, that is malformed.
        name: String,
        /// What is wrong, quoting only a short part of the content.
        reason: String,
    },
    /// Symbolic references form a cycle or a chain that is too long: the name is where it stopped.
    TooDeep(String),
    /// A file or directory could not be read.
    Io {
        /// What was being read.
        what: String,
        /// The reason the system gave.
        reason: String,
    },
}

impl RefError {
    /// Whether the error says that a given name was not acceptable.
    pub fn is_validation(&self) -> bool {
        matches!(self, RefError::InvalidName(_))
    }

    /// Whether the error says that a reference does not exist.
    pub fn is_not_found(&self) -> bool {
        matches!(self, RefError::NotFound(_))
    }
}

impl fmt::Display for RefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RefError::InvalidName(name) => write!(f, "'{name}' is not a valid reference name"),
            RefError::NotFound(name) => write!(f, "the reference '{name}' does not exist"),
            RefError::Malformed { name, reason } => write!(f, "'{name}' is malformed: {reason}"),
            RefError::TooDeep(name) => {
                write!(
                    f,
                    "symbolic references are cyclic or nested too deeply at '{name}'"
                )
            }
            RefError::Io { what, reason } => write!(f, "could not read {what}: {reason}"),
        }
    }
}

impl std::error::Error for RefError {}

/// Reads the references of one repository, as seen from one of its work trees.
#[derive(Debug)]
#[non_exhaustive]
pub struct RefStore {
    /// The git directory of this work tree: `HEAD` and the other per-work-tree refs.
    git_dir: PathBuf,
    /// The directory shared by all work trees, when it is not the git directory itself.
    common_dir: Option<PathBuf>,
    /// The `packed-refs` table as last read, with what the file looked like then.
    packed: RefCell<Option<(Stamp, Loaded)>>,
}

impl RefStore {
    /// Makes a store over `git_dir`, the git directory of one work tree, and `common_dir`, the
    /// directory holding `refs/` and `packed-refs` for all work trees. For a repository's main
    /// work tree or a bare repository both are the same path. Nothing is read yet.
    pub fn new(git_dir: PathBuf, common_dir: PathBuf) -> RefStore {
        let common_dir = if common_dir == git_dir {
            None
        } else {
            Some(common_dir)
        };
        RefStore {
            git_dir,
            common_dir,
            packed: RefCell::new(None),
        }
    }

    /// Finds one reference by a full or shortened `name`, trying in this order the name as
    /// given, `refs/<name>`, `refs/tags/<name>`, `refs/heads/<name>`, `refs/remotes/<name>`
    /// and `refs/remotes/<name>/HEAD`, each first as a loose file and then in `packed-refs`.
    /// Gives `None` when nothing matches.
    pub fn find(&self, name: &str) -> Result<Option<Reference>, RefError> {
        let packed = self.packed()?;
        let packed = packed.as_deref();
        if !refname::is_partial_name(name.as_bytes()) {
            return Err(RefError::InvalidName(quote(name.as_bytes())));
        }
        self.find_verified(name, packed)
    }

    /// Follows `reference` through symbolic references until one names an object, and gives that
    /// object id. Tags are not peeled. A missing link is `NotFound`; a cycle, or a chain that
    /// reaches five references, is `TooDeep`.
    pub fn follow(&self, reference: &Reference) -> Result<[u8; 20], RefError> {
        let packed = self.packed()?;
        let packed = packed.as_deref();
        let mut target = match &reference.target {
            Target::Object(id) => return Ok(*id),
            Target::Symbolic(name) => name.clone(),
        };
        if !refname::is_full_name(target.as_bytes()) {
            return Err(RefError::InvalidName(quote(target.as_bytes())));
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        loop {
            let Some(next) = self.find_verified(&target, packed)? else {
                return Err(RefError::NotFound(clip(&target)));
            };
            if seen.contains(&next.name) {
                return Err(RefError::TooDeep(clip(&next.name)));
            }
            seen.insert(next.name.clone());
            if seen.len() >= MAX_REF_DEPTH {
                return Err(RefError::TooDeep(clip(&next.name)));
            }
            match next.target {
                Target::Object(id) => return Ok(id),
                Target::Symbolic(name) => target = name,
            }
        }
    }

    /// Lists the loose and packed references whose full name starts with `prefix`, a loose
    /// reference hiding the packed one of the same name. A prefix ending in `/` names a
    /// directory to list; any other prefix lists its parent directory and keeps the names that
    /// start with it. A loose reference that cannot be read or parsed is an `Err` item.
    pub fn prefixed(&self, prefix: &str) -> Result<Vec<Result<Reference, RefError>>, RefError> {
        let packed = self.packed()?;
        let packed = packed.as_deref();
        if !prefix_is_valid(prefix) {
            return Err(RefError::InvalidName(quote(prefix.as_bytes())));
        }
        let packed_items = match packed {
            Some(packed) => Some(packed.list_prefixed(prefix.as_bytes())?),
            None => None,
        };
        let git_items = loose_names(&self.git_dir, prefix);
        let common_items = self
            .common_dir
            .as_ref()
            .map(|common_dir| loose_names(common_dir, prefix));
        Ok(overlay(
            &git_items,
            common_items.as_deref(),
            packed_items.as_deref(),
        ))
    }

    /// Gives the full name of the reference `HEAD` points at, also when that branch does not
    /// exist yet, or `None` when `HEAD` names an object directly.
    pub fn head_name(&self) -> Result<Option<String>, RefError> {
        let packed = self.packed()?;
        let packed = packed.as_deref();
        let Some(head) = self.find_verified("HEAD", packed)? else {
            return Err(RefError::NotFound(String::from("HEAD")));
        };
        match head.target {
            Target::Object(_) => Ok(None),
            Target::Symbolic(branch) => match self.find_verified(&branch, packed)? {
                Some(found) => Ok(Some(found.name)),
                None => Ok(Some(branch)),
            },
        }
    }

    /// The directory that holds the shared references and `packed-refs`.
    fn common(&self) -> &Path {
        self.common_dir.as_deref().unwrap_or(&self.git_dir)
    }

    /// The `packed-refs` table: read on first use, and again whenever the file's length,
    /// modification time or file number is no longer what it was, since git and this crate's
    /// own writer replace the file by renaming a new one over it.
    fn packed(&self) -> Result<Option<Arc<Packed>>, RefError> {
        let path = self.common().join("packed-refs");
        let stamp = fs::metadata(&path).ok().map(|metadata| {
            (
                metadata.len(),
                metadata.modified().ok(),
                file_number(&metadata),
            )
        });
        let mut cached = self.packed.borrow_mut();
        match &*cached {
            Some((read_at, loaded)) if *read_at == stamp => loaded.clone(),
            _ => {
                let loaded = Packed::load(&path).map(|packed| packed.map(Arc::new));
                *cached = Some((stamp, loaded.clone()));
                loaded
            }
        }
    }

    /// Looks `name` up by git's rules without checking the name itself.
    fn find_verified(
        &self,
        name: &str,
        packed: Option<&Packed>,
    ) -> Result<Option<Reference>, RefError> {
        let pseudo = is_pseudo_ref(name);
        for consider_pseudo_ref in [true, false] {
            if !consider_pseudo_ref && !pseudo {
                break;
            }
            for inbetween in ["", "tags", "heads", "remotes"] {
                let full = full_name_for(name, inbetween, consider_pseudo_ref);
                if let Some(found) = self.find_full(full, packed)? {
                    return Ok(Some(found));
                }
                if consider_pseudo_ref && pseudo {
                    break;
                }
            }
        }
        if name == "HEAD" {
            return Ok(None);
        }
        let with_head = format!("{name}/HEAD");
        self.find_full(full_name_for(&with_head, "remotes", true), None)
    }

    /// Reads the reference of exactly this full name: its loose file, or else its packed record.
    fn find_full(
        &self,
        full: String,
        packed: Option<&Packed>,
    ) -> Result<Option<Reference>, RefError> {
        let path = self.loose_path(&full)?;
        match read_file(&path, MAX_LOOSE_BYTES)? {
            FileRead::Content(content) => {
                let target = parse_loose(&full, &content)?;
                Ok(Some(Reference { name: full, target }))
            }
            FileRead::Blocked => Ok(None),
            FileRead::Missing | FileRead::Directory => match (packed, packed_lookup_name(&full)) {
                (Some(packed), Some(lookup)) => packed.find(lookup.as_bytes()),
                _ => Ok(None),
            },
        }
    }

    /// The file a loose reference of this full name lives in.
    fn loose_path(&self, full: &str) -> Result<PathBuf, RefError> {
        let (in_git_dir, relative) = match category_and_short_name(full) {
            None => (false, full),
            Some((category, short)) => match category {
                Category::Tag
                | Category::LocalBranch
                | Category::RemoteBranch
                | Category::Note
                | Category::LinkedPseudoRef => (false, full),
                Category::MainRef | Category::MainPseudoRef => (false, short),
                Category::LinkedRef => {
                    if category_of(short).is_some_and(Category::is_worktree_private) {
                        (false, full)
                    } else {
                        (false, short)
                    }
                }
                Category::PseudoRef
                | Category::Bisect
                | Category::Rewritten
                | Category::WorktreePrivate => (true, full),
            },
        };
        let escapes = relative.is_empty()
            || relative.starts_with('/')
            || relative.contains('\0')
            || relative.split('/').any(|part| part == "." || part == "..");
        if escapes {
            return Err(RefError::InvalidName(quote(full.as_bytes())));
        }
        let base = if in_git_dir {
            &self.git_dir
        } else {
            self.common()
        };
        Ok(base.join(relative))
    }
}

/// The kinds of names that are stored or looked up in a special way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    /// `refs/tags/…`
    Tag,
    /// `refs/heads/…`
    LocalBranch,
    /// `refs/remotes/…`
    RemoteBranch,
    /// `refs/notes/…`
    Note,
    /// `refs/bisect/…`
    Bisect,
    /// `refs/worktree/…`
    WorktreePrivate,
    /// `refs/rewritten/…`
    Rewritten,
    /// A name of capitals and underscores only, like `HEAD`.
    PseudoRef,
    /// `main-worktree/HEAD` and the like.
    MainPseudoRef,
    /// `main-worktree/refs/…`
    MainRef,
    /// `worktrees/<id>/HEAD` and the like.
    LinkedPseudoRef,
    /// `worktrees/<id>/refs/…`
    LinkedRef,
}

impl Category {
    /// Whether references of this kind belong to one work tree only.
    fn is_worktree_private(self) -> bool {
        matches!(
            self,
            Category::MainPseudoRef
                | Category::PseudoRef
                | Category::LinkedPseudoRef
                | Category::WorktreePrivate
                | Category::Rewritten
                | Category::Bisect
        )
    }
}

/// Whether `name` consists of capitals and underscores only.
fn is_pseudo_ref(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
}

/// Classifies a full name and gives the name with the kind's prefix removed.
fn category_and_short_name(name: &str) -> Option<(Category, &str)> {
    if let Some(short) = name.strip_prefix("refs/tags/") {
        return Some((Category::Tag, short));
    }
    if let Some(short) = name.strip_prefix("refs/heads/") {
        return Some((Category::LocalBranch, short));
    }
    if let Some(short) = name.strip_prefix("refs/remotes/") {
        return Some((Category::RemoteBranch, short));
    }
    if let Some(short) = name.strip_prefix("refs/") {
        if short.starts_with("notes/") {
            return Some((Category::Note, short));
        }
        if short.starts_with("bisect/") {
            return Some((Category::Bisect, short));
        }
        if short.starts_with("worktree/") {
            return Some((Category::WorktreePrivate, short));
        }
        if short.starts_with("rewritten/") {
            return Some((Category::Rewritten, short));
        }
    }
    if is_pseudo_ref(name) {
        return Some((Category::PseudoRef, name));
    }
    if let Some(short) = name.strip_prefix("main-worktree/") {
        if short.starts_with("refs/") {
            return Some((Category::MainRef, short));
        }
        return is_pseudo_ref(short).then_some((Category::MainPseudoRef, short));
    }
    if let Some(rest) = name.strip_prefix("worktrees/") {
        let (_worktree, short) = rest.split_once('/')?;
        if short.starts_with("refs/") {
            return Some((Category::LinkedRef, short));
        }
        return is_pseudo_ref(short).then_some((Category::LinkedPseudoRef, short));
    }
    None
}

/// Classifies a full name.
fn category_of(name: &str) -> Option<Category> {
    category_and_short_name(name).map(|(category, _)| category)
}

/// Whether a name given for lookup is taken as it is instead of being put under `refs/`.
fn looks_like_full_name(name: &str, consider_pseudo_ref: bool) -> bool {
    name.starts_with("refs/")
        || name.starts_with("main-worktree/")
        || name.starts_with("worktrees/")
        || (consider_pseudo_ref && is_pseudo_ref(name))
}

/// Builds the full name to try for the looked-up `name` in the directory `inbetween`.
fn full_name_for(name: &str, inbetween: &str, consider_pseudo_ref: bool) -> String {
    let mut full = String::new();
    if !looks_like_full_name(name, consider_pseudo_ref) {
        full.push_str("refs/");
    }
    if !inbetween.is_empty() {
        full.push_str(inbetween);
        full.push('/');
    }
    full.push_str(name);
    full
}

/// The name under which a full name is recorded in `packed-refs`, if such names are packed.
fn packed_lookup_name(full: &str) -> Option<&str> {
    match category_and_short_name(full) {
        None => Some(full),
        Some((category, short)) => match category {
            Category::MainRef | Category::LinkedRef => Some(short),
            Category::Tag
            | Category::RemoteBranch
            | Category::LocalBranch
            | Category::Bisect
            | Category::Rewritten
            | Category::Note => Some(full),
            Category::MainPseudoRef
            | Category::PseudoRef
            | Category::LinkedPseudoRef
            | Category::WorktreePrivate => None,
        },
    }
}

/// Shows at most the first bytes of `bytes`, with everything but plain text escaped.
fn quote(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes.iter().take(QUOTE_LIMIT) {
        if b == b' ' || (b.is_ascii_graphic() && b != b'\\') {
            out.push(char::from(b));
        } else {
            out.push_str("\\x");
            out.push(hex_digit(b >> 4));
            out.push(hex_digit(b & 0x0f));
        }
    }
    if bytes.len() > QUOTE_LIMIT {
        out.push_str("...");
    }
    out
}

/// The lower-case hexadecimal digit for a value below sixteen.
fn hex_digit(value: u8) -> char {
    char::from_digit(u32::from(value), 16).unwrap_or('?')
}

/// Keeps a name short enough for an error.
fn clip(name: &str) -> String {
    if name.len() <= QUOTE_LIMIT {
        return String::from(name);
    }
    let mut out: String = name.chars().take(QUOTE_LIMIT).collect();
    out.push_str("...");
    out
}

/// An error about the file at `path`.
fn io_error(path: &Path, reason: &str) -> RefError {
    RefError::Io {
        what: clip(&path.to_string_lossy()),
        reason: clip(reason),
    }
}

/// What reading a file gave.
enum FileRead {
    /// There is no such file.
    Missing,
    /// A file is in the way where the path needs a directory.
    Blocked,
    /// The path is a directory.
    Directory,
    /// The content of the regular file.
    Content(Vec<u8>),
}

/// Reads the regular file at `path`, refusing anything larger than `limit` bytes and anything
/// that is neither a regular file nor a directory.
fn read_file(path: &Path, limit: u64) -> Result<FileRead, RefError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) => return absent_or_error(path, &err),
    };
    if metadata.is_dir() {
        return Ok(FileRead::Directory);
    }
    if !metadata.is_file() {
        return Err(io_error(path, "not a regular file"));
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) => return absent_or_error(path, &err),
    };
    let mut content = Vec::new();
    if let Err(err) = file.take(limit.saturating_add(1)).read_to_end(&mut content) {
        return Err(io_error(path, &err.to_string()));
    }
    if u64::try_from(content.len()).map_or(true, |len| len > limit) {
        return Err(io_error(path, "the file is too large"));
    }
    Ok(FileRead::Content(content))
}

/// Tells a path that names nothing from a path that cannot be read.
fn absent_or_error(path: &Path, err: &io::Error) -> Result<FileRead, RefError> {
    match err.kind() {
        io::ErrorKind::NotFound => Ok(FileRead::Missing),
        io::ErrorKind::NotADirectory => Ok(FileRead::Blocked),
        _ => Err(io_error(path, &err.to_string())),
    }
}

/// The first forty bytes of `input` if they are all hexadecimal digits.
fn hex_prefix(input: &[u8]) -> Option<&[u8]> {
    let hex = input.get(..HEX_LEN)?;
    if hex.iter().all(u8::is_ascii_hexdigit) {
        Some(hex)
    } else {
        None
    }
}

/// The value of one hexadecimal digit.
fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// Turns forty hexadecimal digits into an object id.
fn id_from_hex(hex: &[u8]) -> Option<[u8; 20]> {
    if hex.len() != HEX_LEN {
        return None;
    }
    let mut id = [0u8; 20];
    for (byte, pair) in id.iter_mut().zip(hex.chunks(2)) {
        let high = hex_value(*pair.first()?)?;
        let low = hex_value(*pair.get(1)?)?;
        *byte = high * 16 + low;
    }
    Some(id)
}

/// Parses the content of the loose ref file of the reference `name`.
fn parse_loose(name: &str, content: &[u8]) -> Result<Target, RefError> {
    let malformed = |what: &str| RefError::Malformed {
        name: clip(name),
        reason: format!("{what}: '{}'", quote(content)),
    };
    if let Some(rest) = content.strip_prefix(b"ref: ".as_slice()) {
        let spaces = rest.iter().take_while(|b| **b == b' ').count();
        let rest = rest.get(spaces..).unwrap_or(&[]);
        let end = rest
            .iter()
            .position(|b| matches!(*b, b'\0' | b'\r' | b'\n'))
            .unwrap_or(rest.len());
        let target = rest.get(..end).unwrap_or(&[]);
        if target == b"refs/heads/.invalid" {
            return Err(malformed(
                "the repository keeps its references in another format",
            ));
        }
        if !refname::is_full_name(target) {
            return Err(RefError::InvalidName(quote(target)));
        }
        return match String::from_utf8(target.to_vec()) {
            Ok(target) => Ok(Target::Symbolic(target)),
            Err(_) => Err(malformed("the symbolic target is not UTF-8")),
        };
    }
    let id = hex_prefix(content).and_then(id_from_hex);
    let more_hex = content.get(HEX_LEN).is_some_and(u8::is_ascii_hexdigit);
    match id {
        Some(id) if !more_hex => Ok(Target::Object(id)),
        _ => Err(malformed("neither an object id nor 'ref: <name>'")),
    }
}

/// The length of the line ending `input` starts with.
fn newline_len(input: &[u8]) -> Option<usize> {
    if input.starts_with(b"\r\n") {
        Some(2)
    } else if input.first() == Some(&b'\n') {
        Some(1)
    } else {
        None
    }
}

/// Splits the first line off `input`: the line without its ending, and the bytes it took with it.
fn first_line(input: &[u8]) -> Option<(&[u8], usize)> {
    let end = input.iter().position(|b| matches!(*b, b'\r' | b'\n'))?;
    let ending = newline_len(input.get(end..)?)?;
    Some((input.get(..end)?, end.checked_add(ending)?))
}

/// Parses the header line of `packed-refs`: its length, and whether it promises sorted records.
fn packed_header(input: &[u8]) -> Option<(usize, bool)> {
    let rest = input.strip_prefix(PACKED_HEADER)?;
    let (traits, used) = first_line(rest)?;
    let sorted = traits.split(|b| *b == b' ').any(|token| token == b"sorted");
    Some((PACKED_HEADER.len().checked_add(used)?, sorted))
}

/// One record of `packed-refs`, as slices of the table.
#[derive(Clone, Copy, Debug)]
struct Record<'a> {
    /// The object id in hexadecimal.
    target: &'a [u8],
    /// The full name of the reference.
    name: &'a [u8],
    /// The peeled object id in hexadecimal, from the line starting with a caret.
    peeled: Option<&'a [u8]>,
}

impl Record<'_> {
    /// The reference this record describes.
    fn to_reference(self) -> Result<Reference, RefError> {
        let malformed = |what: &str| RefError::Malformed {
            name: String::from("packed-refs"),
            reason: format!("{what}: '{}'", quote(self.name)),
        };
        let Ok(name) = String::from_utf8(self.name.to_vec()) else {
            return Err(malformed("the reference name is not UTF-8"));
        };
        match id_from_hex(self.target) {
            Some(id) => Ok(Reference {
                name,
                target: Target::Object(id),
            }),
            None => Err(malformed("the object id is not hexadecimal")),
        }
    }
}

/// Why some bytes are not a record of `packed-refs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadRecord {
    /// The line does not have the form of a record.
    Shape,
    /// The line has the form of a record, but its name is not a valid reference name.
    Name,
}

/// Parses the record `input` starts with, and gives the bytes it took.
fn decode_record(input: &[u8]) -> Result<(Record<'_>, usize), BadRecord> {
    let target = hex_prefix(input).ok_or(BadRecord::Shape)?;
    if input.get(HEX_LEN) != Some(&b' ') {
        return Err(BadRecord::Shape);
    }
    let name_start = HEX_LEN.saturating_add(1);
    let (name, used) = input
        .get(name_start..)
        .and_then(first_line)
        .ok_or(BadRecord::Shape)?;
    if !refname::is_full_name(name) {
        return Err(BadRecord::Name);
    }
    let mut consumed = name_start.saturating_add(used);
    let after = input.get(consumed..).unwrap_or(&[]);
    let mut peeled = None;
    if after.first() == Some(&b'^') {
        let hex = after
            .get(1..)
            .and_then(hex_prefix)
            .ok_or(BadRecord::Shape)?;
        let ending = after
            .get(name_start..)
            .and_then(newline_len)
            .ok_or(BadRecord::Shape)?;
        consumed = consumed.saturating_add(name_start).saturating_add(ending);
        peeled = Some(hex);
    }
    Ok((
        Record {
            target,
            name,
            peeled,
        },
        consumed,
    ))
}

/// The name of the record `input` starts with, read without checking the name or the object id.
fn name_at_record_start(input: &[u8]) -> Option<&[u8]> {
    if input.get(HEX_LEN) != Some(&b' ') {
        return None;
    }
    let after = input.get(HEX_LEN.checked_add(1)?..)?;
    let end = after.iter().position(|b| matches!(*b, b'\r' | b'\n'))?;
    if end == 0 {
        return None;
    }
    if after.get(end) == Some(&b'\r') && after.get(end.checked_add(1)?) != Some(&b'\n') {
        return None;
    }
    after.get(..end)
}

/// The position of the last line feed in `input`.
fn last_newline(input: &[u8]) -> Option<usize> {
    input.iter().rposition(|b| *b == b'\n')
}

/// The offset at which the record containing `offset` starts; a peeled line counts to the record
/// before it.
fn record_start_at_offset(input: &[u8], offset: usize) -> usize {
    let before = input.get(..offset).unwrap_or(input);
    let Some(pos) = last_newline(before) else {
        return 0;
    };
    let candidate = pos.saturating_add(1);
    match input.get(candidate) {
        None => 0,
        Some(b'^') => {
            let earlier = input.get(..pos).unwrap_or(&[]);
            last_newline(earlier).map_or(0, |pos| pos.saturating_add(1))
        }
        Some(_) => candidate,
    }
}

/// Steps through the records of a `packed-refs` table.
struct PackedIter<'a> {
    /// What is left to read.
    cursor: &'a [u8],
    /// The prefix all yielded names must have; the first other name ends the iteration.
    prefix: Option<&'a [u8]>,
    /// The number reported for the next malformed line.
    line: usize,
}

impl<'a> PackedIter<'a> {
    /// Starts at `data`, skipping a header line if there is one.
    fn new(data: &'a [u8], prefix: Option<&'a [u8]>) -> Result<Self, RefError> {
        if data.first() == Some(&b'#') {
            let Some((used, _sorted)) = packed_header(data) else {
                return Err(bad_packed_header(data));
            };
            Ok(PackedIter {
                cursor: data.get(used..).unwrap_or(&[]),
                prefix,
                line: 2,
            })
        } else {
            Ok(PackedIter {
                cursor: data,
                prefix,
                line: 1,
            })
        }
    }

    /// The next record, or the error for the next line that is not one.
    fn next_record(&mut self) -> Option<Result<Record<'a>, RefError>> {
        if self.cursor.is_empty() {
            return None;
        }
        let bad = match decode_record(self.cursor) {
            Ok((record, used)) => {
                self.cursor = self.cursor.get(used..).unwrap_or(&[]);
                if self
                    .prefix
                    .is_some_and(|prefix| !record.name.starts_with(prefix))
                {
                    self.cursor = &[];
                    return None;
                }
                return Some(Ok(record));
            }
            Err(bad) => bad,
        };
        let line_len = self
            .cursor
            .iter()
            .position(|b| *b == b'\n')
            .map_or(self.cursor.len(), |pos| pos.saturating_add(1));
        let (failed, rest) = self.cursor.split_at(line_len.min(self.cursor.len()));
        self.cursor = rest;
        let line = self.line;
        self.line = self.line.saturating_add(1);
        let failed = failed.strip_suffix(b"\n".as_slice()).unwrap_or(failed);
        Some(Err(match bad {
            BadRecord::Name => RefError::InvalidName(quote(failed)),
            BadRecord::Shape => RefError::Malformed {
                name: String::from("packed-refs"),
                reason: format!("invalid record at line {line}: '{}'", quote(failed)),
            },
        }))
    }
}

/// The error for a `packed-refs` whose first line starts like a header but is not one.
fn bad_packed_header(data: &[u8]) -> RefError {
    let line = data.split(|b| *b == b'\n').next().unwrap_or(data);
    RefError::Malformed {
        name: String::from("packed-refs"),
        reason: format!("invalid header: '{}'", quote(line)),
    }
}

/// The number the file system gives the file of `metadata`, which a file renamed over another
/// does not share with it.
#[cfg(unix)]
fn file_number(metadata: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(metadata)
}

/// No file number where the system has none to give.
#[cfg(not(unix))]
fn file_number(_: &fs::Metadata) -> u64 {
    0
}

/// What a `packed-refs` file looked like when it was read: its length, its modification time
/// and its file number, or nothing where there was no file.
type Stamp = Option<(u64, Option<SystemTime>, u64)>;

/// A `packed-refs` table as read, or why it did not read; no table where there is no file.
type Loaded = Result<Option<Arc<Packed>>, RefError>;

/// The `packed-refs` table: records sorted by name, without the header.
#[derive(Debug)]
struct Packed {
    /// The file content, or the records written out again in sorted order.
    data: Vec<u8>,
    /// Where the records start in `data`.
    start: usize,
}

impl Packed {
    /// Reads the table at `path`; a missing file is no table.
    fn load(path: &Path) -> Result<Option<Packed>, RefError> {
        match read_file(path, MAX_PACKED_BYTES)? {
            FileRead::Missing => Ok(None),
            FileRead::Blocked => Err(io_error(path, "a file is in the way")),
            FileRead::Directory => Err(io_error(path, "is a directory")),
            FileRead::Content(data) => Packed::from_bytes(data).map(Some),
        }
    }

    /// Takes the content of a `packed-refs` file, sorting its records unless the header says
    /// they are sorted.
    fn from_bytes(data: Vec<u8>) -> Result<Packed, RefError> {
        let (start, sorted) = if data.first() == Some(&b'#') {
            match packed_header(&data) {
                Some(header) => header,
                None => return Err(bad_packed_header(&data)),
            }
        } else {
            (0, false)
        };
        if sorted {
            return Ok(Packed { data, start });
        }
        let mut records = Vec::new();
        let mut iter = PackedIter::new(data.get(start..).unwrap_or(&[]), None)?;
        while let Some(record) = iter.next_record() {
            records.push(record?);
        }
        records.sort_by(|a, b| a.name.cmp(b.name));
        let mut rewritten = Vec::new();
        for record in records {
            rewritten.extend_from_slice(record.target);
            rewritten.push(b' ');
            rewritten.extend_from_slice(record.name);
            rewritten.push(b'\n');
            if let Some(peeled) = record.peeled {
                rewritten.push(b'^');
                rewritten.extend_from_slice(peeled);
                rewritten.push(b'\n');
            }
        }
        Ok(Packed {
            data: rewritten,
            start: 0,
        })
    }

    /// The records.
    fn bytes(&self) -> &[u8] {
        self.data.get(self.start..).unwrap_or(&[])
    }

    /// Searches the record named `name` by halving over the bytes of the table, trusting that the
    /// records are sorted. `Ok` is the start of the matching record. `Err` says whether a line that
    /// is not a record was met, and where a record of this name would go.
    fn search(&self, name: &[u8]) -> Result<usize, (bool, usize)> {
        let all = self.bytes();
        let mut met_bad_line = false;
        let mut order_at = |offset: usize| -> Ordering {
            let start = record_start_at_offset(all, offset);
            let found =
                name_at_record_start(all.get(start..).unwrap_or(&[])).unwrap_or_else(|| {
                    met_bad_line = true;
                    &[]
                });
            found.cmp(name)
        };
        let mut size = all.len();
        if size == 0 {
            return Err((false, 0));
        }
        let mut base = 0usize;
        while size > 1 {
            let half = size / 2;
            let mid = base.saturating_add(half);
            if order_at(mid) != Ordering::Greater {
                base = mid;
            }
            size -= half;
        }
        match order_at(base) {
            Ordering::Equal => Ok(record_start_at_offset(all, base)),
            Ordering::Less => Err((
                met_bad_line,
                record_start_at_offset(all, base.saturating_add(1)),
            )),
            Ordering::Greater => Err((met_bad_line, record_start_at_offset(all, base))),
        }
    }

    /// Finds the record of exactly this full name.
    fn find(&self, name: &[u8]) -> Result<Option<Reference>, RefError> {
        let malformed = |what: &str| RefError::Malformed {
            name: String::from("packed-refs"),
            reason: format!("{what} while looking for '{}'", quote(name)),
        };
        match self.search(name) {
            Ok(start) => match decode_record(self.bytes().get(start..).unwrap_or(&[])) {
                Ok((record, _used)) => record.to_reference().map(Some),
                Err(_) => Err(malformed("malformed record")),
            },
            Err((true, _)) => Err(malformed("met a malformed record")),
            Err((false, _)) => Ok(None),
        }
    }

    /// Lists the records from the place where names starting with `prefix` would be, up to the
    /// first record whose name does not start with it.
    fn list_prefixed(&self, prefix: &[u8]) -> Result<Vec<Result<Reference, RefError>>, RefError> {
        let first = match self.search(prefix) {
            Ok(pos) | Err((_, pos)) => pos,
        };
        let mut iter = PackedIter::new(self.bytes().get(first..).unwrap_or(&[]), Some(prefix))?;
        let mut out = Vec::new();
        let mut bad_lines = 0usize;
        while let Some(record) = iter.next_record() {
            match record {
                Ok(record) => out.push(record.to_reference()),
                Err(err) => {
                    out.push(Err(err));
                    bad_lines = bad_lines.saturating_add(1);
                    if bad_lines >= MAX_BAD_PACKED_LINES {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Whether `prefix` is acceptable for listing: a relative path of ordinary components.
fn prefix_is_valid(prefix: &str) -> bool {
    if prefix.starts_with('/') {
        return false;
    }
    let mut first = true;
    for component in prefix.split('/') {
        let leading = first;
        first = false;
        if component.is_empty() || (component == "." && !leading) {
            continue;
        }
        if !component_is_valid(component.as_bytes()) {
            return false;
        }
    }
    true
}

/// Whether one path component of a prefix is ordinary: not relative, not a name of the git
/// directory in any disguise, and usable on every system.
fn component_is_valid(component: &[u8]) -> bool {
    if component.is_empty() || component == b"." || component == b".." {
        return false;
    }
    if component.contains(&b'\\') {
        return false;
    }
    if is_dot_git_hfs(component) || is_dot_git_ntfs(component) || is_windows_device(component) {
        return false;
    }
    if component
        .iter()
        .any(|b| *b < 0x20 || b":<>\"|?*".contains(b))
    {
        return false;
    }
    !(component.ends_with(b".") || component.ends_with(b" "))
}

/// Whether the component reads as `.git` once the characters HFS+ ignores are left out.
fn is_dot_git_hfs(component: &[u8]) -> bool {
    let text = String::from_utf8_lossy(component);
    let mut kept = text.chars().filter(|c| {
        !matches!(
            u32::from(*c),
            0x200c..=0x200f | 0x202a..=0x202e | 0x206a..=0x206f | 0xfeff
        )
    });
    if kept.next() != Some('.') {
        return false;
    }
    for wanted in ['g', 'i', 't'] {
        match kept.next() {
            Some(c) if c.eq_ignore_ascii_case(&wanted) => {}
            _ => return false,
        }
    }
    kept.next().is_none()
}

/// Whether the component is `.git` or its short name as NTFS would resolve it.
fn is_dot_git_ntfs(component: &[u8]) -> bool {
    for (alias, len) in [(b".git".as_slice(), 4usize), (b"git~1".as_slice(), 5usize)] {
        if component
            .get(..len)
            .is_some_and(|start| start.eq_ignore_ascii_case(alias))
        {
            return is_done_ntfs(component.get(len..).unwrap_or(&[]));
        }
    }
    false
}

/// Whether the rest of a component leaves an NTFS name unchanged: spaces and dots, then the end
/// or a colon.
fn is_done_ntfs(rest: &[u8]) -> bool {
    for &b in rest {
        if b == b':' {
            return true;
        }
        if b != b' ' && b != b'.' {
            return false;
        }
    }
    true
}

/// Whether the rest of a component leaves a Windows device name unchanged: spaces, then the end,
/// a dot or a colon.
fn is_done_windows(rest: Option<&[u8]>) -> bool {
    let Some(rest) = rest else {
        return true;
    };
    match rest.iter().find(|b| **b != b' ') {
        None => true,
        Some(next) => *next == b'.' || *next == b':',
    }
}

/// Whether the component names a Windows device like `CON` or `LPT1`.
fn is_windows_device(component: &[u8]) -> bool {
    let Some(first3) = component.get(..3) else {
        return false;
    };
    let is = |name: &[u8]| first3.eq_ignore_ascii_case(name);
    if (is(b"AUX") || is(b"NUL") || is(b"PRN")) && is_done_windows(component.get(3..)) {
        return true;
    }
    if is(b"COM")
        && component.get(3).is_some_and(|n| (b'1'..=b'9').contains(n))
        && is_done_windows(component.get(4..))
    {
        return true;
    }
    if is(b"LPT")
        && component.get(3).is_some_and(u8::is_ascii_digit)
        && is_done_windows(component.get(4..))
    {
        return true;
    }
    if is(b"CON") {
        if is_done_windows(component.get(3..)) {
            return true;
        }
        let input = component
            .get(3..6)
            .is_some_and(|n| n.eq_ignore_ascii_case(b"IN$"));
        if input && is_done_windows(component.get(6..)) {
            return true;
        }
        let output = component
            .get(3..7)
            .is_some_and(|n| n.eq_ignore_ascii_case(b"OUT$"));
        if output && is_done_windows(component.get(7..)) {
            return true;
        }
    }
    false
}

/// A loose reference found while listing: its file and its full name, or why a directory or a
/// name could not be read.
type LooseItem = Result<(PathBuf, String), RefError>;

/// One entry of a directory being listed.
struct DirItem {
    /// The path of the entry.
    path: PathBuf,
    /// The name of the entry relative to the directory the listing started in.
    relative: Vec<u8>,
    /// The key entries of one directory are ordered by: the file name, with a slash for a directory.
    order: Vec<u8>,
    /// Whether the entry is a directory, not following symbolic links.
    is_dir: bool,
    /// Whether the entry is a regular file, not following symbolic links.
    is_file: bool,
}

/// Reads the entries of `dir`, ordered so that popping from the end gives them in listing order.
/// Failures are added to `out`.
fn dir_items(dir: &Path, relative: &[u8], out: &mut Vec<LooseItem>) -> Vec<DirItem> {
    let mut items = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            out.push(Err(io_error(dir, &err.to_string())));
            return items;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                out.push(Err(io_error(dir, &err.to_string())));
                continue;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(err) => {
                out.push(Err(io_error(&path, &err.to_string())));
                continue;
            }
        };
        let file_name = entry.file_name();
        let name = file_name.as_encoded_bytes();
        let mut item_relative = relative.to_vec();
        if !item_relative.is_empty() {
            item_relative.push(b'/');
        }
        item_relative.extend_from_slice(name);
        let mut order = name.to_vec();
        if file_type.is_dir() {
            order.push(b'/');
        }
        items.push(DirItem {
            path,
            relative: item_relative,
            order,
            is_dir: file_type.is_dir(),
            is_file: file_type.is_file(),
        });
    }
    items.sort_by(|a, b| b.order.cmp(&a.order));
    items
}

/// Lists the loose reference files below `base` that `prefix` selects, directory by directory in
/// name order, a directory ordered as if its name ended in a slash.
fn loose_names(base: &Path, prefix: &str) -> Vec<LooseItem> {
    let (root_relative, filter) = if prefix.ends_with('/') {
        (prefix, None)
    } else {
        let parent = prefix
            .rfind('/')
            .map_or("", |pos| prefix.get(..pos).unwrap_or(""));
        (parent.trim_end_matches('/'), Some(prefix))
    };
    let root = if root_relative.is_empty() {
        base.to_path_buf()
    } else {
        base.join(root_relative)
    };
    let mut name_prefix = String::from(root_relative);
    if !name_prefix.is_empty() && !name_prefix.ends_with('/') {
        name_prefix.push('/');
    }
    let mut out = Vec::new();
    if !fs::metadata(&root).is_ok_and(|metadata| metadata.is_dir()) {
        return out;
    }
    let mut stack = vec![dir_items(&root, &[], &mut out)];
    loop {
        let item = match stack.last_mut() {
            None => break,
            Some(top) => top.pop(),
        };
        let Some(item) = item else {
            stack.pop();
            continue;
        };
        if item.is_dir {
            let children = dir_items(&item.path, &item.relative, &mut out);
            stack.push(children);
            continue;
        }
        if !item.is_file {
            continue;
        }
        let mut name = name_prefix.clone().into_bytes();
        name.extend_from_slice(&item.relative);
        if filter.is_some_and(|filter| !name.starts_with(filter.as_bytes())) {
            continue;
        }
        if !refname::is_partial_name(&name) {
            continue;
        }
        match String::from_utf8(name) {
            Ok(name) => out.push(Ok((item.path, name))),
            Err(err) => out.push(Err(RefError::Malformed {
                name: quote(err.as_bytes()),
                reason: String::from("the reference name is not UTF-8"),
            })),
        }
    }
    out
}

/// Reads and parses a loose reference found while listing.
fn load_loose(item: &LooseItem) -> Result<Reference, RefError> {
    let (path, name) = match item {
        Ok(found) => found,
        Err(err) => return Err(err.clone()),
    };
    match read_file(path, MAX_LOOSE_BYTES)? {
        FileRead::Content(content) => Ok(Reference {
            name: name.clone(),
            target: parse_loose(name, &content)?,
        }),
        FileRead::Missing | FileRead::Blocked => Err(io_error(path, "the file is gone")),
        FileRead::Directory => Err(io_error(path, "is a directory")),
    }
}

/// Which loose list the next item comes from.
#[derive(Clone, Copy)]
enum Pick {
    /// The git directory.
    Git,
    /// The git directory, dropping the item of the same name from the common directory.
    GitAndConsumeCommon,
    /// The common directory.
    Common,
}

/// Chooses between the next item of the git directory and the next of the common directory.
fn pick_loose(
    git: Option<&LooseItem>,
    has_common: bool,
    common: Option<&LooseItem>,
) -> Option<Pick> {
    if !has_common {
        return git.map(|_| Pick::Git);
    }
    match (git, common) {
        (None, None) => None,
        (None, Some(_)) | (Some(_), Some(Err(_))) => Some(Pick::Common),
        (Some(_), None) | (Some(Err(_)), Some(_)) => Some(Pick::Git),
        (Some(Ok((_, git_name))), Some(Ok((_, common_name)))) => {
            Some(match git_name.cmp(common_name) {
                Ordering::Less => Pick::Git,
                Ordering::Equal => Pick::GitAndConsumeCommon,
                Ordering::Greater => Pick::Common,
            })
        }
    }
}

/// Merges the loose references of the git directory, those of the common directory and the
/// packed ones into one list, a loose reference hiding the packed one of the same name.
fn overlay(
    git: &[LooseItem],
    common: Option<&[LooseItem]>,
    packed: Option<&[Result<Reference, RefError>]>,
) -> Vec<Result<Reference, RefError>> {
    let mut out = Vec::new();
    let mut git_pos = 0usize;
    let mut common_pos = 0usize;
    let mut packed_pos = 0usize;
    loop {
        if let Some(common) = common {
            while let Some(Ok((_, name))) = common.get(common_pos) {
                if category_of(name).is_some_and(Category::is_worktree_private) {
                    common_pos = common_pos.saturating_add(1);
                } else {
                    break;
                }
            }
        }
        let pick = pick_loose(
            git.get(git_pos),
            common.is_some(),
            common.and_then(|common| common.get(common_pos)),
        );
        let loose = pick.and_then(|pick| match pick {
            Pick::Git | Pick::GitAndConsumeCommon => git.get(git_pos),
            Pick::Common => common.and_then(|common| common.get(common_pos)),
        });
        let next_packed = packed.and_then(|packed| packed.get(packed_pos));
        let (take_loose, take_packed, skip_packed) = match (loose, next_packed) {
            (None, None) => break,
            (None, Some(_)) | (Some(_), Some(Err(_))) => (false, true, false),
            (Some(_), None) | (Some(Err(_)), Some(_)) => (true, false, false),
            (Some(Ok((_, loose_name))), Some(Ok(packed_ref))) => {
                match loose_name.cmp(&packed_ref.name) {
                    Ordering::Less => (true, false, false),
                    Ordering::Equal => (true, false, true),
                    Ordering::Greater => (false, true, false),
                }
            }
        };
        if take_packed {
            if let Some(item) = next_packed {
                out.push(item.clone());
            }
            packed_pos = packed_pos.saturating_add(1);
        }
        if skip_packed {
            packed_pos = packed_pos.saturating_add(1);
        }
        if take_loose {
            if let Some(item) = loose {
                out.push(load_loose(item));
            }
            match pick {
                Some(Pick::Git) => git_pos = git_pos.saturating_add(1),
                Some(Pick::GitAndConsumeCommon) => {
                    git_pos = git_pos.saturating_add(1);
                    common_pos = common_pos.saturating_add(1);
                }
                Some(Pick::Common) => common_pos = common_pos.saturating_add(1),
                None => break,
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";
    const C: &str = "3333333333333333333333333333333333333333";

    /// A directory for one test, removed again when the value is dropped.
    struct Scratch {
        dir: PathBuf,
    }

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("ondisk-refs-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("scratch directory");
            Scratch { dir }
        }

        fn put(&self, relative: &str, content: &str) {
            let path = self.dir.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("parent directory");
            }
            fs::write(&path, content).expect("file written");
        }

        fn store(&self) -> RefStore {
            RefStore::new(self.dir.clone(), self.dir.clone())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn id(digit: u8) -> [u8; 20] {
        [digit * 16 + digit; 20]
    }

    fn object(name: &str, digit: u8) -> Reference {
        Reference {
            name: String::from(name),
            target: Target::Object(id(digit)),
        }
    }

    fn names(items: &[Result<Reference, RefError>]) -> Vec<String> {
        items
            .iter()
            .map(|item| match item {
                Ok(reference) => reference.name.clone(),
                Err(err) => format!("error: {}", err.is_validation()),
            })
            .collect()
    }

    #[test]
    fn packed_refs_replaced_are_read_again() {
        let scratch = Scratch::new("reload");
        scratch.put("HEAD", "ref: refs/heads/main\n");
        scratch.put("packed-refs", &format!("{A} refs/heads/main\n"));
        let store = scratch.store();
        let at = |store: &RefStore| {
            store
                .find("refs/heads/main")
                .map(|found| found.map(|r| r.target))
        };
        let object = |digit: u8| Ok(Some(Target::Object(id(digit))));
        assert_eq!(at(&store), object(1));

        // Replaced as git replaces it, by a file of the same length renamed over it.
        scratch.put("packed-refs.lock", &format!("{B} refs/heads/main\n"));
        fs::rename(
            scratch.dir.join("packed-refs.lock"),
            scratch.dir.join("packed-refs"),
        )
        .unwrap();
        assert_eq!(at(&store), object(2));

        // Gone, and there again.
        fs::remove_file(scratch.dir.join("packed-refs")).unwrap();
        assert_eq!(at(&store), Ok(None));
        scratch.put(
            "packed-refs",
            &format!("{C} refs/heads/main\n{A} refs/heads/other\n"),
        );
        assert_eq!(at(&store), object(3));
    }

    #[test]
    fn loose_content_with_an_object_id() {
        let plain = format!("{A}\n");
        assert_eq!(
            parse_loose("x", plain.as_bytes()),
            Ok(Target::Object(id(1)))
        );
        assert_eq!(parse_loose("x", A.as_bytes()), Ok(Target::Object(id(1))));
        let junk = format!("{A} junk");
        assert_eq!(parse_loose("x", junk.as_bytes()), Ok(Target::Object(id(1))));
        let crlf = format!("{A}\r\n");
        assert_eq!(parse_loose("x", crlf.as_bytes()), Ok(Target::Object(id(1))));
        let upper = "ABCDEFABCDEFABCDEFABCDEFABCDEFABCDEFABCD";
        assert!(matches!(
            parse_loose("x", upper.as_bytes()),
            Ok(Target::Object(found)) if found[0] == 0xab && found[19] == 0xcd
        ));
    }

    #[test]
    fn loose_content_that_is_refused() {
        let longer = format!("{A}1\n");
        let leading = format!(" {A}\n");
        let short = A.get(..20).unwrap_or("");
        for bad in [
            "",
            "garbage\n",
            short,
            longer.as_str(),
            leading.as_str(),
            "ref:",
            "ref:refs/heads/main\n",
            "Ref: refs/heads/main\n",
            "ref: refs/heads/.invalid\n",
        ] {
            let result = parse_loose("refs/heads/x", bad.as_bytes());
            assert!(
                matches!(result, Err(RefError::Malformed { .. })),
                "{bad:?} gave {result:?}"
            );
        }
        for bad in [
            "ref: ",
            "ref: \n",
            "ref: main\n",
            "ref: a..b\n",
            "ref: refs/heads/a \n",
        ] {
            let result = parse_loose("refs/heads/x", bad.as_bytes());
            assert!(
                matches!(result, Err(RefError::InvalidName(_))),
                "{bad:?} gave {result:?}"
            );
        }
    }

    #[test]
    fn loose_content_with_a_symbolic_target() {
        let wanted = Ok(Target::Symbolic(String::from("refs/heads/main")));
        for good in [
            "ref: refs/heads/main\n",
            "ref: refs/heads/main",
            "ref:    refs/heads/main\r\n",
            "ref: refs/heads/main\0junk",
            "ref: refs/heads/main\nsecond line",
        ] {
            assert_eq!(parse_loose("HEAD", good.as_bytes()), wanted, "{good:?}");
        }
        assert_eq!(
            parse_loose("x", b"ref: HEAD\n"),
            Ok(Target::Symbolic(String::from("HEAD")))
        );
    }

    #[test]
    fn errors_quote_only_a_little() {
        let big = vec![b'q'; 100_000];
        let Err(err) = parse_loose("refs/heads/big", &big) else {
            panic!("junk was accepted");
        };
        assert!(err.to_string().len() < 400, "{}", err.to_string().len());
        assert_eq!(quote(b"a b\n\\\xff"), "a b\\x0a\\x5c\\xff");
        assert!(clip(&"x".repeat(1000)).len() < 250);
        assert!(!err.is_validation() && !err.is_not_found());
        assert!(RefError::InvalidName(String::new()).is_validation());
        assert!(RefError::NotFound(String::new()).is_not_found());
    }

    #[test]
    fn names_are_classified() {
        assert_eq!(
            category_and_short_name("refs/heads/a/b"),
            Some((Category::LocalBranch, "a/b"))
        );
        assert_eq!(
            category_and_short_name("refs/tags/v1"),
            Some((Category::Tag, "v1"))
        );
        assert_eq!(
            category_and_short_name("refs/bisect/bad"),
            Some((Category::Bisect, "bisect/bad"))
        );
        assert_eq!(
            category_and_short_name("HEAD"),
            Some((Category::PseudoRef, "HEAD"))
        );
        assert_eq!(
            category_and_short_name("main-worktree/refs/heads/x"),
            Some((Category::MainRef, "refs/heads/x"))
        );
        assert_eq!(
            category_and_short_name("worktrees/wt/HEAD"),
            Some((Category::LinkedPseudoRef, "HEAD"))
        );
        assert_eq!(
            category_and_short_name("worktrees/wt/refs/bisect/bad"),
            Some((Category::LinkedRef, "refs/bisect/bad"))
        );
        assert_eq!(category_and_short_name("worktrees/wt"), None);
        assert_eq!(category_and_short_name("refs/stash"), None);
        assert_eq!(category_and_short_name("main-worktree/foo"), None);
    }

    #[test]
    fn candidate_names_follow_git() {
        assert_eq!(full_name_for("main", "", true), "refs/main");
        assert_eq!(full_name_for("main", "heads", true), "refs/heads/main");
        assert_eq!(full_name_for("HEAD", "", true), "HEAD");
        assert_eq!(full_name_for("HEAD", "tags", false), "refs/tags/HEAD");
        assert_eq!(full_name_for("refs/heads/x", "", true), "refs/heads/x");
        assert_eq!(
            full_name_for("refs/heads/x", "tags", true),
            "tags/refs/heads/x"
        );
        assert_eq!(
            full_name_for("o/HEAD", "remotes", true),
            "refs/remotes/o/HEAD"
        );
        assert_eq!(packed_lookup_name("refs/heads/x"), Some("refs/heads/x"));
        assert_eq!(
            packed_lookup_name("main-worktree/refs/heads/x"),
            Some("refs/heads/x")
        );
        assert_eq!(
            packed_lookup_name("worktrees/w/refs/tags/t"),
            Some("refs/tags/t")
        );
        assert_eq!(packed_lookup_name("HEAD"), None);
        assert_eq!(packed_lookup_name("refs/worktree/x"), None);
        assert_eq!(packed_lookup_name("refs/stash"), Some("refs/stash"));
    }

    #[test]
    fn packed_records_are_parsed() {
        let text = format!("{A} refs/tags/v1\n^{B}\n{C} refs/heads/x\r\nrest");
        let (first, used) = decode_record(text.as_bytes()).expect("a record");
        assert_eq!(first.name, b"refs/tags/v1");
        assert_eq!(first.peeled, Some(B.as_bytes()));
        assert_eq!(used, 96);
        let (second, used) =
            decode_record(text.as_bytes().get(96..).unwrap_or(&[])).expect("a record");
        assert_eq!(second.name, b"refs/heads/x");
        assert_eq!(second.peeled, None);
        assert_eq!(used, 55);
        for bad in [
            String::new(),
            format!("{A} refs/heads/x"),
            format!("{A}  refs/heads/x\n"),
            format!("{A} refs/heads/a b\n"),
            format!("{A}\trefs/heads/x\n"),
            format!("{A} refs/heads/x\r"),
            format!("{A} refs/heads/x\n^nothex\n"),
            format!("{A} refs/heads/x\n^{B}"),
            String::from("1234 refs/heads/x\n"),
        ] {
            assert!(decode_record(bad.as_bytes()).is_err(), "{bad:?}");
        }
        assert_eq!(
            decode_record(format!("{A} refs/heads/a b\n").as_bytes()).err(),
            Some(BadRecord::Name)
        );
    }

    #[test]
    fn packed_header_is_read() {
        assert_eq!(
            packed_header(b"# pack-refs with: peeled sorted \nx"),
            Some((33, true))
        );
        assert_eq!(
            packed_header(b"# pack-refs with: peeled fully-peeled\r\n"),
            Some((39, false))
        );
        assert_eq!(
            packed_header(b"# pack-refs with: sortedx\n"),
            Some((26, false))
        );
        assert_eq!(packed_header(b"# pack-refs with: sorted"), None);
        assert_eq!(packed_header(b"# pack-refs with:\n"), None);
        assert_eq!(packed_header(b"#comment\n"), None);
    }

    #[test]
    fn unsorted_packed_refs_are_sorted() {
        let text = format!(
            "# pack-refs with: peeled fully-peeled \n{A} refs/heads/zeta\n{B} refs/heads/alpha\n{C} refs/tags/v1\n^{A}\n{A} refs/heads/mid\n"
        );
        let packed = Packed::from_bytes(text.into_bytes()).expect("a table");
        assert_eq!(
            packed.find(b"refs/heads/alpha"),
            Ok(Some(object("refs/heads/alpha", 2)))
        );
        assert_eq!(
            packed.find(b"refs/heads/zeta"),
            Ok(Some(object("refs/heads/zeta", 1)))
        );
        assert_eq!(
            packed.find(b"refs/tags/v1"),
            Ok(Some(object("refs/tags/v1", 3)))
        );
        assert_eq!(packed.find(b"refs/heads/nope"), Ok(None));
        assert_eq!(packed.find(b"refs/heads/alph"), Ok(None));
        let listed = packed.list_prefixed(b"refs/heads/").expect("a list");
        assert_eq!(
            names(&listed),
            ["refs/heads/alpha", "refs/heads/mid", "refs/heads/zeta"]
        );
        let listed = packed.list_prefixed(b"refs/heads/m").expect("a list");
        assert_eq!(names(&listed), ["refs/heads/mid"]);
        let listed = packed.list_prefixed(b"").expect("a list");
        assert_eq!(listed.len(), 4);
    }

    #[test]
    fn packed_refs_that_are_broken() {
        let unsorted_bad = format!("{A} refs/heads/alpha\ngarbage\n{B} refs/heads/beta\n");
        assert!(matches!(
            Packed::from_bytes(unsorted_bad.into_bytes()),
            Err(RefError::Malformed { .. })
        ));
        assert!(matches!(
            Packed::from_bytes(b"# pack-refs with:\n".to_vec()),
            Err(RefError::Malformed { .. })
        ));
        let sorted_bad = format!(
            "# pack-refs with: sorted \n{A} refs/heads/alpha\ngarbage\n\n{B} refs/heads/beta\n{C} refs/heads/ga mma\n"
        );
        let packed = Packed::from_bytes(sorted_bad.into_bytes()).expect("a table");
        let listed = packed.list_prefixed(b"refs/").expect("a list");
        assert_eq!(
            names(&listed),
            [
                "refs/heads/alpha",
                "error: false",
                "error: false",
                "refs/heads/beta",
                "error: true"
            ]
        );
        let empty = Packed::from_bytes(Vec::new()).expect("a table");
        assert_eq!(empty.find(b"refs/heads/x"), Ok(None));
        assert_eq!(empty.list_prefixed(b"refs/").map(|list| list.len()), Ok(0));
    }

    #[test]
    fn many_bad_packed_lines_are_cut_short() {
        let mut text = String::from("# pack-refs with: sorted \n");
        text.push_str(&"\n".repeat(50_000));
        let packed = Packed::from_bytes(text.into_bytes()).expect("a table");
        let listed = packed.list_prefixed(b"refs/").expect("a list");
        assert_eq!(listed.len(), MAX_BAD_PACKED_LINES);
    }

    #[test]
    fn record_starts_are_found() {
        let text = format!("{A} refs/a\n^{B}\n{C} refs/b\n");
        let bytes = text.as_bytes();
        assert_eq!(record_start_at_offset(bytes, 0), 0);
        assert_eq!(record_start_at_offset(bytes, 20), 0);
        assert_eq!(record_start_at_offset(bytes, 60), 0);
        assert_eq!(record_start_at_offset(bytes, 91), 90);
        assert_eq!(record_start_at_offset(bytes, 95), 90);
        assert_eq!(record_start_at_offset(bytes, bytes.len()), 0);
        assert_eq!(record_start_at_offset(bytes, usize::MAX), 0);
        assert_eq!(name_at_record_start(bytes), Some(b"refs/a".as_slice()));
        assert_eq!(name_at_record_start(b"short"), None);
    }

    #[test]
    fn prefixes_are_checked() {
        for good in [
            "",
            "refs/",
            "refs/heads",
            "refs/heads/x/",
            "refs//heads/",
            "refs/./heads/",
            "a b",
        ] {
            assert!(prefix_is_valid(good), "{good:?}");
        }
        for bad in [
            "/refs/",
            "./refs/",
            ".",
            "..",
            "../x",
            "refs/../x",
            "refs/.git/",
            ".GIT",
            "refs/git~1/",
            "refs/CON/",
            "refs/aux.txt/",
            "refs/lpt1",
            "refs/a:b/",
            "refs\\heads",
            "refs/heads/a ",
            "refs/heads/a.",
            "refs/a*",
            "refs/\u{200c}.git",
        ] {
            assert!(!prefix_is_valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn finds_loose_and_packed_references() {
        let scratch = Scratch::new("find");
        scratch.put("HEAD", "ref: refs/heads/main\n");
        scratch.put("refs/heads/main", &format!("{A}\n"));
        scratch.put("refs/heads/dev", &format!("{C}\n"));
        scratch.put(
            "refs/remotes/origin/HEAD",
            "ref: refs/remotes/origin/main\n",
        );
        scratch.put("refs/heads/broken", "what\n");
        scratch.put(
            "packed-refs",
            &format!(
                "# pack-refs with: peeled fully-peeled sorted \n{B} refs/heads/main\n{B} refs/heads/packed\n{B} refs/remotes/origin/main\n{B} refs/tags/dev\n{B} refs/tags/v1\n^{C}\n"
            ),
        );
        let store = scratch.store();
        assert_eq!(store.find("main"), Ok(Some(object("refs/heads/main", 1))));
        assert_eq!(
            store.find("refs/heads/main"),
            Ok(Some(object("refs/heads/main", 1)))
        );
        assert_eq!(
            store.find("heads/packed"),
            Ok(Some(object("refs/heads/packed", 2)))
        );
        assert_eq!(store.find("v1"), Ok(Some(object("refs/tags/v1", 2))));
        assert_eq!(store.find("dev"), Ok(Some(object("refs/tags/dev", 2))));
        assert_eq!(
            store.find("origin/main"),
            Ok(Some(object("refs/remotes/origin/main", 2)))
        );
        assert_eq!(
            store.find("origin"),
            Ok(Some(Reference {
                name: String::from("refs/remotes/origin/HEAD"),
                target: Target::Symbolic(String::from("refs/remotes/origin/main")),
            }))
        );
        assert_eq!(store.find("nope"), Ok(None));
        assert_eq!(store.find("FETCH_HEAD"), Ok(None));
        assert_eq!(store.find("main/x"), Ok(None));
        assert_eq!(store.find("refs/heads"), Ok(None));
        assert_eq!(
            store.find("main-worktree/refs/heads/packed"),
            Ok(Some(object("refs/heads/packed", 2)))
        );
        assert_eq!(
            store.find("main-worktree/refs/heads/dev"),
            Ok(Some(object("main-worktree/refs/heads/dev", 3)))
        );
        for bad in ["", "/", "a..b", "main~3", "refs/heads/", "with space", "@"] {
            assert!(
                store.find(bad).is_err_and(|err| err.is_validation()),
                "{bad:?}"
            );
        }
        assert!(matches!(
            store.find("broken"),
            Err(RefError::Malformed { .. })
        ));
        assert_eq!(store.head_name(), Ok(Some(String::from("refs/heads/main"))));
    }

    #[test]
    fn follows_symbolic_references() {
        let scratch = Scratch::new("follow");
        scratch.put("HEAD", "ref: refs/heads/s1\n");
        scratch.put("refs/heads/main", &format!("{A}\n"));
        scratch.put("refs/heads/s1", "ref: refs/heads/s2\n");
        scratch.put("refs/heads/s2", "ref: refs/heads/main\n");
        scratch.put("refs/heads/dangling", "ref: refs/heads/nope\n");
        scratch.put("refs/heads/loop1", "ref: refs/heads/loop2\n");
        scratch.put("refs/heads/loop2", "ref: refs/heads/loop1\n");
        scratch.put("refs/heads/c1", "ref: refs/heads/main\n");
        for link in 2..=6 {
            scratch.put(
                &format!("refs/heads/c{link}"),
                &format!("ref: refs/heads/c{}\n", link - 1),
            );
        }
        let store = scratch.store();
        let follow = |name: &str| {
            let found = store.find(name).expect("readable").expect("present");
            store.follow(&found)
        };
        assert_eq!(follow("HEAD"), Ok(id(1)));
        assert_eq!(follow("main"), Ok(id(1)));
        assert_eq!(follow("c4"), Ok(id(1)));
        assert!(matches!(follow("c5"), Err(RefError::TooDeep(_))));
        assert!(matches!(follow("c6"), Err(RefError::TooDeep(_))));
        assert!(matches!(follow("loop1"), Err(RefError::TooDeep(_))));
        assert!(follow("dangling").is_err_and(|err| err.is_not_found()));
        assert_eq!(store.head_name(), Ok(Some(String::from("refs/heads/s1"))));
    }

    #[test]
    fn head_states() {
        let scratch = Scratch::new("head");
        let store = scratch.store();
        assert!(store.head_name().is_err_and(|err| err.is_not_found()));
        scratch.put("HEAD", "ref: refs/heads/unborn\n");
        assert_eq!(
            store.head_name(),
            Ok(Some(String::from("refs/heads/unborn")))
        );
        scratch.put("HEAD", &format!("{A}\n"));
        assert_eq!(store.head_name(), Ok(None));
        scratch.put("HEAD", "garbage\n");
        assert!(matches!(store.head_name(), Err(RefError::Malformed { .. })));
    }

    #[test]
    fn lists_by_prefix_in_git_order() {
        let scratch = Scratch::new("prefixed");
        scratch.put("HEAD", "ref: refs/heads/main\n");
        scratch.put("refs/heads/main", &format!("{A}\n"));
        scratch.put("refs/heads/a-b", &format!("{A}\n"));
        scratch.put("refs/heads/a/b", &format!("{A}\n"));
        scratch.put("refs/heads/a0", &format!("{A}\n"));
        scratch.put("refs/heads/a.b", &format!("{A}\n"));
        scratch.put("refs/heads/bad", "junk\n");
        scratch.put("refs/heads/x.lock", &format!("{A}\n"));
        scratch.put("refs/tags/v2", &format!("{A}\n"));
        scratch.put(
            "packed-refs",
            &format!(
                "# pack-refs with: sorted \n{B} refs/heads/main\n{B} refs/heads/packed\n{B} refs/tags/v1\n"
            ),
        );
        let store = scratch.store();
        let listed = store.prefixed("refs/heads/").expect("a list");
        assert_eq!(
            names(&listed),
            [
                "refs/heads/a-b",
                "refs/heads/a.b",
                "refs/heads/a/b",
                "refs/heads/a0",
                "error: false",
                "refs/heads/main",
                "refs/heads/packed"
            ]
        );
        assert_eq!(listed.get(5), Some(&Ok(object("refs/heads/main", 1))));
        let listed = store.prefixed("refs/heads/a").expect("a list");
        assert_eq!(
            names(&listed),
            [
                "refs/heads/a-b",
                "refs/heads/a.b",
                "refs/heads/a/b",
                "refs/heads/a0"
            ]
        );
        let listed = store.prefixed("refs/tags/").expect("a list");
        assert_eq!(names(&listed), ["refs/tags/v1", "refs/tags/v2"]);
        let listed = store.prefixed("refs/nope/").expect("a list");
        assert_eq!(names(&listed), Vec::<String>::new());
        assert!(store.prefixed("../x").is_err_and(|err| err.is_validation()));
    }

    #[test]
    fn linked_work_tree_reads_both_directories() {
        let scratch = Scratch::new("linked");
        scratch.put("HEAD", "ref: refs/heads/main\n");
        scratch.put("refs/heads/main", &format!("{A}\n"));
        scratch.put("refs/bisect/good", &format!("{A}\n"));
        scratch.put("worktrees/wt/HEAD", "ref: refs/heads/other\n");
        scratch.put("worktrees/wt/refs/bisect/bad", &format!("{B}\n"));
        scratch.put("packed-refs", &format!("{C} refs/heads/other\n"));
        let store = RefStore::new(scratch.dir.join("worktrees/wt"), scratch.dir.clone());
        assert_eq!(
            store.head_name(),
            Ok(Some(String::from("refs/heads/other")))
        );
        assert_eq!(
            store.find("refs/bisect/bad"),
            Ok(Some(object("refs/bisect/bad", 2)))
        );
        assert_eq!(store.find("refs/bisect/good"), Ok(None));
        assert_eq!(
            store.find("main-worktree/refs/bisect/good"),
            Ok(Some(object("main-worktree/refs/bisect/good", 1)))
        );
        assert_eq!(
            store.find("worktrees/wt/refs/bisect/bad"),
            Ok(Some(object("worktrees/wt/refs/bisect/bad", 2)))
        );
        assert_eq!(
            store.find("main-worktree/HEAD"),
            Ok(Some(Reference {
                name: String::from("main-worktree/HEAD"),
                target: Target::Symbolic(String::from("refs/heads/main")),
            }))
        );
        let listed = store.prefixed("refs/").expect("a list");
        assert_eq!(
            names(&listed),
            ["refs/bisect/bad", "refs/heads/main", "refs/heads/other"]
        );
    }

    #[test]
    fn odd_files_are_not_opened() {
        let scratch = Scratch::new("odd");
        scratch.put("HEAD", "ref: refs/heads/main\n");
        scratch.put("refs/heads/dir/inner", &format!("{A}\n"));
        fs::create_dir_all(scratch.dir.join("packed-refs")).expect("directory");
        let store = scratch.store();
        assert!(matches!(store.find("HEAD"), Err(RefError::Io { .. })));
        assert!(matches!(store.prefixed("refs/"), Err(RefError::Io { .. })));
        fs::remove_dir_all(scratch.dir.join("packed-refs")).expect("removed");
        let store = scratch.store();
        assert_eq!(store.find("dir"), Ok(None));
        assert_eq!(store.find("dir/inner/deeper"), Ok(None));
        assert_eq!(
            store.find("dir/inner"),
            Ok(Some(object("refs/heads/dir/inner", 1)))
        );
    }
}
