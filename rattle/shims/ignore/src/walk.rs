//! The walk: every entry below a root that no ignore file names and the filter keeps, one after
//! the other ([`Walk`]) or on several threads ([`WalkParallel`]).

use std::ffi::{OsStr, OsString};
use std::fs::{self, FileType};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use super::gitignore::{Gitignore, GitignoreBuilder};
use super::{Error, Match};

/// The file whose patterns `git_ignore` reads in each directory.
const GITIGNORE: &str = ".gitignore";

/// The most threads a parallel walk starts when not told how many.
const DEFAULT_MAX_THREADS: usize = 12;

/// An entry of the walk: the root, or something below it.
#[derive(Clone, Debug)]
pub struct DirEntry {
    /// The root's path as given, or the path of the directory above joined with the name.
    path: PathBuf,
    /// The kind of the entry, which the walk always knows: the crate's type, which has no kind
    /// for the standard input. A link is a link: none is followed but the root.
    kind: Option<FileType>,
    /// How far below the root, which is at 0.
    depth: usize,
    /// How the walk that found the entry reads its metadata.
    look: Look,
}

/// How an entry's metadata is read, and how a failure to read it is worded: the crate's two
/// walks differ in both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// An entry of the serial walk: a link's metadata is the link's own.
    Serial,
    /// The root of a serial walk, a link that leads to a file: its metadata is the file's.
    SerialFollowed,
    /// An entry of the parallel walk: a link's metadata is the link's own.
    Parallel,
}

impl DirEntry {
    /// The entry's path: the root as it was given, with the names below it.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The entry's kind, which the walk always knows.
    #[must_use]
    pub fn file_type(&self) -> Option<FileType> {
        self.kind
    }

    /// The last name of the path, or the whole path when it has none.
    #[must_use]
    pub fn file_name(&self) -> &OsStr {
        (self.path.file_name()).unwrap_or_else(|| self.path.as_os_str())
    }

    /// How far below the root the entry is; the root is at 0.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The metadata of what the entry's path names, read when asked. No link is followed but
    /// the root of a serial walk that leads to a file.
    ///
    /// # Errors
    ///
    /// The host's error at the entry's depth and path, worded as the walk that found the entry
    /// words a failed look.
    pub fn metadata(&self) -> Result<fs::Metadata, Error> {
        match self.look {
            Look::Serial => fs::symlink_metadata(&self.path)
                .map_err(|error| serial_error(self.depth, &self.path, &error)),
            Look::SerialFollowed => fs::metadata(&self.path)
                .map_err(|error| serial_error(self.depth, &self.path, &error)),
            Look::Parallel => fs::symlink_metadata(&self.path).map_err(|error| {
                Error::Io(error)
                    .with_depth(self.depth)
                    .with_path(&self.path)
            }),
        }
    }

    /// An entry of this path and kind, found by a walk that reads metadata as `look` says.
    fn new(path: PathBuf, kind: FileType, depth: usize, look: Look) -> Self {
        Self {
            path,
            kind: Some(kind),
            depth,
            look,
        }
    }

    /// Whether the entry is a directory.
    fn is_dir(&self) -> bool {
        self.kind.is_some_and(|kind| kind.is_dir())
    }
}

/// What a parallel walk does after an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WalkState {
    /// Goes on.
    Continue,
    /// Does not enter this directory. For anything else, goes on.
    Skip,
    /// Stops the whole walk, as soon as each thread is done with its entry.
    Quit,
}

/// A filter of entries: one it refuses is not listed, nor entered.
type Filter = Arc<dyn Fn(&DirEntry) -> bool + Send + Sync + 'static>;

/// What one thread of a parallel walk calls with each entry or error.
type Visitor<'s> = Box<dyn FnMut(Result<DirEntry, Error>) -> WalkState + Send + 's>;

/// The settings a walk can be given: one bit each.
mod setting {
    /// Leaves out names that begin with a dot.
    pub(super) const HIDDEN: u8 = 1;
    /// Reads the ignore files of the directories above the root.
    pub(super) const PARENTS: u8 = 1 << 1;
    /// Reads `.ignore` files.
    pub(super) const IGNORE: u8 = 1 << 2;
    /// Reads `.gitignore` files.
    pub(super) const GIT_IGNORE: u8 = 1 << 3;
    /// Reads the user's global excludes.
    pub(super) const GIT_GLOBAL: u8 = 1 << 4;
    /// Reads `.git/info/exclude`.
    pub(super) const GIT_EXCLUDE: u8 = 1 << 5;
    /// Reads git's files inside a repository alone.
    pub(super) const REQUIRE_GIT: u8 = 1 << 6;
    /// Follows links.
    pub(super) const FOLLOW_LINKS: u8 = 1 << 7;
    /// What `standard_filters` turns on and off together.
    pub(super) const STANDARD: u8 =
        HIDDEN | PARENTS | IGNORE | GIT_IGNORE | GIT_GLOBAL | GIT_EXCLUDE;
    /// What the shim cannot do.
    pub(super) const MISSING: u8 =
        HIDDEN | PARENTS | IGNORE | GIT_GLOBAL | GIT_EXCLUDE | FOLLOW_LINKS;
}

