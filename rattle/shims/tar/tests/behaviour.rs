//! What SwarmOps relies on of the `tar` crate, seen from outside it: the bytes of the archives
//! it writes, what it reads back from them, the files and directories it unpacks, and what it
//! refuses. The file names `tar` alone, so it is a test crate of the Rattle build, where that
//! name is the shim (`rattle/shims/tar`), and of Cargo, where it is the crate itself: both have
//! to pass it. A sum that is written out here is the crate's.
#![cfg(unix)]

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tar::{Archive, Builder, EntryType, Header};

/// A directory of one test's own, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    /// A new, empty directory for the test `name`.
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tar-behaviour-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A source of numbers that gives the same ones in every run.
struct Rng(u64);

impl Rng {
    /// The next number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number below `limit`.
    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(limit).unwrap()).unwrap()
    }

    /// One of `items`.
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// `sum`, with `bytes` added to what it is a sum of.
fn add(sum: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(sum, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The sum of nothing.
const EMPTY: u64 = 0xcbf2_9ce4_8422_2325;

/// Names a path is made of: plain, long, with a space, not ASCII, and not UTF-8.
const WORDS: [&[u8]; 9] = [
    b"a",
    b"repo.git",
    b"with space",
    "디렉터리".as_bytes(),
    "naïve-ñandú".as_bytes(),
    b"\xff\xfenot-utf8",
    b"a-rather-long-component-name-that-takes-some-room-in-a-header-0123456789",
    b"pack-0123456789abcdef0123456789abcdef01234567.idx",
    b"..dots..",
];

/// Paths the builder refuses, or changes on the way into a header.
const ODD_PATHS: [&[u8]; 10] = [
    b"",
    b"/absolute/path",
    b"../up",
    b"a/../b",
    b".",
    b"./lead/x",
    b"a//b/./c",
    b"dir/",
    b"nul\0byte",
    b"/",
];

/// A path, of any length and shape that the builder has a rule for.
fn random_path(rng: &mut Rng) -> Vec<u8> {
    if rng.below(10) == 0 {
        return rng.pick(&ODD_PATHS).to_vec();
    }
    let mut path = Vec::new();
    for index in 0..=rng.below(6) {
        if index > 0 {
            path.extend_from_slice(rng.pick(&[&b"/"[..], b"/", b"/", b"//", b"/./"]));
        }
        path.extend_from_slice(rng.pick(&WORDS));
    }
    match rng.below(12) {
        0..=2 => path.resize(96 + rng.below(9), b'q'),
        3 => {
            path.resize(97 + rng.below(4), b'x');
            path.extend_from_slice(rng.pick(&[&b"/.."[..], b"/../y", b"/..rest/of", b"/n\0l"]));
        }
        4 => {
            path.truncate(40);
            path.resize(97 + rng.below(3), b'z');
            path.extend_from_slice("한글이름/끝".as_bytes());
        }
        5 => path.push(b'/'),
        _ => {}
    }
    path
}

/// A header as the test kit sets one, with `numbers` for its owner, group and time.
fn header(kind: EntryType, mode: u32, size: usize, numbers: [u64; 3]) -> Header {
    let mut header = Header::new_gnu();
    header.set_uid(numbers[0]);
    header.set_gid(numbers[1]);
    header.set_mtime(numbers[2]);
    header.set_entry_type(kind);
    header.set_mode(mode);
    header.set_size(size.try_into().unwrap());
    header
}

/// A header of a raw block, with its checksum: one the builder would not write.
fn block(name: &[u8], kind: u8, size: usize) -> Vec<u8> {
    let mut header = vec![0_u8; 512];
    header[..name.len()].copy_from_slice(name);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[156] = kind;
    header[257..265].copy_from_slice(b"ustar  \0");
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:07o}\0").as_bytes());
    header
}

/// An entry of `data` under such a header, padded to whole blocks.
fn raw(name: &[u8], kind: u8, data: &[u8]) -> Vec<u8> {
    let mut entry = block(name, kind, data.len());
    entry.extend_from_slice(data);
    entry.resize(entry.len().next_multiple_of(512), 0);
    entry
}

/// What is below `dir`: each path with its kind, permission bits and contents. Every
/// directory is left open. The bits are the nine of the owner, the group and the others: a new
/// directory takes the set-group-ID bit of the one it is made in.
fn tree(dir: &Path) -> Vec<String> {
    let mut seen = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let full = dir.join(&relative);
        let found = fs::symlink_metadata(&full).unwrap();
        let mode = found.permissions().mode() & 0o777;
        let name = relative.display();
        if found.is_dir() {
            fs::set_permissions(&full, fs::Permissions::from_mode(0o755)).unwrap();
            seen.push(format!("{name} dir {mode:o}"));
            for entry in fs::read_dir(&full).unwrap() {
                pending.push(relative.join(entry.unwrap().file_name()));
            }
        } else if found.is_file() {
            let text = String::from_utf8_lossy(&fs::read(&full).unwrap()).into_owned();
            seen.push(format!("{name} file {mode:o} {text}"));
        } else {
            seen.push(format!("{name} other"));
        }
    }
    seen.sort();
    seen
}

