//! [`GixSource`], the [`GitSource`] of a repository on disk, read with the crate's own code
//! (the private `ondisk` modules): the git directory found, its configuration, its refs and its
//! objects. The name is from the time gix read them; gix is now a development dependency that
//! the tests hold this reader against (`tests/ondisk.rs`).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::ondisk::config::Config;
use crate::ondisk::discover;
use crate::ondisk::odb::{Odb, OdbError};
use crate::ondisk::pack::Kind;
use crate::ondisk::refs::{RefError, RefStore};
use crate::source;
use crate::{GitOid, GitSource, ObjectFormat, RawKind, RawTag, SourceError, Unsupported};

/// A [`GitSource`] over a git repository on disk.
///
/// It opens the repository at the path it is given and nowhere above it, and reads the
/// repository's own configuration alone: no global or system configuration, no include, no
/// `GIT_*` variable. It refuses, before any read, a repository whose objects are named by another
/// hash than SHA-1 (`extensions.objectFormat`), one whose refs are kept otherwise than as files
/// (`extensions.refStorage`), a shallow clone, a partial clone
/// ([`Unsupported::PartialClone`]), one that needs an extension it does not know
/// ([`Unsupported::Extension`]), one where a file it reads in the git directory is a FIFO, a
/// socket or a device ([`Unsupported::SpecialFile`]), and one where a file it reads whole there,
/// a ref among them, is longer than 16 MiB ([`Unsupported::FileTooLong`]). Replacement objects
/// never apply, and no revision syntax is read. Every object [`read`] returns is checked against
/// its id.
///
/// [`read`]: GitSource::read
#[non_exhaustive]
pub struct GixSource {
    repo: Repository,
    /// The objects of a push git holds apart, looked in before the repository's
    /// ([`GixSource::open_quarantine`]).
    quarantine: Option<Odb>,
}

impl fmt::Debug for GixSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GixSource")
            .field("git_dir", &self.repo.git_dir)
            .field("quarantine", &self.quarantine.as_ref().map(|_| "objects"))
            .finish()
    }
}

/// A repository as [`open_repository`] opened it: where its files are, and its refs and objects.
pub(crate) struct Repository {
    /// The git directory: `HEAD` and what else belongs to this work tree alone.
    pub(crate) git_dir: PathBuf,
    /// The common directory of its work trees: `config`, `refs/`, `packed-refs`, `objects/`.
    pub(crate) common_dir: PathBuf,
    /// Whether it has no work tree: `core.bare`, or else what its layout says.
    pub(crate) bare: bool,
    /// Its refs.
    pub(crate) refs: RefStore,
    /// Its objects, with its alternates'.
    pub(crate) objects: Odb,
}

impl GixSource {
    /// Opens the repository at `path`, a work tree or a git directory (a bare `repo.git`):
    /// `<path>/.git`, or else `path` itself.
    ///
    /// [`SourceError::NotARepo`] when there is no repository there,
    /// [`SourceError::Unsupported`] for one it does not read as it is, a special file where it
    /// reads one among them.
    pub fn open(path: &Path) -> Result<GixSource, SourceError> {
        Ok(GixSource {
            repo: open_repository(path)?,
            quarantine: None,
        })
    }

    /// Opens the bare repository `git_dir` as [`GixSource::open`] does, its objects looked up in
    /// `quarantine` first: the object directory git's receive-pack keeps a push's objects in
    /// until its `pre-receive` hook accepts them (`GIT_QUARANTINE_PATH`). No object-directory
    /// variable is read, so the quarantine is opened on its own; nothing is written into it.
    pub fn open_quarantine(git_dir: &Path, quarantine: &Path) -> Result<GixSource, SourceError> {
        let repo = open_repository(git_dir)?;
        if !quarantine.is_dir() {
            return Err(SourceError::Io {
                reason: format!(
                    "opening the quarantine: {} is no directory",
                    quarantine.display()
                ),
            });
        }
        Ok(GixSource {
            repo,
            quarantine: Some(Odb::open(quarantine)),
        })
    }