/// Sets up a walk of one root.
#[derive(Clone)]
pub struct WalkBuilder {
    /// The root.
    root: PathBuf,
    /// The [`setting`]s that are on.
    settings: u8,
    /// The names of the ignore files read beside `.gitignore`, which win over it.
    names: Vec<OsString>,
    /// The filter, when there is one.
    filter: Option<Filter>,
    /// How many threads a parallel walk starts; 0 for as many as the host has, 12 at most.
    threads: usize,
}

impl WalkBuilder {
    /// A walk of `root`, with the crate's defaults: every standard filter on, which the shim
    /// cannot walk with. Turn them off (`standard_filters(false)`) before building.
    pub fn new<P: AsRef<Path>>(root: P) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
            settings: setting::STANDARD | setting::REQUIRE_GIT,
            names: Vec::new(),
            filter: None,
            threads: 0,
        }
    }

    /// Turns one setting on or off.
    fn set(&mut self, setting: u8, yes: bool) -> &mut Self {
        if yes {
            self.settings |= setting;
        } else {
            self.settings &= !setting;
        }
        self
    }

    /// Turns on or off, together: `hidden`, `parents`, `ignore`, `git_ignore`, `git_global` and
    /// `git_exclude`.
    pub fn standard_filters(&mut self, yes: bool) -> &mut Self {
        self.set(setting::STANDARD, yes)
    }

    /// Whether names that begin with a dot are left out. Only `false` can be walked.
    pub fn hidden(&mut self, yes: bool) -> &mut Self {
        self.set(setting::HIDDEN, yes)
    }

    /// Whether the ignore files above the root apply. Only `false` can be walked.
    pub fn parents(&mut self, yes: bool) -> &mut Self {
        self.set(setting::PARENTS, yes)
    }

    /// Whether `.ignore` files apply. Only `false` can be walked.
    pub fn ignore(&mut self, yes: bool) -> &mut Self {
        self.set(setting::IGNORE, yes)
    }

    /// Whether the user's global excludes apply. Only `false` can be walked.
    pub fn git_global(&mut self, yes: bool) -> &mut Self {
        self.set(setting::GIT_GLOBAL, yes)
    }

    /// Whether the `.gitignore` of each directory applies to what is below it.
    pub fn git_ignore(&mut self, yes: bool) -> &mut Self {
        self.set(setting::GIT_IGNORE, yes)
    }

    /// Whether `.git/info/exclude` applies. Only `false` can be walked.
    pub fn git_exclude(&mut self, yes: bool) -> &mut Self {
        self.set(setting::GIT_EXCLUDE, yes)
    }

    /// Whether `.gitignore` files apply inside a repository alone. With `git_ignore` on, only
    /// `false` can be walked.
    pub fn require_git(&mut self, yes: bool) -> &mut Self {
        self.set(setting::REQUIRE_GIT, yes)
    }

    /// Whether links are followed. Only `false` can be walked; the root is followed either way.
    pub fn follow_links(&mut self, yes: bool) -> &mut Self {
        self.set(setting::FOLLOW_LINKS, yes)
    }

    /// Reads files of this name as ignore files, in every directory. Its patterns win over
    /// those of `.gitignore`; of two such names in one directory, the later added wins.
    pub fn add_custom_ignore_filename<S: AsRef<OsStr>>(&mut self, name: S) -> &mut Self {
        self.names.push(name.as_ref().to_os_string());
        self
    }

    /// Lists and enters only the entries `filter` accepts. It is asked of every entry below the
    /// root that no ignore file names, and not of the root.
    pub fn filter_entry<P>(&mut self, filter: P) -> &mut Self
    where
        P: Fn(&DirEntry) -> bool + Send + Sync + 'static,
    {
        self.filter = Some(Arc::new(filter));
        self
    }

    /// How many threads a parallel walk starts; 0, the default, for as many as the host has and
    /// 12 at most.
    pub fn threads(&mut self, threads: usize) -> &mut Self {
        self.threads = threads;
        self
    }

    /// The rules of the walk, once its settings are known to be ones the shim has.
    fn plan(&self) -> Arc<Plan> {
        let git_ignore = self.settings & setting::GIT_IGNORE != 0;
        assert!(
            self.settings & setting::MISSING == 0,
            "the ignore shim walks only with hidden, parents, ignore, git_global, git_exclude and \
             follow_links off"
        );
        assert!(
            !git_ignore || self.settings & setting::REQUIRE_GIT == 0,
            "the ignore shim reads .gitignore files only with require_git off"
        );
        Arc::new(Plan {
            git_ignore,
            names: self.names.clone(),
            filter: self.filter.clone(),
        })
    }

    /// The walk, one entry after the other: a directory, then what is below it, in the order
    /// the host lists a directory.
    ///
    /// # Panics
    ///
    /// When a setting is on that the shim does not have.
    #[must_use]
    pub fn build(&self) -> Walk {
        Walk {
            plan: self.plan(),
            root: self.root.clone(),
            stage: Stage::Above,
            open: Vec::new(),
        }
    }

    /// The walk on several threads, in no order.
    ///
    /// # Panics
    ///
    /// When a setting is on that the shim does not have.
    #[must_use]
    pub fn build_parallel(&self) -> WalkParallel {
        WalkParallel {
            plan: self.plan(),
            root: self.root.clone(),
            threads: self.threads,
        }
    }
}