#[test]
fn the_builder_writes_the_bytes_the_crate_writes() {
    let mut rng = Rng(0x5eed_0101);
    let mut sum = EMPTY;
    let mut long = 0;
    let mut refused = 0;
    for _ in 0..300 {
        let mut builder = Builder::new(Vec::new());
        for _ in 0..rng.below(8) {
            let path = random_path(&mut rng);
            let dir = rng.below(4) == 0;
            let length = if dir {
                0
            } else {
                rng.pick(&[0, 1, 511, 512, 513, 1500])
            };
            let data: Vec<u8> = (0..length).map(|_| rng.next().to_le_bytes()[3]).collect();
            let number = |rng: &mut Rng| match rng.below(6) {
                0 => (1 << 21) - 1 + rng.next() % 3,
                1 => (1 << 33) - 1 + rng.next() % 3,
                2 => rng.next(),
                _ => 0,
            };
            let numbers = [number(&mut rng), number(&mut rng), number(&mut rng)];
            let kind = if dir {
                EntryType::Directory
            } else {
                EntryType::Regular
            };
            let mode = rng.pick(&[0o644, 0o755, 0, 0o4755, 0o777_7777, u32::MAX]);
            let mut header = header(kind, mode, length, numbers);
            let path = Path::new(OsStr::from_bytes(&path));
            match builder.append_data(&mut header, path, data.as_slice()) {
                Ok(()) => sum = add(sum, header.as_bytes()),
                Err(error) => {
                    refused += 1;
                    sum = add(sum, format!("{:?} {error}", error.kind()).as_bytes());
                }
            }
        }
        let bytes = builder.into_inner().unwrap();
        assert_eq!(bytes.len() % 512, 0);
        assert!(bytes.ends_with(&[0; 1024]));
        long += usize::from(bytes.windows(13).any(|name| name == b"././@LongLink"));
        sum = add(sum, &bytes);
    }
    assert!(long > 50, "{long} archives with a long name");
    assert!(refused > 50, "{refused} refused paths");
    assert_eq!(
        sum, 0x66bc_961e_23a9_18c6,
        "the sum of the archives, and of what was refused"
    );
}

