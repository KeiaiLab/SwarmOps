//! An object directory as git reads it: its packs, its loose objects, and the object directories
//! its `info/alternates` names, theirs in turn.
//!
//! Nothing here checks an object's bytes against its id: the caller hashes what it reads.
//! Replacement objects, grafts, `multi-pack-index`, bitmaps and the commit graph are not read:
//! git keeps a pack's `.idx` beside it whatever else it writes.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use super::discover;
use super::loose::{self, LooseError};
use super::pack::{Index, Kind, Pack, PackError};

/// How many deltas whose bases are named by id, each in another pack than its delta, are
/// followed from one object: far more than git ever writes, and an end to packs whose deltas
/// name each other in a circle.
const MAX_HOPS: usize = 64;

/// The most bytes read of an `info/alternates` file.
const MAX_ALTERNATES: u64 = 16 << 20;

/// Why an object did not read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OdbError {
    /// The data is damaged: a loose file, a pack or its index that does not decode, deltas
    /// without an end.
    Corrupt(String),
    /// The filesystem refused a read.
    Io(String),
}

impl fmt::Display for OdbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OdbError::Corrupt(reason) | OdbError::Io(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for OdbError {}

impl From<PackError> for OdbError {
    fn from(error: PackError) -> OdbError {
        match error {
            PackError::Io(reason) => OdbError::Io(reason),
            other => OdbError::Corrupt(other.to_string()),
        }
    }
}

impl From<LooseError> for OdbError {
    fn from(error: LooseError) -> OdbError {
        match error {
            LooseError::Io(reason) => OdbError::Io(reason),
            other => OdbError::Corrupt(other.to_string()),
        }
    }
}

/// One pack of an object directory: its index, read whole, and its file, opened when an object
/// of it is first read.
struct Packed {
    /// The pack's file, beside its index.
    path: PathBuf,
    index: Index,
    pack: RefCell<Option<Pack>>,
}

/// The packs of one object directory, as last listed.
#[derive(Default)]
struct Packs {
    /// The names of the index files in `pack/`, sorted: what a new listing is compared with.
    listed: Vec<String>,
    /// Whether the directory was listed at all.
    loaded: bool,
    held: Vec<Packed>,
}

/// An object directory with its alternates.
#[non_exhaustive]
pub struct Odb {
    /// The object directory itself, then its alternates in the order git reads them.
    dirs: Vec<PathBuf>,
    /// Why the alternates did not resolve, which fails every lookup as it fails git's.
    broken: Option<OdbError>,
    /// The packs of each of `dirs`.
    packs: RefCell<Vec<Packs>>,
}

impl fmt::Debug for Odb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Odb")
            .field("dirs", &self.dirs)
            .finish_non_exhaustive()
    }
}

impl Odb {
    /// The object directory `objects`, with the directories its `info/alternates` names (a
    /// relative one taken from `objects`) and theirs, each once. Nothing but those files is
    /// read yet; one that does not read or parse fails every lookup instead of this call.
    pub fn open(objects: &Path) -> Odb {
        let mut dirs = vec![objects.to_owned()];
        let mut broken = None;
        let mut seen = HashSet::new();
        let mut pending = vec![objects.to_owned()];
        while let Some(dir) = pending.pop() {
            let real = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if !seen.insert(real) {
                continue;
            }
            if dir != objects {
                dirs.push(dir.clone());
            }
            match alternates(&dir) {
                Ok(listed) => {
                    // The first listed is the first read: the stack pops the last pushed.
                    pending.extend(listed.into_iter().rev().map(|path| objects.join(path)));
                }
                Err(error) => {
                    broken.get_or_insert(error);
                }
            }
        }
        let packs = dirs.iter().map(|_| Packs::default()).collect();
        Odb {
            dirs,
            broken,
            packs: RefCell::new(packs),
        }
    }

    /// The object directory this was opened at.
    pub fn objects(&self) -> &Path {
        &self.dirs[0]
    }

    /// The kind and the length of the object `oid`, from its loose header or its pack entry,
    /// without inflating it whole. `None` when no directory holds it.
    pub fn header(&self, oid: &[u8; 20]) -> Result<Option<(Kind, u64)>, OdbError> {
        self.retried(|| self.header_once(oid, 0))
    }

    /// The kind and the bytes of the object `oid`, whatever its length. `None` when no
    /// directory holds it.
    pub fn read(&self, oid: &[u8; 20]) -> Result<Option<(Kind, Vec<u8>)>, OdbError> {
        self.retried(|| self.read_once(oid, 0))
    }