/// What a walk goes by.
struct Plan {
    /// Whether `.gitignore` files are read.
    git_ignore: bool,
    /// The other ignore files read.
    names: Vec<OsString>,
    /// The filter, when there is one.
    filter: Option<Filter>,
}

/// The patterns that apply below one directory: its own, and those of the directories above it
/// up to the root.
struct Rules {
    /// The rules of the directory above; none for the root.
    above: Option<Arc<Rules>>,
    /// The patterns of the directory's ignore files of other names.
    custom: Gitignore,
    /// The patterns of the directory's `.gitignore`.
    git: Gitignore,
}

/// The patterns of the files named `names` in `dir`, with what was wrong in them other than a
/// failed read.
fn patterns<S: AsRef<OsStr>>(dir: &Path, names: &[S]) -> (Gitignore, Option<Error>) {
    let mut builder = GitignoreBuilder::new(dir);
    let mut errors = Vec::new();
    for name in names {
        let file = dir.join(name.as_ref());
        if !file.exists() {
            continue;
        }
        errors.extend(builder.add(file).filter(|error| !only_io(error)));
    }
    let patterns = builder.build().unwrap_or_else(|error| {
        errors.push(error);
        Gitignore::empty()
    });
    (patterns, Error::fold(errors))
}

/// Whether `error` is one error of the host, whatever wraps it.
fn only_io(error: &Error) -> bool {
    error.io_error().is_some()
}

impl Plan {
    /// Whether any ignore file is read.
    fn has_rules(&self) -> bool {
        self.git_ignore || !self.names.is_empty()
    }

    /// The patterns of `dir`'s own ignore files, with what was wrong in them.
    fn own(&self, dir: &Path) -> (Gitignore, Gitignore, Option<Error>) {
        let mut errors = Vec::new();
        let mut custom = Gitignore::empty();
        if !self.names.is_empty() {
            let (patterns, error) = patterns(dir, &self.names);
            custom = patterns;
            errors.extend(error);
        }
        let mut git = Gitignore::empty();
        if self.git_ignore {
            let (patterns, error) = patterns(dir, &[GITIGNORE]);
            git = patterns;
            errors.extend(error);
        }
        (custom, git, Error::fold(errors))
    }

    /// The rules below `dir`, which lies under `above`.
    fn below(&self, above: Option<&Arc<Rules>>, dir: &Path) -> Option<Arc<Rules>> {
        if !self.has_rules() {
            return None;
        }
        let (custom, git, _) = self.own(dir);
        Some(Arc::new(Rules {
            above: above.cloned(),
            custom,
            git,
        }))
    }

    /// What is wrong in the ignore files of the directories above `root`. The crate reads them
    /// whenever git's files are read at all, and reports their bad lines even when, as here,
    /// their patterns do not apply.
    fn above(&self, root: &Path) -> Option<Error> {
        if !self.git_ignore {
            return None;
        }
        let resolved = fs::canonicalize(root).ok()?;
        let mut dirs: Vec<&Path> = resolved.ancestors().skip(1).collect();
        dirs.reverse();
        Error::fold(dirs.into_iter().filter_map(|dir| self.own(dir).2).collect())
    }