#[test]
fn an_archive_reads_back_as_it_was_written() {
    let long = "deep/".repeat(30) + "a file with a long path, 한글";
    let members: [(&str, EntryType, u32, &[u8]); 5] = [
        ("dir", EntryType::Directory, 0o755, b""),
        ("dir/file", EntryType::Regular, 0o644, b"contents"),
        ("dir/run", EntryType::Regular, 0o755, b"#!/bin/sh\n"),
        (&long, EntryType::Regular, 0o644, &[7; 2000]),
        ("empty", EntryType::Regular, 0o644, b""),
    ];
    let mut builder = Builder::new(Vec::new());
    for (path, kind, mode, data) in members {
        let mut header = header(kind, mode, data.len(), [0, 0, 0]);
        builder.append_data(&mut header, path, data).unwrap();
    }
    let bytes = builder.into_inner().unwrap();

    let mut archive = Archive::new(bytes.as_slice());
    let mut entries = archive.entries().unwrap();
    for (path, kind, mode, data) in members {
        let mut entry = entries.next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap().into_owned(), Path::new(path));
        let header = entry.header();
        assert_eq!(header.entry_type(), kind);
        assert_eq!(header.mode().unwrap(), mode);
        assert_eq!(header.uid().unwrap(), 0);
        assert_eq!(header.gid().unwrap(), 0);
        assert_eq!(header.mtime().unwrap(), 0);
        assert_eq!(header.username().unwrap(), Some(""));
        assert_eq!(header.groupname().unwrap(), Some(""));
        assert_eq!(header.size().unwrap(), u64::try_from(data.len()).unwrap());
        let mut read = Vec::new();
        entry.read_to_end(&mut read).unwrap();
        assert_eq!(read, data);
    }
    assert!(entries.next().is_none());
    // An archive gives its entries once.
    assert!(archive.entries().is_err());
}

#[test]
fn unpacking_makes_the_files_and_directories_with_their_modes() {
    let scratch = Scratch::new("unpack");
    let long = "deep/".repeat(30) + "long";
    let mut builder = Builder::new(Vec::new());
    let members: [(&str, EntryType, u32, &[u8]); 6] = [
        ("closed", EntryType::Directory, 0o500, b""),
        ("closed/inside", EntryType::Regular, 0o600, b"in"),
        ("made/by/its/file", EntryType::Regular, 0o644, b"hello"),
        ("made/run", EntryType::Regular, 0o755, b"run"),
        (&long, EntryType::Regular, 0o444, b"far"),
        ("taken", EntryType::Regular, 0o644, b"new"),
    ];
    for (path, kind, mode, data) in members {
        let mut header = header(kind, mode, data.len(), [0, 0, 1_000_000_000]);
        builder.append_data(&mut header, path, data).unwrap();
    }
    let bytes = builder.into_inner().unwrap();

    let dst = scratch.0.join("dst");
    fs::create_dir(&dst).unwrap();
    fs::write(dst.join("taken"), b"old, and longer").unwrap();
    let mut archive = Archive::new(bytes.as_slice());
    archive.set_preserve_mtime(false);
    archive.unpack(&dst).unwrap();
    let now = fs::metadata(dst.join("taken")).unwrap().mtime();
    assert!(now > 1_700_000_000, "{now}");
    let deep: Vec<String> = (1..=30)
        .map(|depth| format!("{} dir 755", "deep/".repeat(depth)))
        .collect();
    let mut expected = vec![
        " dir 755".to_owned(),
        "closed dir 500".to_owned(),
        "closed/inside file 600 in".to_owned(),
        format!("{long} file 444 far"),
        "made dir 755".to_owned(),
        "made/by dir 755".to_owned(),
        "made/by/its dir 755".to_owned(),
        "made/by/its/file file 644 hello".to_owned(),
        "made/run file 755 run".to_owned(),
        "taken file 644 new".to_owned(),
    ];
    expected.extend(deep.iter().map(|line| line.replacen("/ dir", " dir", 1)));
    expected.sort();
    assert_eq!(tree(&dst), expected);

    // Unless told otherwise, a file gets its entry's time, and 1 for 0; a missing destination
    // is made.
    let timed = scratch.0.join("timed/below");
    let mut zero = header(EntryType::Regular, 0o644, 0, [0, 0, 0]);
    let mut builder = Builder::new(bytes[..bytes.len() - 1024].to_vec());
    builder.append_data(&mut zero, "zero", io::empty()).unwrap();
    Archive::new(builder.into_inner().unwrap().as_slice())
        .unpack(&timed)
        .unwrap();
    assert_eq!(
        fs::metadata(timed.join("made/run")).unwrap().mtime(),
        1_000_000_000
    );
    assert_eq!(fs::metadata(timed.join("zero")).unwrap().mtime(), 1);
    // Reading the tree opens its closed directory, so that the scratch directory can go.
    assert!(tree(&timed).contains(&"closed dir 500".to_owned()));
}