    /// The object the ref `name` points at, through symbolic refs, tags not peeled.
    fn follow(&self, name: &str) -> Result<GitOid, SourceError> {
        let reference = match self.repo.refs.find(name) {
            Ok(Some(reference)) => reference,
            // No ref has the name, or it is no ref name at all (`main~3`, `a..b`).
            Ok(None) => return Err(not_found(name)),
            Err(error) if error.is_validation() => return Err(not_found(name)),
            Err(error) => return Err(io(&error)),
        };
        match self.repo.refs.follow(&reference) {
            Ok(id) => Ok(GitOid(id)),
            // A symbolic ref to a ref that does not exist, as the `HEAD` of an unborn branch.
            Err(error) if error.is_not_found() => Err(not_found(name)),
            Err(error) => Err(io(&error)),
        }
    }

    /// The commit `oid` peels to, through annotated tags: each object read once its header lets
    /// it through the size gate ([`read_bounded`]) and its hash checked before its kind is
    /// trusted (a loose file can hold another kind than its id names: [`SourceError::Corrupt`]),
    /// each tag's head parsed ([`RawTag::parse`]: a malformed one is [`SourceError::Corrupt`]),
    /// and its object followed. The walk ends: a tag's id hashes the bytes that name the next
    /// object, so tags cannot name each other in a cycle.
    ///
    /// [`read_bounded`]: source::read_bounded
    fn peel(&self, name: &str, mut oid: GitOid) -> Result<GitOid, SourceError> {
        loop {
            let (kind, bytes) = source::read_bounded(self, oid)?;
            match kind {
                RawKind::Commit => return Ok(oid),
                RawKind::Tag => {
                    let head = RawTag::parse(&bytes).map_err(|error| SourceError::Corrupt {
                        oid,
                        reason: error.to_string(),
                    })?;
                    oid = head.object();
                }
                kind => {
                    return Err(SourceError::NotACommit {
                        name: name.to_owned(),
                        kind,
                    });
                }
            }
        }
    }

    /// The object directories `oid` is looked up in: the quarantine's first, when there is one.
    fn stores(&self) -> impl Iterator<Item = &Odb> {
        self.quarantine.iter().chain([&self.repo.objects])
    }
}

impl GitSource for GixSource {
    fn object_format(&self) -> ObjectFormat {
        // `open` refuses every other format.
        ObjectFormat::Sha1
    }

    fn resolve(&self, name: &str) -> Result<GitOid, SourceError> {
        // 40 hex digits name an object before any ref, as git takes them; an id the repository
        // lacks names nothing.
        if let Some(oid) = GitOid::from_hex(name.as_bytes()) {
            return self.peel(name, oid).map_err(|error| match error {
                SourceError::Missing { oid: missing } if missing == oid => not_found(name),
                error => error,
            });
        }
        let target = self.follow(name)?;
        self.peel(name, target)
    }

    fn header(&self, oid: GitOid) -> Result<(RawKind, u64), SourceError> {
        for store in self.stores() {
            let found = store.header(&oid.0).map_err(|error| damaged(oid, &error))?;
            if let Some((kind, size)) = found {
                return Ok((raw_kind(kind), size));
            }
        }
        Err(SourceError::Missing { oid })
    }

    fn read(&self, oid: GitOid) -> Result<(RawKind, Vec<u8>), SourceError> {
        for store in self.stores() {
            let found = store.read(&oid.0).map_err(|error| damaged(oid, &error))?;
            if let Some((kind, bytes)) = found {
                return checked(oid, raw_kind(kind), bytes);
            }
        }
        Err(SourceError::Missing { oid })
    }
}

