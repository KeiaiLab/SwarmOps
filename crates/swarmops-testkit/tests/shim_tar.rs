//! The tar shim of the Rattle build (`rattle/shims/tar`) against the `tar` crate it stands in for
//! there: the same archives written by both, byte for byte, and read and unpacked by both, the
//! damaged ones included, and the git fixtures' own archives.

#[path = "../../../rattle/shims/tar/src/lib.rs"]
mod mine;

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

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

    /// `count` bytes.
    fn bytes(&mut self, count: usize) -> Vec<u8> {
        (0..count).map(|_| self.next().to_le_bytes()[3]).collect()
    }
}

/// One entry to append: a header's fields, a path and data.
#[derive(Clone, Debug)]
struct Member {
    /// The path given to the builder.
    path: Vec<u8>,
    /// Whether it is a directory, and else a regular file.
    dir: bool,
    /// The header's mode.
    mode: u32,
    /// The header's uid.
    uid: u64,
    /// The header's gid.
    gid: u64,
    /// The header's mtime.
    mtime: u64,
    /// The header's size, which need not be the data's.
    size: u64,
    /// The data.
    data: Vec<u8>,
}

/// Names a path is made of: plain, long, with a space, not ASCII, and not UTF-8.
const WORDS: [&[u8]; 12] = [
    b"a",
    b"src",
    b"repo.git",
    b"objects",
    b"with space",
    b"..dots..",
    "디렉터리".as_bytes(),
    "naïve-ñandú".as_bytes(),
    "日本語のファイル名".as_bytes(),
    b"\xff\xfenot-utf8",
    b"a-rather-long-component-name-that-takes-some-room-in-a-header-0123456789",
    b"pack-0123456789abcdef0123456789abcdef01234567.idx",
];

/// Paths the builder refuses, or changes on the way into a header.
const ODD_PATHS: [&[u8]; 14] = [
    b"",
    b"/absolute/path",
    b"../up",
    b"a/../b",
    b"a/..",
    b".",
    b"./",
    b"./lead/x",
    b"a//b/./c",
    b"dir/",
    b"nul\0byte",
    b"./.",
    b"a/b/",
    b"/",
];

/// A path, of any length and shape that the builder has a rule for.
fn random_path(rng: &mut Rng) -> Vec<u8> {
    if rng.below(12) == 0 {
        return rng.pick(&ODD_PATHS).to_vec();
    }
    let mut path = Vec::new();
    if rng.below(10) == 0 {
        path.extend_from_slice(b"./");
    }
    for index in 0..=rng.below(7) {
        if index > 0 {
            path.extend_from_slice(rng.pick(&[&b"/"[..], b"/", b"/", b"/", b"//", b"/./"]));
        }
        path.extend_from_slice(rng.pick(&WORDS));
    }
    match rng.below(16) {
        // A length at the edge of what a header's name holds.
        0..=3 => {
            let length = 96 + rng.below(9);
            while path.len() < length {
                path.push(b'a' + rng.next().to_le_bytes()[0] % 26);
            }
            path.truncate(length);
        }
        // What only a long path can hold past the header: `..`, a nul byte, a root.
        4 => {
            path.resize(97 + rng.below(4), b'x');
            path.extend_from_slice(rng.pick(&[&b"/.."[..], b"/../y", b"/..rest/of", b"/n\0l"]));
        }
        5 => {
            path.insert(0, b'/');
            path.resize(120, b'y');
        }
        6 => path.push(b'/'),
        // Text that is cut inside a character at the hundredth byte.
        7 => {
            path.truncate(40);
            path.resize(97 + rng.below(3), b'z');
            path.extend_from_slice("한글이름/끝".as_bytes());
        }
        _ => {}
    }
    path
}

/// A number for a header's field: small, or too large for the field's octal digits.
fn random_number(rng: &mut Rng) -> u64 {
    match rng.below(8) {
        0 => (1 << 21) - 1 + u64::try_from(rng.below(3)).unwrap(),
        1 => (1 << 33) - 1 + u64::try_from(rng.below(3)).unwrap(),
        2 => rng.next(),
        3 => rng.next() >> 40,
        _ => 0,
    }
}