#[test]
fn unpacking_stays_below_the_destination() {
    let scratch = Scratch::new("inside");
    let dst = scratch.0.join("dst");
    let outside = scratch.0.join("outside");
    fs::create_dir(&dst).unwrap();
    fs::create_dir(&outside).unwrap();
    let bytes = [
        raw(b"../escape", b'0', b"no"),
        raw(b"a/../../escape", b'0', b"no"),
        raw(b"/rooted/file", b'0', b"yes"),
        raw(b"./dot//slashes", b'0', b"yes"),
        raw(b"named-dir/", b'0', b""),
        raw(b"././@LongLink", b'L', b"long/name\0"),
        raw(b"short", b'0', b"yes"),
    ]
    .concat();
    let mut archive = Archive::new(bytes.as_slice());
    archive.set_preserve_mtime(false);
    archive.unpack(&dst).unwrap();
    assert_eq!(
        tree(&scratch.0),
        [
            " dir 755",
            "dst dir 755",
            "dst/dot dir 755",
            "dst/dot/slashes file 644 yes",
            "dst/long dir 755",
            "dst/long/name file 644 yes",
            "dst/named-dir dir 644",
            "dst/rooted dir 755",
            "dst/rooted/file file 644 yes",
            "outside dir 755",
        ]
    );

    // A link that is already there does not lead an entry out.
    std::os::unix::fs::symlink(&outside, dst.join("out")).unwrap();
    let refusals: [(&[u8], &str); 2] = [
        (
            b"out/file",
            "trying to unpack outside of destination path: DST",
        ),
        (b"out/dir/file", "failed to create `DST/out/dir`"),
    ];
    for (name, said) in refusals {
        let bytes = raw(name, b'0', b"no");
        let error = Archive::new(bytes.as_slice()).unpack(&dst).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(
            error.to_string().replace(dst.to_str().unwrap(), "DST"),
            said
        );
    }
    assert_eq!(tree(&outside), [" dir 755"]);
}

#[test]
fn a_damaged_archive_is_refused() {
    let scratch = Scratch::new("damaged");
    let whole = [
        raw(b"first", b'0', &[b'x'; 700]),
        raw(b"second", b'0', b"y"),
    ]
    .concat();
    // What reading the entries of `bytes` says: a path, or an error's kind and text.
    let listed = |bytes: &[u8]| -> Vec<String> {
        let mut archive = Archive::new(bytes);
        let entries = archive.entries().unwrap();
        entries
            .map(|entry| match entry {
                Ok(entry) => entry.path().unwrap().display().to_string(),
                Err(error) => format!("{:?}: {error}", error.kind()),
            })
            .collect()
    };
    assert_eq!(listed(&whole), ["first", "second"]);
    assert_eq!(listed(&whole[..1536]), ["first"]);
    assert_eq!(
        listed(&[whole.as_slice(), &[0; 512], &whole].concat()),
        ["first", "second"]
    );
    assert_eq!(
        listed(&whole[..300]),
        ["Other: failed to read entire block"]
    );
    assert_eq!(
        listed(&whole[..1000]),
        ["first", "Other: unexpected EOF during skip"]
    );
    assert_eq!(
        listed(&whole[..1700]),
        ["first", "Other: failed to read entire block"]
    );
    let mut flipped = whole.clone();
    flipped[1536] ^= 1;
    assert_eq!(
        listed(&flipped),
        ["first", "Other: archive header checksum mismatch"]
    );
    let dangling = raw(b"././@LongLink", b'L', b"name\0");
    assert_eq!(
        listed(&dangling),
        ["Other: members found describing a future member but no future member found"]
    );
    let twice = [dangling.as_slice(), &dangling, &whole].concat();
    assert_eq!(
        listed(&twice),
        ["Other: two long name entries describing the same member"]
    );

    // Unpacking says which step failed, and keeps the kind of what failed there.
    let unpacked = |bytes: &[u8], name: &str| {
        let dst = scratch.0.join(name);
        let error = Archive::new(bytes).unpack(&dst).unwrap_err();
        let text = error.to_string().replace(dst.to_str().unwrap(), "DST");
        (error.kind(), text, tree(&dst))
    };
    assert_eq!(
        unpacked(&whole[..1000], "short"),
        (
            io::ErrorKind::Other,
            "failed to unpack `DST/first`".to_owned(),
            vec![
                " dir 755".to_owned(),
                format!("first file 644 {}", "x".repeat(488))
            ]
        )
    );
    assert_eq!(
        unpacked(&flipped, "flipped"),
        (
            io::ErrorKind::Other,
            "failed to iterate over archive".to_owned(),
            vec![
                " dir 755".to_owned(),
                format!("first file 644 {}", "x".repeat(700))
            ]
        )
    );
}