/// The repository at `path`, a work tree or a git directory (`<path>/.git`, or else `path`
/// itself), read by its own configuration alone: no global or system configuration, no include
/// and no `GIT_*` variable, and replacement objects never applied. It refuses, before any read,
/// a repository where a file it reads in the git directory is a FIFO, a socket or a device, or
/// one it reads whole longer than 16 MiB ([`GitDir`]), one whose objects are named by another
/// hash than SHA-1, one whose refs are kept otherwise than as files, a partial clone, one that
/// needs an extension it does not know, and a shallow clone. [`GixSource::open`] and
/// [`GixSink::open`](crate::GixSink::open) both open through it, so that the export writes only
/// repositories the import reads.
pub(crate) fn open_repository(path: &Path) -> Result<Repository, SourceError> {
    let Some((git_dir, found)) = GitDir::find(path)? else {
        let reason = match discover::locate(path) {
            Err(reason) => reason,
            Ok(_) => format!("\"{}\" stopped being a git repository", path.display()),
        };
        return Err(SourceError::NotARepo {
            reason: bounded(reason),
        });
    };
    git_dir.check()?;

    // 1. The repository's own configuration, which names what it cannot be read without.
    let mut config = git_dir.config(&git_dir.common.join("config"))?;
    refuse_extensions(&config)?;
    refuse_format(&config)?;
    if matches!(
        config.boolean("extensions", None, "worktreeConfig"),
        Ok(Some(true))
    ) {
        config.merge(git_dir.config(&git_dir.git.join("config.worktree"))?);
        refuse_extensions(&config)?;
    }

    // 2. A shallow clone lists the commits whose parents it lacks.
    let shallow = fs::metadata(found.common_dir.join("shallow"));
    if shallow.is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0) {
        return Err(SourceError::Unsupported(Unsupported::Shallow));
    }

    // 3. Its refs and its objects; no replacement object is ever looked for.
    let bare = match config.boolean("core", None, "bare") {
        Ok(Some(bare)) => bare,
        Ok(None) | Err(_) => !found.has_work_tree,
    };
    Ok(Repository {
        refs: RefStore::new(found.git_dir.clone(), found.common_dir.clone()),
        objects: Odb::open(&found.common_dir.join("objects")),
        git_dir: found.git_dir,
        common_dir: found.common_dir,
        bare,
    })
}

/// `bytes`, read as the object `oid` of `kind`, when they hash to `oid`;
/// [`SourceError::Corrupt`] otherwise.
fn checked(oid: GitOid, kind: RawKind, bytes: Vec<u8>) -> Result<(RawKind, Vec<u8>), SourceError> {
    match not_the_object(oid, kind, &bytes) {
        None => Ok((kind, bytes)),
        Some(reason) => Err(SourceError::Corrupt { oid, reason }),
    }
}

/// Why `bytes`, read as the object `oid` of `kind`, are not that object: they hash to another
/// id, or git's collision detection flags them. `None` when they hash to `oid`.
pub(crate) fn not_the_object(oid: GitOid, kind: RawKind, bytes: &[u8]) -> Option<String> {
    match crate::oid::checked_hash(kind, bytes) {
        Some(hashed) if hashed == oid => None,
        Some(hashed) => Some(format!("its bytes, a {kind}, hash to {hashed}")),
        None => {
            Some("git's collision detection flags its bytes as a SHA-1 collision attack".to_owned())
        }
    }
}

/// Where a repository's files are: its git directory, and the common directory that a linked
/// work tree shares with its main one (the git directory itself otherwise).
///
/// Opening a FIFO blocks until something opens it for writing, and a device's read can block or
/// never end, and git opens and reads the files of a git directory without looking at what they
/// are. An extracted archive can hold such a file where git keeps one. So every file that the
/// open, and the source's lookups after it, read here is looked at first, by its metadata, which
/// follows symlinks and opens nothing ([`GitDir::find`], [`GitDir::check`]), and one that is no
/// regular file and no directory is refused ([`Unsupported::SpecialFile`]). Anything else is left
/// to the open and the lookups, which fail on it rather than block: a file that is missing or
/// cannot be looked at, a directory where a file should be. A loose object is read only when its
/// metadata says it is a regular file, and so are a pack and its index. The files read whole, the
/// refs among them, are bounded too ([`MAX_WHOLE_LEN`]). The repository's files are taken as they
/// are when it opens: one swapped for a FIFO later is not opened either, since each read looks
/// at the file's metadata first, but a window between the look and the open remains.
struct GitDir {
    /// The git directory: `HEAD`, the other pseudo-refs, `config.worktree` and `commondir`.
    git: PathBuf,
    /// The common directory: `config`, `packed-refs`, `refs/`, `objects/` and `worktrees/`.
    common: PathBuf,
}