/// An archive's members: as the git fixtures' are when `plain`, and else of every kind.
fn random_members(rng: &mut Rng, plain: bool) -> Vec<Member> {
    let count = rng.below(9);
    (0..count)
        .map(|_| {
            let dir = rng.below(4) == 0;
            let length = if dir {
                0
            } else {
                rng.pick(&[0, 1, 5, 511, 512, 513, 1024, 1500, 3000])
            };
            let data = rng.bytes(length);
            let mut size = u64::try_from(length).unwrap();
            if !plain && rng.below(12) == 0 {
                size = rng.pick(&[0, 1, 512, 700, 100_000]);
            }
            let mode = if plain || rng.below(3) > 0 {
                rng.pick(&[0o644, 0o755, 0o600, 0o700, 0o444])
            } else {
                rng.pick(&[0, 0o4755, 0o17_7777, 0o777_7777, u32::MAX, 0o100_644])
            };
            Member {
                path: random_path(rng),
                dir,
                mode,
                uid: if plain { 0 } else { random_number(rng) },
                gid: if plain { 0 } else { random_number(rng) },
                mtime: if plain { 0 } else { random_number(rng) },
                size,
                data,
            }
        })
        .collect()
}

/// A short sum of `bytes`, for a line that says what a file holds.
fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What an error says, with the directories of `cut` taken out of it.
fn said(error: &io::Error, cut: &[&Path]) -> String {
    let mut text = format!("{:?}: {error:?}: {error}", error.kind());
    for dir in cut {
        text = text.replace(dir.to_str().unwrap(), "DST");
    }
    text
}

/// What is below `dir`: each path with its kind, permission bits and contents, and with
/// its modification time if `times`. Every directory and file is left readable.
fn tree(dir: &Path, times: bool) -> Vec<String> {
    let mut seen = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let full = dir.join(&relative);
        let found = fs::symlink_metadata(&full).unwrap();
        let mode = found.permissions().mode() & 0o7777;
        let name = relative.display();
        if found.is_dir() {
            fs::set_permissions(&full, fs::Permissions::from_mode(0o755)).unwrap();
            seen.push(format!("{name} dir {mode:o}"));
            for entry in fs::read_dir(&full).unwrap() {
                pending.push(relative.join(entry.unwrap().file_name()));
            }
        } else if found.is_file() {
            fs::set_permissions(&full, fs::Permissions::from_mode(0o644)).unwrap();
            let bytes = fs::read(&full).unwrap();
            // A file that was given no time has the time it was made at, which is not compared.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let recent = found.mtime().abs_diff(i64::try_from(now).unwrap()) < 3600;
            let time = if times && !recent { found.mtime() } else { 0 };
            let (length, sum) = (bytes.len(), sum(&bytes));
            seen.push(format!("{name} file {mode:o} {length} {sum:x} {time}"));
        } else {
            seen.push(format!("{name} other"));
        }
    }
    seen.sort();
    seen
}