    /// Whether a pack or a loose file of any of the directories holds the object `oid`. A
    /// lookup that fails holds nothing.
    pub fn contains(&self, oid: &[u8; 20]) -> bool {
        let found = self.retried(|| {
            for at in 0..self.dirs.len() {
                self.load(at)?;
                let packs = self.packs.borrow();
                if packs[at]
                    .held
                    .iter()
                    .any(|packed| packed.index.find(oid).is_some())
                {
                    return Ok(Some(()));
                }
            }
            let loose = (self.dirs.iter()).any(|dir| loose::path(dir, oid).is_file());
            Ok(loose.then_some(()))
        });
        matches!(found, Ok(Some(())))
    }

    /// `lookup`, and once more when it found nothing or a pack's file was gone, if the packs on
    /// disk are no longer those listed: another process (git itself) adds and repacks them.
    fn retried<T>(
        &self,
        lookup: impl Fn() -> Result<Option<T>, OdbError>,
    ) -> Result<Option<T>, OdbError> {
        if let Some(error) = &self.broken {
            return Err(error.clone());
        }
        match lookup() {
            Ok(Some(found)) => Ok(Some(found)),
            first => {
                if self.refresh() {
                    lookup()
                } else {
                    first
                }
            }
        }
    }

    /// Lists the packs of the directory `at` and reads their indexes, unless that is done.
    fn load(&self, at: usize) -> Result<(), OdbError> {
        if self.packs.borrow()[at].loaded {
            return Ok(());
        }
        let dir = self.dirs[at].join("pack");
        let listed = list(&dir);
        let mut packs = Vec::with_capacity(listed.len());
        for name in &listed {
            let index_path = dir.join(name);
            let path = index_path.with_extension("pack");
            if !path.is_file() {
                continue;
            }
            let bytes = fs::read(&index_path)
                .map_err(|error| OdbError::Io(format!("pack/{name}: {error}")))?;
            let index = Index::parse(bytes)
                .map_err(|error| OdbError::Corrupt(format!("pack/{name}: {error}")))?;
            packs.push(Packed {
                path,
                index,
                pack: RefCell::new(None),
            });
        }
        self.packs.borrow_mut()[at] = Packs {
            listed,
            loaded: true,
            held: packs,
        };
        Ok(())
    }

    /// Forgets the packs of each directory whose listing changed since it was read, and says
    /// whether there was one.
    fn refresh(&self) -> bool {
        let Ok(mut packs) = self.packs.try_borrow_mut() else {
            return false;
        };
        let mut changed = false;
        for (at, dir) in self.dirs.iter().enumerate() {
            if packs[at].loaded && packs[at].listed != list(&dir.join("pack")) {
                packs[at] = Packs::default();
                changed = true;
            }
        }
        changed
    }

    /// Where a pack holds `oid`: the directory, the pack in it, and the offset there.
    fn locate(&self, oid: &[u8; 20]) -> Result<Option<(usize, usize, u64)>, OdbError> {
        for at in 0..self.dirs.len() {
            self.load(at)?;
            let packs = self.packs.borrow();
            for (nth, packed) in packs[at].held.iter().enumerate() {
                if let Some(offset) = packed.index.find(oid) {
                    return Ok(Some((at, nth, offset)));
                }
            }
        }
        Ok(None)
    }

    /// Runs `with` over the pack `nth` of the directory `at`, its file opened first if need be.
    fn with_pack<T>(
        &self,
        (at, nth): (usize, usize),
        with: impl FnOnce(&Pack, &Index) -> Result<T, PackError>,
    ) -> Result<T, OdbError> {
        let packs = self.packs.borrow();
        let packed = &packs[at].held[nth];
        if packed.pack.borrow().is_none() {
            let opened = Pack::open(&packed.path)?;
            let (held, listed) = (opened.object_count(), packed.index.len());
            if usize::try_from(held).ok() != Some(listed) {
                return Err(OdbError::Corrupt(format!(
                    "{} holds {held} objects, and its index lists {listed}",
                    packed.path.display()
                )));
            }
            *packed.pack.borrow_mut() = Some(opened);
        }
        let pack = packed.pack.borrow();
        let pack = pack
            .as_ref()
            .ok_or_else(|| OdbError::Io(format!("{} is not open", packed.path.display())))?;
        Ok(with(pack, &packed.index)?)
    }