    /// Whether the walk leaves `entry` out: an ignore file below `rules` names it, or the filter
    /// refuses it.
    fn skips(&self, rules: Option<&Arc<Rules>>, entry: &DirEntry) -> bool {
        if ignored(rules, &entry.path, entry.is_dir()) {
            return true;
        }
        (self.filter.as_ref()).is_some_and(|filter| !filter(entry))
    }
}

/// Whether the ignore files of `rules` name `path`. The nearest directory with a pattern that
/// matches decides for each kind of file, and the files of other names win over `.gitignore`.
fn ignored(rules: Option<&Arc<Rules>>, path: &Path, is_dir: bool) -> bool {
    let bytes = path.as_os_str().as_bytes();
    let path = Path::new(OsStr::from_bytes(
        bytes.strip_prefix(b"./").unwrap_or(bytes),
    ));
    let mut custom = None;
    let mut git = None;
    let mut next = rules;
    while let Some(rules) = next {
        if custom.is_none() {
            custom = verdict(&rules.custom.matched(path, is_dir));
        }
        if custom.is_some() {
            break;
        }
        if git.is_none() {
            git = verdict(&rules.git.matched(path, is_dir));
        }
        next = rules.above.as_ref();
    }
    custom.or(git).unwrap_or(false)
}

/// Whether a match ignores; none when nothing matched.
fn verdict<T>(matched: &Match<T>) -> Option<bool> {
    match matched {
        Match::None => None,
        Match::Ignore(_) => Some(true),
        Match::Whitelist(_) => Some(false),
    }
}

/// The error of a failed look at `path`, `depth` below the root, as the serial walk reports it:
/// the host's error with the path said twice, as the crate's own walker words it.
fn serial_error(depth: usize, path: &Path, error: &io::Error) -> Error {
    let text = format!("IO error for operation on {}: {error}", path.display());
    Error::Io(io::Error::new(error.kind(), text))
        .with_depth(depth)
        .with_path(path)
}

/// Where a serial walk is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Before anything: the ignore files above the root are next.
    Above,
    /// The root is next.
    Root,
    /// Below the root.
    Below,
}

/// A directory the serial walk is inside.
struct Level {
    /// How far below the root the directory is.
    depth: usize,
    /// Its entries still to come; none once it could not be read.
    entries: Option<fs::ReadDir>,
    /// Why it could not be read, until that is reported.
    failed: Option<Error>,
    /// The rules below it.
    rules: Option<Arc<Rules>>,
}

impl Level {
    /// Opens directory `path`.
    fn open(path: &Path, depth: usize, rules: Option<Arc<Rules>>) -> Self {
        let (entries, failed) = match fs::read_dir(path) {
            Ok(entries) => (Some(entries), None),
            Err(error) => (None, Some(serial_error(depth, path, &error))),
        };
        Self {
            depth,
            entries,
            failed,
            rules,
        }
    }
}

/// A walk, one entry after the other. A directory that cannot be read is listed, and its error
/// follows it.
pub struct Walk {
    /// What the walk goes by.
    plan: Arc<Plan>,
    /// The root.
    root: PathBuf,
    /// Where the walk is.
    stage: Stage,
    /// The directories it is inside, the root first.
    open: Vec<Level>,
}

impl Walk {
    /// The root's entry, or why it cannot be looked at. A root that is a link is followed: it
    /// is listed as a link and entered when it leads to a directory, or listed as the file it
    /// leads to.
    fn first(&mut self) -> Result<DirEntry, Error> {
        let path = self.root.clone();
        let look = |followed: bool| {
            let looked = if followed {
                fs::metadata(&path)
            } else {
                fs::symlink_metadata(&path)
            };
            looked.map_err(|error| serial_error(0, &path, &error))
        };
        let leads_to_file = path.is_file();
        let mut kind = look(false)?.file_type();
        let mut read = Look::Serial;
        if kind.is_symlink() && leads_to_file {
            kind = look(true)?.file_type();
            read = Look::SerialFollowed;
        }
        let enter = kind.is_dir() || (kind.is_symlink() && look(true)?.is_dir());
        if enter {
            let rules = self.plan.below(None, &path);
            self.open.push(Level::open(&path, 0, rules));
        }
        Ok(DirEntry::new(path, kind, 0, read))
    }