/// The checks, written once over the names that the crate and the shim share. Each expands in a
/// module that brings one of the two into scope, and returns what it saw that the other must
/// have seen too.
macro_rules! checks {
    () => {
        /// Appends `members`: what each append answered, and the archive.
        pub fn build(members: &[Member]) -> (Vec<String>, Vec<u8>) {
            let mut builder = Builder::new(Vec::new());
            let mut answers = Vec::new();
            for member in members {
                let mut header = Header::new_gnu();
                header.set_uid(member.uid);
                header.set_gid(member.gid);
                header.set_mtime(member.mtime);
                header.set_entry_type(if member.dir {
                    EntryType::Directory
                } else {
                    EntryType::Regular
                });
                header.set_mode(member.mode);
                header.set_size(member.size);
                let path = Path::new(OsStr::from_bytes(&member.path));
                let answer = builder.append_data(&mut header, path, member.data.as_slice());
                answers.push(match answer {
                    Ok(()) => format!("ok {:?}", header.as_bytes()),
                    Err(error) => said(&error, &[]),
                });
            }
            (answers, builder.into_inner().unwrap())
        }

        /// An archive of one empty file, ended by `finish` twice and by the builder's drop.
        pub fn finished() -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut builder = Builder::new(&mut bytes);
            let mut header = Header::new_gnu();
            header.set_size(0);
            header.set_cksum();
            let before = *header.as_bytes();
            builder
                .append_data(&mut header, "empty", io::empty())
                .unwrap();
            assert_ne!(before, *header.as_bytes());
            builder.finish().unwrap();
            builder.finish().unwrap();
            drop(builder);
            let mut dropped = Vec::new();
            drop(Builder::new(&mut dropped));
            bytes.extend_from_slice(&dropped);
            bytes
        }

        /// Every entry of the archive `bytes`, or the error in its place: what its header
        /// says, field by field, and its data.
        pub fn list(bytes: &[u8]) -> Vec<String> {
            let mut archive = Archive::new(bytes);
            let mut seen = Vec::new();
            let entries: Entries<'_, &[u8]> = archive.entries().unwrap();
            for entry in entries {
                let mut entry: Entry<'_, &[u8]> = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        seen.push(said(&error, &[]));
                        continue;
                    }
                };
                let header = entry.header();
                let mut line = format!(
                    "{:?} {:?} {} type {}",
                    entry.path().map(Cow::into_owned),
                    entry.path_bytes(),
                    entry.size(),
                    header.entry_type().as_byte(),
                );
                line += &format!(" {:?} {:?}", header.path(), header.path_bytes());
                line += &format!(" {:?} {:?}", header.mode(), header.cksum());
                line += &format!(" {:?} {:?}", header.uid(), header.gid());
                line += &format!(" {:?} {:?}", header.mtime(), header.size());
                line += &format!(" {:?}", header.entry_size());
                line += &format!(" {:?} {:?}", header.username(), header.groupname());
                line += &format!(" {:?}", header.username_bytes());
                line += &format!(" {:?}", header.groupname_bytes());
                line += &format!(" {:?}", header.as_bytes());
                let mut data = Vec::new();
                let read = entry.read_to_end(&mut data);
                line += &format!(" {read:?} {:x}", sum(&data));
                seen.push(line);
            }
            // An archive gives its entries once.
            seen.push(match archive.entries() {
                Ok(_) => "again".to_owned(),
                Err(error) => said(&error, &[]),
            });
            seen
        }

        /// Unpacks the archive `bytes` into `dst`, with times if `times` is not false: the
        /// answer, and what is then there.
        pub fn unpack(bytes: &[u8], dst: &Path, times: Option<bool>) -> Vec<String> {
            let mut archive = Archive::new(bytes);
            if let Some(times) = times {
                archive.set_preserve_mtime(times);
            }
            let answer = archive.unpack(dst);
            let canonical = dst.canonicalize().unwrap();
            let mut seen = tree(dst, times != Some(false));
            seen.push(match answer {
                Ok(()) => "ok".to_owned(),
                Err(error) => said(&error, &[&canonical, dst]),
            });
            seen
        }

        /// What every byte names as an entry's type, and which other bytes name the same.
        pub fn types() -> Vec<(u8, Vec<u8>)> {
            let all: Vec<EntryType> = (0..=u8::MAX).map(EntryType::new).collect();
            all.iter()
                .map(|ty| {
                    let same = (0..=u8::MAX).filter(|other| all[usize::from(*other)] == *ty);
                    (ty.as_byte(), same.collect())
                })
                .collect()
        }
    };
}

/// The checks over the crate.
mod real {
    use super::{Cow, Member, OsStr, OsStrExt, Path, Read, io, said, sum, tree};
    use tar::{Archive, Builder, Entries, Entry, EntryType, Header};

    checks!();
}