    fn header_once(&self, oid: &[u8; 20], hops: usize) -> Result<Option<(Kind, u64)>, OdbError> {
        if hops > MAX_HOPS {
            return Err(too_many_hops());
        }
        if let Some((at, nth, offset)) = self.locate(oid)? {
            let found = self.with_pack((at, nth), |pack, index| {
                pack.header(offset, index, &mut |base| {
                    self.header_once(base, hops + 1).ok().flatten()
                })
            })?;
            return Ok(Some(found));
        }
        for dir in &self.dirs {
            if let Some(found) = loose::header(&loose::path(dir, oid))? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    fn read_once(&self, oid: &[u8; 20], hops: usize) -> Result<Option<(Kind, Vec<u8>)>, OdbError> {
        if hops > MAX_HOPS {
            return Err(too_many_hops());
        }
        if let Some((at, nth, offset)) = self.locate(oid)? {
            let found =
                self.with_pack((at, nth), |pack, index| {
                    pack.read(offset, u64::MAX, index, &mut |base| match self
                        .read_once(base, hops + 1)
                    {
                        Ok(found) => found.map(Ok),
                        Err(OdbError::Io(reason)) => Some(Err(PackError::Io(reason))),
                        Err(OdbError::Corrupt(reason)) => Some(Err(PackError::Corrupt(reason))),
                    })
                })?;
            return Ok(Some(found));
        }
        for dir in &self.dirs {
            if let Some(found) = loose::read(&loose::path(dir, oid))? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

fn too_many_hops() -> OdbError {
    OdbError::Corrupt(format!(
        "more than {MAX_HOPS} deltas in a row have their bases in other packs"
    ))
}

/// The names of the regular files of the directory `pack` that end in `.idx`, sorted; none
/// when it does not list.
fn list(pack: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(pack) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            Path::new(name).extension().is_some_and(|ext| ext == "idx") && pack.join(name).is_file()
        })
        .collect();
    names.sort_unstable();
    names
}

/// The object directories that `dir`'s `info/alternates` lists, as written; none when there
/// is no such file.
fn alternates(dir: &Path) -> Result<Vec<PathBuf>, OdbError> {
    let path = dir.join("info").join("alternates");
    let failed = |error: &dyn fmt::Display| OdbError::Io(format!("{}: {error}", path.display()));
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(failed(&"not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed(&error)),
    }
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed(&error)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_ALTERNATES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| failed(&error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_ALTERNATES {
        return Err(failed(&"longer than an alternates file is read"));
    }
    discover::parse_alternates(&bytes).ok_or_else(|| failed(&"it lists what is no path"))
}

#[cfg(test)]
mod tests {
    use super::super::zlib;
    use super::*;

    /// A directory of its own under the system's temporary one, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("ondisk-odb-{name}-{}", std::process::id()));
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

    fn oid(first: u8) -> [u8; 20] {
        let mut oid = [0x11; 20];
        oid[0] = first;
        oid
    }

    /// A version 2 index of `entries`, sorted by id.
    fn index(entries: &[([u8; 20], u32)]) -> Vec<u8> {
        let mut bytes = b"\xfftOc\0\0\0\x02".to_vec();
        for bucket in 0..=255u8 {
            let below = entries.iter().filter(|(oid, _)| oid[0] <= bucket).count();
            bytes.extend_from_slice(&u32::try_from(below).unwrap().to_be_bytes());
        }
        for (oid, _) in entries {
            bytes.extend_from_slice(oid);
        }
        bytes.extend(entries.iter().flat_map(|_| [0u8; 4]));
        for (_, offset) in entries {
            bytes.extend_from_slice(&offset.to_be_bytes());
        }
        bytes.extend_from_slice(&[0; 40]);
        bytes
    }

    /// A pack of whole objects, and the offset of each.
    fn pack(objects: &[(u8, &[u8])]) -> (Vec<u8>, Vec<u32>) {
        let mut bytes = b"PACK\0\0\0\x02".to_vec();
        bytes.extend_from_slice(&u32::try_from(objects.len()).unwrap().to_be_bytes());
        let mut offsets = Vec::new();
        for (kind, data) in objects {
            assert!(data.len() < 16, "one header byte holds the length");
            offsets.push(u32::try_from(bytes.len()).unwrap());
            bytes.push((kind << 4) | u8::try_from(data.len()).unwrap());
            bytes.extend_from_slice(&zlib::deflate(data));
        }
        bytes.extend_from_slice(&[0; 20]);
        (bytes, offsets)
    }

    fn put_pack(objects: &Path, name: &str, held: &[([u8; 20], u8, &[u8])]) {
        let dir = objects.join("pack");
        fs::create_dir_all(&dir).unwrap();
        let whole: Vec<(u8, &[u8])> = held.iter().map(|(_, kind, data)| (*kind, *data)).collect();
        let (bytes, offsets) = pack(&whole);
        let mut entries: Vec<([u8; 20], u32)> = held
            .iter()
            .zip(offsets)
            .map(|((oid, ..), at)| (*oid, at))
            .collect();
        entries.sort_unstable();
        fs::write(dir.join(format!("{name}.pack")), bytes).unwrap();
        fs::write(dir.join(format!("{name}.idx")), index(&entries)).unwrap();
    }

    #[test]
    fn packs_loose_files_and_alternates_are_read() {
        let scratch = Scratch::new("read");
        let (own, other) = (scratch.0.join("own"), scratch.0.join("other"));
        fs::create_dir_all(own.join("info")).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(own.join("info/alternates"), "# elsewhere\n../other\n").unwrap();
        put_pack(
            &own,
            "pack-a",
            &[(oid(1), 3, b"packed"), (oid(2), 1, b"commit")],
        );
        loose::write(&own, &oid(3), Kind::Tree, b"loose").unwrap();
        loose::write(&other, &oid(4), Kind::Tag, b"alternate").unwrap();
        put_pack(&other, "pack-b", &[(oid(5), 3, b"far")]);

        let odb = Odb::open(&own);
        assert_eq!(odb.objects(), own);
        let held: [([u8; 20], Kind, &[u8]); 5] = [
            (oid(1), Kind::Blob, b"packed"),
            (oid(2), Kind::Commit, b"commit"),
            (oid(3), Kind::Tree, b"loose"),
            (oid(4), Kind::Tag, b"alternate"),
            (oid(5), Kind::Blob, b"far"),
        ];
        for (oid, kind, data) in held {
            let len = u64::try_from(data.len()).unwrap();
            assert_eq!(odb.header(&oid), Ok(Some((kind, len))));
            assert_eq!(odb.read(&oid), Ok(Some((kind, data.to_vec()))));
            assert!(odb.contains(&oid));
        }
        assert_eq!(odb.header(&oid(9)), Ok(None));
        assert_eq!(odb.read(&oid(9)), Ok(None));
        assert!(!odb.contains(&oid(9)));
    }

    #[test]
    fn a_pack_added_later_is_found() {
        let scratch = Scratch::new("refresh");
        let odb = Odb::open(&scratch.0);
        assert_eq!(odb.read(&oid(1)), Ok(None));
        put_pack(&scratch.0, "pack-new", &[(oid(1), 3, b"new")]);
        assert_eq!(odb.read(&oid(1)), Ok(Some((Kind::Blob, b"new".to_vec()))));
        assert!(odb.contains(&oid(1)));
    }

    #[test]
    fn alternates_in_a_circle_are_read_once() {
        let scratch = Scratch::new("circle");
        let (one, two) = (scratch.0.join("one"), scratch.0.join("two"));
        for (dir, other) in [(&one, "../two"), (&two, "../one")] {
            fs::create_dir_all(dir.join("info")).unwrap();
            fs::write(dir.join("info/alternates"), other).unwrap();
        }
        loose::write(&two, &oid(7), Kind::Blob, b"there").unwrap();
        let odb = Odb::open(&one);
        assert_eq!(odb.read(&oid(7)), Ok(Some((Kind::Blob, b"there".to_vec()))));
        assert_eq!(odb.read(&oid(8)), Ok(None));
    }

    #[test]
    fn a_damaged_index_fails_the_lookup() {
        let scratch = Scratch::new("damaged");
        put_pack(&scratch.0, "pack-a", &[(oid(1), 3, b"held")]);
        fs::write(scratch.0.join("pack/pack-a.idx"), b"no index").unwrap();
        let odb = Odb::open(&scratch.0);
        assert!(matches!(odb.read(&oid(1)), Err(OdbError::Corrupt(_))));
        assert!(!odb.contains(&oid(1)));
    }

    #[test]
    fn alternates_that_do_not_parse_fail_every_lookup() {
        let scratch = Scratch::new("broken");
        fs::create_dir_all(scratch.0.join("info")).unwrap();
        fs::write(scratch.0.join("info/alternates"), b"\xff\xfe\n").unwrap();
        let odb = Odb::open(&scratch.0);
        assert!(matches!(odb.header(&oid(1)), Err(OdbError::Io(_))));
        assert!(matches!(odb.read(&oid(1)), Err(OdbError::Io(_))));
    }
}