impl GitDir {
    /// The repository at `path`: `<path>/.git`, or else `path` itself (`path` alone when its
    /// last component is `.git`), the first that [`discover::is_git`] takes, with the files that
    /// call reads in each looked at before ([`GitDir::check_candidate`]). `None` where there is
    /// no repository, which [`open_repository`] then reports.
    fn find(path: &Path) -> Result<Option<(GitDir, discover::Found)>, SourceError> {
        let candidates = if path.ends_with(discover::DOT_GIT) {
            vec![path.to_owned()]
        } else {
            vec![path.join(discover::DOT_GIT), path.to_owned()]
        };
        for candidate in candidates {
            GitDir::check_candidate(&candidate)?;
            let Ok(found) = discover::is_git(&candidate) else {
                continue;
            };
            let git_dir = GitDir {
                git: found.git_dir.clone(),
                common: found.common_dir.clone(),
            };
            return Ok(Some((git_dir, found)));
        }
        Ok(None)
    }

    /// Refuses a special file among those [`discover::is_git`] reads to see whether
    /// `candidate` holds a git directory: `HEAD`, `commondir` and `gitdir` of the directory it
    /// names, itself or the one its `.git` file names (the source reads that file only when it is a
    /// regular file, and at most 64 KiB of it).
    fn check_candidate(candidate: &Path) -> Result<(), SourceError> {
        let Ok(metadata) = fs::metadata(candidate) else {
            return Ok(());
        };
        let dir = if metadata.is_file() {
            match discover::gitdir_file(candidate) {
                Ok(dir) => dir,
                Err(_) => return Ok(()),
            }
        } else {
            candidate.to_owned()
        };
        let found = GitDir {
            git: dir.clone(),
            common: dir,
        };
        // the source reads nothing else where there is no `HEAD`, and `gitdir` only beside a `commondir`.
        let head = found.present_whole(&found.git.join("HEAD"))?;
        if head && found.present(&found.git.join("commondir"))? {
            found.present(&found.git.join("gitdir"))?;
        }
        Ok(())
    }

    /// Refuses a special file among the rest of what the source reads as it opens the repository, and
    /// the source's lookups after it: `config` and `config.worktree` (which it reads under
    /// `extensions.worktreeConfig`), each read whole, `packed-refs`, the loose refs
    /// ([`GitDir::check_refs`]) and the alternates ([`GitDir::check_alternates`]).
    fn check(&self) -> Result<(), SourceError> {
        self.present_whole(&self.common.join("config"))?;
        self.present_whole(&self.git.join("config.worktree"))?;
        self.present(&self.common.join("packed-refs"))?;
        self.check_refs()?;
        self.check_alternates()
    }