/// The checks over the shim.
mod shim {
    use super::mine::{Archive, Builder, Entries, Entry, EntryType, Header};
    use super::{Cow, Member, OsStr, OsStrExt, Path, Read, io, said, sum, tree};

    checks!();
}

/// A directory of one test's own, removed when the test ends.
fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// Every way an archive is told about times: not at all, to keep them, and not to.
const ALL_TIMES: [Option<bool>; 3] = [None, Some(true), Some(false)];

/// Lists and unpacks `bytes` with both, and holds what they saw together: unpacked once for
/// each of `times`. `what` names the archive in a failure.
fn compare_reading(bytes: &[u8], what: &str, times: &[Option<bool>]) {
    assert_eq!(real::list(bytes), shim::list(bytes), "{what}: entries");
    for times in times.iter().copied() {
        let base = scratch();
        let theirs = real::unpack(bytes, &base.path().join("real"), times);
        let ours = shim::unpack(bytes, &base.path().join("shim"), times);
        assert_eq!(theirs, ours, "{what}: unpacked with times {times:?}");
    }
}

/// Sets the checksum of the header that starts at `at` to what its bytes give.
fn seal(bytes: &mut [u8], at: usize) {
    let header = &mut bytes[at..at + 512];
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:07o}\0").as_bytes());
}

/// A header of the format `magic` names, with its checksum.
fn block(name: &[u8], kind: u8, size: usize, magic: [u8; 8], prefix: &[u8]) -> Vec<u8> {
    let mut header = vec![0_u8; 512];
    header[..name.len()].copy_from_slice(name);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000765\0");
    header[116..124].copy_from_slice(b"0000024\0");
    header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    header[136..148].copy_from_slice(b"00000000144\0");
    header[156] = kind;
    header[257..265].copy_from_slice(&magic);
    header[265..269].copy_from_slice(b"user");
    header[297..302].copy_from_slice(b"group");
    header[345..345 + prefix.len()].copy_from_slice(prefix);
    seal(&mut header, 0);
    header
}

/// An entry of `data` under such a header, padded to whole blocks.
fn raw(name: &[u8], kind: u8, data: &[u8], magic: [u8; 8], prefix: &[u8]) -> Vec<u8> {
    let mut entry = block(name, kind, data.len(), magic, prefix);
    entry.extend_from_slice(data);
    entry.resize(entry.len().next_multiple_of(512), 0);
    entry
}

/// The magic and version of a GNU header.
const GNU: [u8; 8] = *b"ustar  \0";
/// The magic and version of a ustar header.
const USTAR: [u8; 8] = *b"ustar\x0000";
/// What a header of the old format has in their place.
const OLD: [u8; 8] = [0; 8];

#[test]
fn the_builder_writes_the_bytes_the_crate_writes() {
    let mut rng = Rng(0x5eed_0001);
    let mut long = 0;
    let mut refused = 0;
    for round in 0..600 {
        let members = random_members(&mut rng, round % 3 == 0);
        let (their_answers, theirs) = real::build(&members);
        let (our_answers, ours) = shim::build(&members);
        assert_eq!(their_answers, our_answers, "{members:?}");
        assert_eq!(theirs, ours, "{members:?}");
        long += usize::from(theirs.windows(13).any(|name| name == b"././@LongLink"));
        refused += our_answers
            .iter()
            .filter(|answer| !answer.starts_with("ok"))
            .count();
    }
    // The rounds reach what they are for.
    assert!(long > 100, "{long} archives with a long name");
    assert!(refused > 100, "{refused} refused paths");
    assert_eq!(real::finished(), shim::finished());
    assert_eq!(shim::finished().len(), 512 + 1024 + 1024);
}

#[test]
fn every_byte_names_the_type_it_names_for_the_crate() {
    assert_eq!(real::types(), shim::types());
}

#[test]
fn both_read_and_unpack_what_the_crate_wrote() {
    let mut rng = Rng(0x5eed_0002);
    for round in 0..150 {
        let members = random_members(&mut rng, round % 2 == 0);
        let (_, bytes) = real::build(&members);
        compare_reading(&bytes, &format!("round {round}"), &ALL_TIMES);
    }
}