#[test]
fn the_git_fixtures_unpack_and_are_written_again() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("git-fixtures");
    let mut archives: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension() == Some(OsStr::new("tar")))
        .collect();
    archives.sort();
    assert!(archives.len() >= 20, "{archives:?}");
    let scratch = Scratch::new("fixtures");
    for (index, archive) in archives.iter().enumerate() {
        let bytes = fs::read(archive).unwrap();
        let dst = scratch.0.join(index.to_string());
        let mut reader = Archive::new(bytes.as_slice());
        reader.set_preserve_mtime(false);
        reader.unpack(&dst).unwrap();
        assert!(dst.join("repo.git/HEAD").is_file(), "{}", archive.display());
        // As the test kit writes an archive: every path below the directory, sorted.
        let mut paths = Vec::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            for entry in fs::read_dir(dst.join(&relative)).unwrap() {
                let path = relative.join(entry.unwrap().file_name());
                if dst.join(&path).is_dir() {
                    pending.push(path.clone());
                }
                paths.push(path);
            }
        }
        paths.sort();
        let mut builder = Builder::new(Vec::new());
        for path in &paths {
            let found = fs::metadata(dst.join(path)).unwrap();
            if found.is_dir() {
                let mut header = header(EntryType::Directory, 0o755, 0, [0, 0, 0]);
                builder.append_data(&mut header, path, io::empty()).unwrap();
            } else {
                let data = fs::read(dst.join(path)).unwrap();
                let mode = if found.permissions().mode() & 0o100 == 0 {
                    0o644
                } else {
                    0o755
                };
                let mut header = header(EntryType::Regular, mode, data.len(), [0, 0, 0]);
                builder
                    .append_data(&mut header, path, data.as_slice())
                    .unwrap();
            }
        }
        let written = builder.into_inner().unwrap();
        assert!(
            written == bytes,
            "{} is written differently",
            archive.display()
        );

        // The entries are in the order they were written in, with the metadata set there.
        let mut reader = Archive::new(bytes.as_slice());
        let mut listed = Vec::new();
        for entry in reader.entries().unwrap() {
            let entry = entry.unwrap();
            let header = entry.header();
            assert_eq!(header.mtime().unwrap(), 0);
            assert_eq!(header.uid().unwrap(), 0);
            assert_eq!(header.gid().unwrap(), 0);
            assert_eq!(header.username().unwrap(), Some(""));
            assert_eq!(header.groupname().unwrap(), Some(""));
            let mode = header.mode().unwrap();
            assert!(mode == 0o644 || mode == 0o755, "{mode:o}");
            listed.push(entry.path().unwrap().into_owned());
        }
        assert_eq!(listed, paths, "{}", archive.display());
    }
}