    /// Refuses a special file among the loose refs a lookup can read, directly or through a
    /// symbolic ref: the pseudo-refs at the top of the git directory, of the common one and of
    /// each linked work tree's (`worktrees/<id>/`) — `HEAD`, `FETCH_HEAD` and every other name
    /// of capitals and `_`, which it reads there — and every file under their `refs/`, through
    /// symlinked directories too, each directory once; and one longer than [`MAX_WHOLE_LEN`],
    /// since the source reads a ref whole.
    fn check_refs(&self) -> Result<(), SourceError> {
        let mut tops = vec![self.git.clone(), self.common.clone()];
        if let Ok(linked) = fs::read_dir(self.common.join("worktrees")) {
            tops.extend(linked.flatten().map(|entry| entry.path()));
        }
        let mut seen = HashSet::new();
        let mut dirs = Vec::new();
        for top in tops {
            let Ok(real) = fs::canonicalize(&top) else {
                continue;
            };
            if !seen.insert(real) {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&top) {
                for entry in entries.flatten() {
                    if is_pseudo_ref(&entry.file_name()) {
                        self.present_whole(&entry.path())?;
                    }
                }
            }
            dirs.push(top.join("refs"));
        }
        while let Some(dir) = dirs.pop() {
            let Ok(real) = fs::canonicalize(&dir) else {
                continue;
            };
            if !seen.insert(real) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(metadata) = fs::metadata(&path) else {
                    continue;
                };
                if metadata.is_dir() {
                    dirs.push(path);
                } else {
                    self.refuse_special_or_long(&path, &metadata)?;
                }
            }
        }
        Ok(())
    }

    /// Refuses a special `objects/info/alternates` of the object directory, and of each object
    /// directory it names in turn, as the source reads them when it opens the repository
    /// (a relative path is taken from the repository's own
    /// `objects`), and one longer than [`MAX_WHOLE_LEN`], since the source reads each whole: each is
    /// read here as [`GitDir::read_whole`] reads it, to follow it.
    fn check_alternates(&self) -> Result<(), SourceError> {
        let objects = self.common.join("objects");
        let mut dirs = vec![objects.clone()];
        let mut seen = HashSet::new();
        while let Some(dir) = dirs.pop() {
            let Ok(real) = fs::canonicalize(&dir) else {
                continue;
            };
            if !seen.insert(real) {
                continue;
            }
            let alternates = dir.join("info").join("alternates");
            let Some(listed) = self.read_whole(&alternates)? else {
                continue;
            };
            // A file that does not parse fails the lookups, not the open.
            let Some(listed) = discover::parse_alternates(&listed) else {
                continue;
            };
            dirs.extend(listed.into_iter().map(|alternate| objects.join(alternate)));
        }
        Ok(())
    }

    /// The configuration file at `path` (the common directory's `config`, the git directory's
    /// `config.worktree`), read as git reads its repository format (no includes), as
    /// [`GitDir::read_whole`] reads it: empty where the file is not there or does not read, and
    /// [`SourceError::NotARepo`] where it does not parse.
    fn config(&self, path: &Path) -> Result<Config, SourceError> {
        let Some(bytes) = self.read_whole(path)? else {
            return Ok(Config::default());
        };
        Config::parse(&bytes).map_err(|error| SourceError::NotARepo {
            reason: format!(
                "its configuration could not be loaded: {}: {error}",
                self.named(path)
            ),
        })
    }

    /// Whether the file at `path` is there, refusing it when it is a special file. One whose
    /// metadata cannot be read is as good as absent: its open fails rather than blocks.
    fn present(&self, path: &Path) -> Result<bool, SourceError> {
        let Ok(metadata) = fs::metadata(path) else {
            return Ok(false);
        };
        self.refuse_special(path, &metadata)?;
        Ok(true)
    }

    /// [`GitDir::present`], for a file it reads whole: a regular file longer than
    /// [`MAX_WHOLE_LEN`] is refused too.
    fn present_whole(&self, path: &Path) -> Result<bool, SourceError> {
        let Ok(metadata) = fs::metadata(path) else {
            return Ok(false);
        };
        self.refuse_special_or_long(path, &metadata)?;
        Ok(true)
    }

    /// The bytes of the file at `path`, which it reads whole, once
    /// [`GitDir::present_whole`] has looked at it, and no more than [`MAX_WHOLE_LEN`] of them
    /// (one that grew since is refused). `None` where it is not there or does not read, which
    /// the open then reports.
    fn read_whole(&self, path: &Path) -> Result<Option<Vec<u8>>, SourceError> {
        if !self.present_whole(path)? {
            return Ok(None);
        }
        let Ok(file) = fs::File::open(path) else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_WHOLE_LEN + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return Ok(None);
        }
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if len > MAX_WHOLE_LEN {
            return Err(self.too_long(path, len));
        }
        Ok(Some(bytes))
    }

    /// [`GitDir::refuse_special`], for a file it reads whole: a regular file longer than
    /// [`MAX_WHOLE_LEN`] is refused too.
    fn refuse_special_or_long(
        &self,
        path: &Path,
        metadata: &fs::Metadata,
    ) -> Result<(), SourceError> {
        self.refuse_special(path, metadata)?;
        if metadata.is_file() && metadata.len() > MAX_WHOLE_LEN {
            return Err(self.too_long(path, metadata.len()));
        }
        Ok(())
    }

    /// Refuses the file at `path`, whose metadata (symlinks followed) is `metadata`, when it is
    /// neither a regular file nor a directory: a FIFO, a socket or a device.
    fn refuse_special(&self, path: &Path, metadata: &fs::Metadata) -> Result<(), SourceError> {
        if metadata.is_file() || metadata.is_dir() {
            return Ok(());
        }
        let file = self.named(path);
        Err(SourceError::Unsupported(Unsupported::SpecialFile(file)))
    }

    /// The refusal of the file at `path`, `len` bytes long, past [`MAX_WHOLE_LEN`].
    fn too_long(&self, path: &Path, len: u64) -> SourceError {
        SourceError::Unsupported(Unsupported::FileTooLong {
            file: self.named(path),
            len,
            max: MAX_WHOLE_LEN,
        })
    }

    /// The file at `path` as a refusal names it: by its path in the common directory or in the
    /// git directory, or by its own path outside them (an alternate object directory elsewhere).
    fn named(&self, path: &Path) -> String {
        let file = [&self.common, &self.git]
            .into_iter()
            .find_map(|root| path.strip_prefix(root).ok())
            .unwrap_or(path);
        file.display().to_string()
    }
}