    /// The next entry or error below the root; none at the end.
    fn below(&mut self) -> Option<Result<DirEntry, Error>> {
        loop {
            let level = self.open.last_mut()?;
            if let Some(error) = level.failed.take() {
                self.open.pop();
                return Some(Err(error));
            }
            let Some(found) = level.entries.as_mut().and_then(Iterator::next) else {
                self.open.pop();
                continue;
            };
            let depth = level.depth + 1;
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    let error = io::Error::new(error.kind(), error.to_string());
                    return Some(Err(Error::Io(error).with_depth(depth)));
                }
            };
            let path = found.path();
            let kind = match found.file_type() {
                Ok(kind) => kind,
                Err(error) => return Some(Err(serial_error(depth, &path, &error))),
            };
            let entry = DirEntry::new(path, kind, depth, Look::Serial);
            if self.plan.skips(level.rules.as_ref(), &entry) {
                continue;
            }
            if kind.is_dir() {
                let rules = self.plan.below(level.rules.as_ref(), &entry.path);
                self.open.push(Level::open(&entry.path, depth, rules));
            }
            return Some(Ok(entry));
        }
    }
}

impl Iterator for Walk {
    type Item = Result<DirEntry, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stage == Stage::Above {
            self.stage = Stage::Root;
            let above = self.root.is_dir().then(|| self.plan.above(&self.root));
            if let Some(error) = above.flatten() {
                return Some(Err(error));
            }
        }
        if self.stage == Stage::Root {
            self.stage = Stage::Below;
            return Some(self.first());
        }
        self.below()
    }
}

/// A walk on several threads. Each calls its own visitor with the entries and errors it meets,
/// in no order; a directory is listed by one thread and what is below it by any.
pub struct WalkParallel {
    /// What the walk goes by.
    plan: Arc<Plan>,
    /// The root.
    root: PathBuf,
    /// How many threads; 0 for as many as the host has, 12 at most.
    threads: usize,
}

/// An entry a thread has still to visit, with the rules of the directory it is in.
struct Work {
    /// The entry.
    entry: DirEntry,
    /// The rules below the directory above it; they named it not.
    rules: Option<Arc<Rules>>,
}

/// What the threads of a walk share.
struct Shared {
    /// The work, and who is at it.
    queue: Mutex<Queue>,
    /// Told when work comes, and when a thread is done with its entry.
    changed: Condvar,
}

/// The work of a walk.
struct Queue {
    /// The entries to visit, the last found first.
    todo: Vec<Work>,
    /// How many threads are visiting an entry, and may find more.
    busy: usize,
    /// Set when a visitor said to stop.
    quit: bool,
}

impl Shared {
    /// The queue, whatever a thread that panicked left of it.
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds an entry to visit.
    fn push(&self, work: Work) {
        self.queue().todo.push(work);
        self.changed.notify_one();
    }

    /// Stops the walk.
    fn quit(&self) {
        self.queue().quit = true;
        self.changed.notify_all();
    }

    /// The next entry to visit, waiting for one while another thread may still find some; none
    /// when the walk is over.
    fn take(&self) -> Option<Work> {
        let mut queue = self.queue();
        loop {
            if queue.quit {
                return None;
            }
            if let Some(work) = queue.todo.pop() {
                queue.busy += 1;
                return Some(work);
            }
            if queue.busy == 0 {
                return None;
            }
            queue = (self.changed.wait(queue)).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// A thread's hold on the entry it is visiting. Dropped, the thread is at none; dropped by a
/// panic, the walk stops, so that no thread waits for work that will not come.
struct Busy<'a>(&'a Shared);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        let mut queue = self.0.queue();
        queue.busy -= 1;
        if thread::panicking() {
            queue.quit = true;
        }
        drop(queue);
        self.0.changed.notify_all();
    }
}

/// One thread of a parallel walk.
struct Worker<'a, 's> {
    /// What the walk goes by.
    plan: &'a Plan,
    /// What the threads share.
    shared: &'a Shared,
    /// The thread's visitor.
    visitor: Visitor<'s>,
}

impl Worker<'_, '_> {
    /// Visits entries until the walk is over.
    fn run(mut self) {
        while let Some(work) = self.shared.take() {
            let _busy = Busy(self.shared);
            if self.visit(work) == WalkState::Quit {
                self.shared.quit();
            }
        }
    }