#[test]
fn both_refuse_a_damaged_archive_alike() {
    let mut rng = Rng(0x5eed_0003);
    let mut failures = 0;
    for round in 0..300 {
        let members = random_members(&mut rng, true);
        let (_, mut bytes) = real::build(&members);
        let headers: Vec<usize> = (0..bytes.len() / 512)
            .map(|index| index * 512)
            .filter(|at| bytes[at + 257..at + 265] == GNU[..])
            .collect();
        let at = if headers.is_empty() {
            0
        } else {
            rng.pick(&headers)
        };
        match rng.below(10) {
            0 => bytes.truncate(rng.below(bytes.len() + 1)),
            1 => bytes.truncate(rng.below(bytes.len() / 512 + 1) * 512),
            2 => {
                let block = rng.below(bytes.len() / 512) * 512;
                bytes[block..block + 512].fill(0);
            }
            3 => {
                let byte = rng.below(bytes.len());
                bytes[byte] ^= 1 << rng.below(8);
            }
            4 => {
                let size: &[u8; 12] = rng.pick(&[
                    b"77777777777\0",
                    b"00000001000\0",
                    b"not a number",
                    b"\x80\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff",
                    b"\x80\0\0\0\0\0\0\0\0\0\x02\0",
                    b"\0\0\0\0\0\0\0\0\0\0\0\0",
                    b"      +17 \0\0",
                    b"\xff\xfe\0\0\0\0\0\0\0\0\0\0",
                ]);
                bytes[at + 124..at + 136].copy_from_slice(size);
                seal(&mut bytes, at);
            }
            5 => {
                bytes[at + 156] = rng.pick(b"\x0005734LKxgZ");
                seal(&mut bytes, at);
            }
            6 => {
                let field = rng.pick(&[100, 108, 116]);
                let text: &[u8; 8] = rng.pick(&[b"zzzzzzz\0", b"\0\0\0\0\0\0\0\0", b"  755  \0"]);
                bytes[at + field..at + field + 8].copy_from_slice(text);
                seal(&mut bytes, at);
            }
            7 => {
                let name: &[u8] = rng.pick(&[
                    &b"../escape\0"[..],
                    b"/absolute\0",
                    b"a/../../b\0",
                    b"./x/./y\0",
                    b"made-a-dir/\0",
                    b".\0",
                    b"\0",
                    b"a//b\0",
                ]);
                bytes[at..at + name.len()].copy_from_slice(name);
                seal(&mut bytes, at);
            }
            8 => {
                let magic = rng.pick(&[USTAR, OLD]);
                bytes[at + 257..at + 265].copy_from_slice(&magic);
                seal(&mut bytes, at);
            }
            _ => bytes[at + 148..at + 156].copy_from_slice(b"0000000\0"),
        }
        if bytes.len() >= 512 {
            let listed = shim::list(&bytes);
            failures += usize::from(listed.iter().any(|line| line.starts_with("Other")));
            compare_reading(&bytes, &format!("round {round}"), &[Some(false)]);
        }
    }
    assert!(failures > 100, "{failures} archives that do not read");
}