/// The longest file of the git directory that the source reads into memory whole, `HEAD`
/// and every other ref file (a loose ref, a pseudo-ref), `config`, `config.worktree` and
/// `objects/info/alternates`: 16 MiB, far past any that git writes. A longer one, which a sparse
/// file can claim at no cost in disk, is refused unread ([`Unsupported::FileTooLong`]).
const MAX_WHOLE_LEN: u64 = 16 << 20;

/// Whether `name`, at the top of a git directory, is a pseudo-ref's (`HEAD`, `FETCH_HEAD`,
/// `ORIG_HEAD`, …): capitals and `_` alone, as a ref of such a name is read there.
fn is_pseudo_ref(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
    })
}

/// The extensions, lowercase as git compares them, that change nothing the source reads, or that
/// [`refuse_extensions`] reads by value (`objectFormat`, `refStorage`): git's known ones but
/// `partialClone`.
const READ_EXTENSIONS: [&str; 8] = [
    "noop",
    "noop-v1",
    "preciousobjects",
    "worktreeconfig",
    "objectformat",
    "refstorage",
    "compatobjectformat",
    "relativeworktrees",
];

/// Refuses a configuration whose objects are named by another hash than SHA-1, whose refs are
/// kept otherwise than as files (`extensions.refStorage = files` is the default, written out),
/// of a partial clone, or that needs an extension past [`READ_EXTENSIONS`].
fn refuse_extensions(config: &Config) -> Result<(), SourceError> {
    if let Some(format) = config.string("extensions", None, "objectFormat")
        && !format.eq_ignore_ascii_case("sha1")
    {
        return Err(SourceError::Unsupported(Unsupported::ObjectFormat(format)));
    }
    if let Some(storage) = config.string("extensions", None, "refStorage")
        && !storage.eq_ignore_ascii_case("files")
    {
        return Err(SourceError::Unsupported(Unsupported::RefStorage(storage)));
    }
    if let Some(remote) = promisor(config) {
        return Err(SourceError::Unsupported(Unsupported::PartialClone(remote)));
    }

    // Every other extension: git refuses one it does not know, and the source one it does not read.
    for name in config.keys("extensions") {
        if !READ_EXTENSIONS.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(SourceError::Unsupported(Unsupported::Extension(name)));
        }
    }
    Ok(())
}