    /// Visits one entry and, when it is a directory the visitor lets the walk enter, queues
    /// what is in it.
    fn visit(&mut self, work: Work) -> WalkState {
        // 1. Anything but a directory is only listed.
        let Work { entry, rules } = work;
        if !entry.is_dir() {
            return (self.visitor)(Ok(entry));
        }

        // 2. The ignore files above the root, once.
        let above = (entry.depth == 0).then(|| self.plan.above(&entry.path));
        if (above.flatten()).is_some_and(|error| (self.visitor)(Err(error)) == WalkState::Quit) {
            return WalkState::Quit;
        }

        // 3. The directory is read, then listed, then its read error if it had one.
        let depth = entry.depth;
        let path = entry.path.clone();
        let listing = fs::read_dir(&path);
        let rules = match &listing {
            Ok(_) => self.plan.below(rules.as_ref(), &path),
            Err(_) => None,
        };
        let state = (self.visitor)(Ok(entry));
        if state != WalkState::Continue {
            return state;
        }
        let listing = match listing {
            Ok(listing) => listing,
            Err(error) => {
                let error = Error::Io(error).with_path(&path).with_depth(depth);
                return (self.visitor)(Err(error));
            }
        };

        // 4. What is in it, then the entries that could not be read.
        let mut failed = Vec::new();
        for found in listing {
            match found {
                Ok(found) => {
                    if self.offer(rules.as_ref(), depth + 1, &found) == WalkState::Quit {
                        return WalkState::Quit;
                    }
                }
                Err(error) => failed.push(Error::Io(error).with_path(&path).with_depth(depth + 1)),
            }
        }
        for error in failed {
            if (self.visitor)(Err(error)) == WalkState::Quit {
                return WalkState::Quit;
            }
        }
        WalkState::Continue
    }

    /// Queues what the host listed as `found`, unless the walk leaves it out.
    fn offer(
        &mut self,
        rules: Option<&Arc<Rules>>,
        depth: usize,
        found: &fs::DirEntry,
    ) -> WalkState {
        let path = found.path();
        let kind = match found.file_type() {
            Ok(kind) => kind,
            Err(error) => {
                let error = (Error::Io(error).with_depth(depth))
                    .with_path(&path)
                    .with_depth(depth);
                return (self.visitor)(Err(error));
            }
        };
        let entry = DirEntry::new(path, kind, depth, Look::Parallel);
        if !self.plan.skips(rules, &entry) {
            self.shared.push(Work {
                entry,
                rules: rules.cloned(),
            });
        }
        WalkState::Continue
    }
}

impl WalkParallel {
    /// Walks. `visitors` is called once before the walk and once per thread, here; each visitor
    /// it gives is then called on one thread with the entries and errors that thread meets.
    /// The calling thread is one of the walk's threads.
    pub fn run<'s, F>(self, mut visitors: F)
    where
        F: FnMut() -> Box<dyn FnMut(Result<DirEntry, Error>) -> WalkState + Send + 's>,
    {
        // 1. The root, looked at through a link; a root that cannot be is the first visitor's.
        let mut first = visitors();
        let kind = match fs::metadata(&self.root) {
            Ok(meta) => meta.file_type(),
            Err(error) => {
                first(Err(Error::Io(error).with_depth(0).with_path(&self.root)));
                return;
            }
        };
        drop(first);
        let root = Work {
            entry: DirEntry::new(self.root, kind, 0, Look::Parallel),
            rules: None,
        };

        // 2. A visitor per thread, taken by each thread as it starts.
        let threads = match self.threads {
            0 => thread::available_parallelism()
                .map_or(1, usize::from)
                .min(DEFAULT_MAX_THREADS),
            threads => threads,
        };
        let seats: Mutex<Vec<Visitor<'s>>> = Mutex::new((0..threads).map(|_| visitors()).collect());
        let shared = Shared {
            queue: Mutex::new(Queue {
                todo: vec![root],
                busy: 0,
                quit: false,
            }),
            changed: Condvar::new(),
        };
        let plan: &Plan = &self.plan;
        let work = || {
            let seat = seats.lock().unwrap_or_else(PoisonError::into_inner).pop();
            if let Some(visitor) = seat {
                let worker = Worker {
                    plan,
                    shared: &shared,
                    visitor,
                };
                worker.run();
            }
        };

        // 3. The walk: this thread is one of them, so a thread that does not start costs speed
        //    alone.
        thread::scope(|scope| {
            for _ in 1..threads {
                // A thread that does not start leaves its share to the others.
                drop(thread::Builder::new().spawn_scoped(scope, work));
            }
            work();
        });
    }
}