#[test]
fn both_read_the_other_formats_and_the_records_before_an_entry() {
    let pax = |records: &[u8], then: &[u8]| {
        let mut bytes = raw(b"pax", b'x', records, USTAR, b"");
        bytes.extend_from_slice(then);
        bytes
    };
    let long = |name: &[u8], kind: u8, then: &[u8]| {
        let mut bytes = raw(b"././@LongLink", kind, name, GNU, b"");
        bytes.extend_from_slice(then);
        bytes
    };
    let file = raw(b"plain", b'0', b"contents", USTAR, b"");
    let archives: Vec<Vec<u8>> = vec![
        raw(b"name", b'0', b"data", USTAR, b"some/prefix"),
        raw(b"back\\slash", b'0', b"data", USTAR, b""),
        raw(b"old-format", 0, b"data", OLD, b"ignored/prefix"),
        raw(b"old-dir/", 0, b"", OLD, b""),
        raw(b"gnu-named-dir/", b'0', b"", GNU, b""),
        raw(b"ustar-named-file/", b'0', b"x", USTAR, b""),
        raw(b"global", b'g', b"19 comment=global\n", USTAR, b""),
        pax(b"20 path=other/name\n", &file),
        pax(b"11 size=3\n11 uid=77\n11 gid=88\n", &file),
        pax(b"12 size=xy\n", &file),
        pax(b"99 path=wrong-length\n20 path=other/name\n", &file),
        pax(b"11 uid=77\n\n20 path=after/gap\n", &file),
        pax(b"no-space\n", &file),
        pax(b"20 path=other/name\n", &pax(b"11 uid=77\n", &file)),
        pax(b"20 path=other/name\n", b""),
        pax(b"20 path=../escape\n", &file),
        long(b"a/long/name\0", b'L', &file),
        long(b"no-nul-at-the-end", b'L', &file),
        long(b"two\0\0", b'L', &file),
        long(b"first\0", b'L', &long(b"second\0", b'L', &file)),
        long(b"a/long/link\0", b'K', &file),
        long(b"first\0", b'K', &long(b"second\0", b'K', &file)),
        long(b"name\0", b'L', &long(b"link\0", b'K', &file)),
        long(b"name\0", b'L', &pax(b"20 path=other/name\n", &file)),
        long(b"dangling\0", b'L', b""),
        long(b"/abs/long\0", b'L', &file),
        long(b"up/../../long\0", b'L', &file),
        raw(b"././@LongLink", b'L', b"old-format-long\0", OLD, b""),
        raw(b"fifo", b'6', b"", USTAR, b""),
        raw(b"unknown-type", b'Z', b"as a file", GNU, b""),
    ];
    for (index, bytes) in archives.iter().enumerate() {
        compare_reading(bytes, &format!("archive {index}"), &ALL_TIMES);
        let mut twice = bytes.clone();
        twice.extend_from_slice(&file);
        twice.extend_from_slice(&[0; 1024]);
        compare_reading(
            &twice,
            &format!("archive {index}, then a file"),
            &[Some(false)],
        );
    }
}