/// Refuses a configuration whose repository format git does not read: a
/// `core.repositoryFormatVersion` that is no number or neither 0 nor 1, and an extension that
/// needs version 1 (`objectFormat`, `relativeWorktrees`) under version 0.
fn refuse_format(config: &Config) -> Result<(), SourceError> {
    let refused = |reason: &str| SourceError::NotARepo {
        reason: format!("its configuration could not be loaded: {reason}"),
    };
    let version = match config.string("core", None, "repositoryFormatVersion") {
        None => 0,
        Some(written) => match integer(&written) {
            Some(version @ (0 | 1)) => version,
            Some(_) => {
                return Err(refused(
                    "core.repositoryFormatVersion: only versions 0 and 1 are read",
                ));
            }
            None => return Err(refused("core.repositoryFormatVersion is no number")),
        },
    };
    let relative = config.boolean("extensions", None, "relativeWorktrees");
    if relative.is_err() {
        return Err(refused("extensions.relativeWorktrees is no boolean"));
    }
    if version == 0 {
        if config.string("extensions", None, "objectFormat").is_some() {
            return Err(refused(
                "extensions.objectFormat needs core.repositoryFormatVersion = 1",
            ));
        }
        if relative != Ok(None) {
            return Err(refused(
                "extensions.relativeWorktrees needs core.repositoryFormatVersion = 1",
            ));
        }
    }
    Ok(())
}

/// The number `written` is in a configuration: digits after an optional sign, then an optional
/// `k`, `m` or `g` of either case that multiplies it by 1024 once, twice or three times.
fn integer(written: &str) -> Option<i64> {
    let (digits, shift) = match written.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => (&written[..written.len() - 1], 10),
        b'm' => (&written[..written.len() - 1], 20),
        b'g' => (&written[..written.len() - 1], 30),
        _ => (written, 0),
    };
    digits.parse::<i64>().ok()?.checked_mul(1 << shift)
}

/// The promisor remote of a partial clone, as git's `promisor-remote.c` reads it:
/// `extensions.partialClone`, or else the first remote whose `promisor` is true (or does not
/// read as a boolean, which git refuses).
fn promisor(config: &Config) -> Option<String> {
    if let Some(remote) = config.string("extensions", None, "partialClone") {
        return Some(remote);
    }
    config.subsections("remote").into_iter().find(|name| {
        let promisor = config.boolean("remote", Some(name), "promisor");
        !matches!(promisor, Ok(None | Some(false)))
    })
}

fn not_found(name: &str) -> SourceError {
    SourceError::RefNotFound {
        name: name.to_owned(),
    }
}

/// A failure to read the object `oid`: [`SourceError::Corrupt`] for damaged data,
/// [`SourceError::Io`] otherwise.
fn damaged(oid: GitOid, error: &OdbError) -> SourceError {
    match error {
        OdbError::Corrupt(reason) => SourceError::Corrupt {
            oid,
            reason: bounded(reason.clone()),
        },
        other => SourceError::Io {
            reason: bounded(format!("reading object {oid}: {other}")),
        },
    }
}

fn io(error: &RefError) -> SourceError {
    SourceError::Io {
        reason: reason(error),
    }
}

/// The most bytes a reason keeps: a ref file can be [`MAX_WHOLE_LEN`] long, and so can a
/// configuration that names what it holds.
const MAX_REASON_LEN: usize = 1024;

/// What ends a reason cut at [`MAX_REASON_LEN`].
const CUT: &str = "…";

/// What `error` says, cut past [`MAX_REASON_LEN`] bytes.
pub(crate) fn reason(error: &dyn fmt::Display) -> String {
    bounded(error.to_string())
}

/// `reason`, cut at a character boundary to [`MAX_REASON_LEN`] bytes and ended by [`CUT`] when
/// longer.
fn bounded(mut reason: String) -> String {
    if reason.len() <= MAX_REASON_LEN {
        return reason;
    }
    let end = (0..=MAX_REASON_LEN)
        .rev()
        .find(|&end| reason.is_char_boundary(end))
        .unwrap_or(0);
    reason.truncate(end);
    reason.push_str(CUT);
    reason
}

/// A pack's or a loose object's kind `kind` as a [`RawKind`].
pub(crate) fn raw_kind(kind: Kind) -> RawKind {
    match kind {
        Kind::Commit => RawKind::Commit,
        Kind::Tree => RawKind::Tree,
        Kind::Blob => RawKind::Blob,
        Kind::Tag => RawKind::Tag,
    }
}

/// `kind` as the object directory names it.
pub(crate) fn pack_kind(kind: RawKind) -> Kind {
    match kind {
        RawKind::Commit => Kind::Commit,
        RawKind::Tree => Kind::Tree,
        RawKind::Blob => Kind::Blob,
        RawKind::Tag => Kind::Tag,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reason past the bound is cut at a character boundary and marked; one within it is kept.
    #[test]
    fn a_long_reason_is_cut() {
        let short = "x".repeat(MAX_REASON_LEN);
        assert_eq!(bounded(short.clone()), short);

        // `é` is two bytes: the bound falls inside the last one kept whole.
        let long = format!("{}é{}", "x".repeat(MAX_REASON_LEN - 1), "y".repeat(10));
        let cut = bounded(long);
        assert_eq!(cut, format!("{}{CUT}", "x".repeat(MAX_REASON_LEN - 1)));
    }

    #[test]
    fn bytes_that_do_not_hash_to_their_oid_are_corrupt() {
        let bytes = b"what the id names\n".to_vec();
        let oid = crate::git_hash(RawKind::Blob, &bytes);
        assert_eq!(
            checked(oid, RawKind::Blob, bytes.clone()),
            Ok((RawKind::Blob, bytes.clone()))
        );
        // Other bytes under the id, and the same bytes under another kind, hash otherwise.
        for (kind, other) in [
            (RawKind::Blob, b"what another id names\n".to_vec()),
            (RawKind::Commit, bytes),
        ] {
            assert!(
                matches!(
                    checked(oid, kind, other),
                    Err(SourceError::Corrupt { oid: named, .. }) if named == oid
                ),
                "{kind}"
            );
        }
    }

    /// Bytes git's collision detection flags are corrupt under the id they hash to.
    #[test]
    fn flagged_bytes_are_corrupt() {
        let bytes = b"flagged\n";
        let oid = crate::git_hash(RawKind::Blob, bytes);
        crate::oid::flagged::flag(RawKind::Blob, bytes);
        let got = checked(oid, RawKind::Blob, bytes.to_vec());
        assert!(
            matches!(&got, Err(SourceError::Corrupt { oid: named, reason })
                if *named == oid && reason.contains("collision detection")),
            "{got:?}"
        );
    }

    /// A failed read that is not damaged data is `Io`, naming the object.
    #[test]
    fn an_unclassed_read_failure_is_io() {
        let oid = crate::git_hash(RawKind::Blob, b"x\n");
        let failed = OdbError::Io("the disk failed".to_owned());
        let want = format!("reading object {oid}: the disk failed");
        assert_eq!(damaged(oid, &failed), SourceError::Io { reason: want });
    }

    /// Damaged data is `Corrupt` under the object's id.
    #[test]
    fn a_damaged_read_is_corrupt() {
        let oid = crate::git_hash(RawKind::Blob, b"x\n");
        let failed = OdbError::Corrupt("it does not inflate".to_owned());
        let want = SourceError::Corrupt {
            oid,
            reason: "it does not inflate".to_owned(),
        };
        assert_eq!(damaged(oid, &failed), want);
    }

    /// A configuration's numbers read as git reads them.
    #[test]
    fn a_configured_number_reads() {
        for (written, want) in [
            ("0", Some(0)),
            ("1", Some(1)),
            ("-1", Some(-1)),
            ("2k", Some(2048)),
            ("1M", Some(1 << 20)),
            ("1g", Some(1 << 30)),
            ("", None),
            ("k", None),
            ("one", None),
            ("9223372036854775807k", None),
        ] {
            assert_eq!(integer(written), want, "{written:?}");
        }
    }
}