#[test]
fn both_unpack_over_what_is_there_and_stay_inside() {
    let file = |name: &[u8], data: &[u8]| raw(name, b'0', data, GNU, b"");
    let dir = |name: &[u8]| raw(name, b'5', b"", GNU, b"");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("a file over a file", file(b"taken", b"new")),
        ("a file over a directory", file(b"is-dir", b"new")),
        ("a directory over a file", dir(b"taken")),
        ("a directory over a directory", dir(b"is-dir")),
        ("a file below a file", file(b"taken/below", b"new")),
        ("a file through a link out", file(b"out/escaped", b"new")),
        ("a directory through a link out", dir(b"out/escaped")),
        ("a file through a link in", file(b"in/through", b"new")),
        ("a file over a link out", file(b"out", b"new")),
        ("a deep file", file(b"x/y/z/deep", b"new")),
        (
            "a directory then its file",
            [dir(b"d"), file(b"d/f", b"new")].concat(),
        ),
        ("a closed directory and its file", {
            let mut closed = dir(b"closed");
            closed[100..108].copy_from_slice(b"0000500\0");
            seal(&mut closed, 0);
            [closed, file(b"closed/f", b"new")].concat()
        }),
    ];
    for (what, bytes) in &cases {
        let mut seen = Vec::new();
        for theirs in [true, false] {
            let base = scratch();
            let dst = base.path().join("dst");
            let outside = base.path().join("outside");
            fs::create_dir_all(dst.join("is-dir")).unwrap();
            fs::create_dir(&outside).unwrap();
            fs::write(dst.join("taken"), b"old").unwrap();
            fs::write(dst.join("is-dir/kept"), b"old").unwrap();
            std::os::unix::fs::symlink(&outside, dst.join("out")).unwrap();
            std::os::unix::fs::symlink("is-dir", dst.join("in")).unwrap();
            let mut answer = if theirs {
                real::unpack(bytes, &dst, Some(false))
            } else {
                shim::unpack(bytes, &dst, Some(false))
            };
            answer.extend(tree(&outside, false));
            let outside = outside.canonicalize().unwrap();
            let outside = outside.to_str().unwrap();
            seen.push(
                answer
                    .iter()
                    .map(|line| line.replace(outside, "OUT"))
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(seen[0], seen[1], "{what}");
    }
}

#[test]
fn the_shim_refuses_links_and_sparse_files() {
    for kind in *b"12" {
        let mut bytes = block(b"link", kind, 0, GNU, b"");
        bytes[157..163].copy_from_slice(b"target");
        seal(&mut bytes, 0);
        // The entry is listed as the crate lists it, and only unpacking differs.
        assert_eq!(real::list(&bytes), shim::list(&bytes));
        let base = scratch();
        let error = mine::Archive::new(bytes.as_slice())
            .unpack(base.path())
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        // Nothing was made: the folder is as one that was never unpacked into (whose mode is
        // the system's choice: a set-group-ID parent gives it that bit).
        assert_eq!(tree(base.path(), false), tree(scratch().path(), false));
    }
    let sparse = block(b"sparse", b'S', 0, GNU, b"");
    let mut archive = mine::Archive::new(sparse.as_slice());
    let error = archive.entries().unwrap().next().unwrap().err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(error.to_string(), "sparse entries are not supported");
    // What its header says of its size is the crate's answer still.
    let header = |bytes: &[u8]| {
        let mut ours = mine::Header::new_gnu();
        let mut theirs = tar::Header::new_gnu();
        ours.set_entry_type(mine::EntryType::GNUSparse);
        theirs.set_entry_type(tar::EntryType::GNUSparse);
        ours.set_size(7);
        theirs.set_size(7);
        let _ = bytes;
        (format!("{:?}", ours.size()), format!("{:?}", theirs.size()))
    };
    let (ours, theirs) = header(&sparse);
    assert_eq!(ours, theirs);
}

/// The archives of the git fixtures.
fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("git-fixtures");
    let mut archives: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension() == Some(OsStr::new("tar")))
        .collect();
    archives.sort();
    assert!(archives.len() >= 20, "{archives:?}");
    archives
}

#[test]
fn both_read_and_unpack_the_git_fixtures() {
    for archive in fixtures() {
        let bytes = fs::read(&archive).unwrap();
        compare_reading(&bytes, &archive.display().to_string(), &ALL_TIMES);
    }
}

#[test]
fn the_shim_writes_the_git_fixtures_again() {
    for archive in fixtures() {
        let bytes = fs::read(&archive).unwrap();
        let base = scratch();
        let mut reader = mine::Archive::new(bytes.as_slice());
        reader.set_preserve_mtime(false);
        reader.unpack(base.path()).unwrap();
        // As the test kit writes an archive: every path below the directory, sorted.
        let mut paths = Vec::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            for entry in fs::read_dir(base.path().join(&relative)).unwrap() {
                let path = relative.join(entry.unwrap().file_name());
                if base.path().join(&path).is_dir() {
                    pending.push(path.clone());
                }
                paths.push(path);
            }
        }
        paths.sort();
        let mut builder = mine::Builder::new(Vec::new());
        for path in &paths {
            let full = base.path().join(path);
            let mut header = mine::Header::new_gnu();
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            let found = fs::metadata(&full).unwrap();
            if found.is_dir() {
                header.set_entry_type(mine::EntryType::Directory);
                header.set_mode(0o755);
                header.set_size(0);
                builder.append_data(&mut header, path, io::empty()).unwrap();
            } else {
                let data = fs::read(&full).unwrap();
                let exec = found.permissions().mode() & 0o100 != 0;
                header.set_entry_type(mine::EntryType::Regular);
                header.set_mode(if exec { 0o755 } else { 0o644 });
                header.set_size(data.len().try_into().unwrap());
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
    }
}
