//! What SwarmOps relies on of each `rustix` call it makes, seen from outside the call: the
//! files, modes and links it leaves, read back with `std::fs`, and the error number of each
//! refusal. The file names `rustix` alone, so it is a test crate of the Rattle build, where
//! that name is the shim, and of Cargo, where it is the crate itself: both have to pass it.
#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};

/// How a directory is opened to name files in it.
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// How a new file is made.
const NEW_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// How a file is opened to be read, never through a link.
const READ_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// A directory of one test's own, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    /// A new, empty directory for the test `name`.
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("rustix-behaviour-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    /// The path of `name` in the directory.
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The directory, open.
    fn open(&self) -> OwnedFd {
        rustix::fs::open(self.0.as_path(), DIR_FLAGS, Mode::empty()).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The permission bits of `path`, a link not followed.
fn permissions(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn open_gives_a_directory_and_refuses_a_missing_one() {
    let scratch = Scratch::new("open");
    fs::write(scratch.path("file"), b"x").unwrap();

    let dir = scratch.open();
    assert!(dir.as_raw_fd() > 2);
    assert!(fs::File::from(dir).metadata().unwrap().is_dir());

    let missing = scratch.path("missing");
    assert_eq!(
        rustix::fs::open(missing.as_path(), DIR_FLAGS, Mode::empty()).unwrap_err(),
        Errno::NOENT
    );
    let file = scratch.path("file");
    assert_eq!(
        rustix::fs::open(file.as_path(), DIR_FLAGS, Mode::empty()).unwrap_err(),
        Errno::NOTDIR
    );
}

#[test]
fn openat_makes_a_new_file_once() {
    let scratch = Scratch::new("openat-new");
    let dir = scratch.open();

    let fd = rustix::fs::openat(&dir, "new", NEW_FLAGS, Mode::from_bits_truncate(0o640)).unwrap();
    let mut file = fs::File::from(fd);
    file.write_all(b"written through the descriptor").unwrap();
    drop(file);
    assert_eq!(
        fs::read(scratch.path("new")).unwrap(),
        b"written through the descriptor"
    );
    // The umask may take bits away, the owner's aside; it adds none.
    let mode = permissions(&scratch.path("new"));
    assert_eq!(mode & !0o640, 0, "{mode:o}");
    assert_eq!(mode & 0o600, 0o600, "{mode:o}");

    assert_eq!(
        rustix::fs::openat(&dir, "new", NEW_FLAGS, Mode::empty()).unwrap_err(),
        Errno::EXIST
    );
    assert_eq!(
        fs::read(scratch.path("new")).unwrap(),
        b"written through the descriptor"
    );
}

#[test]
fn openat_reads_a_file_and_follows_no_link() {
    let scratch = Scratch::new("openat-read");
    fs::write(scratch.path("file"), b"content").unwrap();
    std::os::unix::fs::symlink("file", scratch.path("link")).unwrap();
    fs::create_dir(scratch.path("sub")).unwrap();
    let dir = scratch.open();

    let fd = rustix::fs::openat(&dir, "file", READ_FLAGS, Mode::empty()).unwrap();
    let mut content = Vec::new();
    fs::File::from(fd).read_to_end(&mut content).unwrap();
    assert_eq!(content, b"content");

    let no_follow = DIR_FLAGS.union(OFlags::NOFOLLOW);
    assert_eq!(
        rustix::fs::openat(&dir, "missing", READ_FLAGS, Mode::empty()).unwrap_err(),
        Errno::NOENT
    );
    assert_eq!(
        rustix::fs::openat(&dir, "link", READ_FLAGS, Mode::empty()).unwrap_err(),
        Errno::LOOP
    );
    assert_eq!(
        rustix::fs::openat(&dir, "file", no_follow, Mode::empty()).unwrap_err(),
        Errno::NOTDIR
    );
    let sub = rustix::fs::openat(&dir, "sub", no_follow, Mode::empty()).unwrap();
    assert!(fs::File::from(sub).metadata().unwrap().is_dir());
}

#[test]
fn a_path_may_be_a_string_or_a_path_owned_or_not() {
    let scratch = Scratch::new("paths");
    let path = scratch.path("");
    let text = path.to_str().unwrap().to_owned();

    rustix::fs::open(text.as_str(), DIR_FLAGS, Mode::empty()).unwrap();
    rustix::fs::open(&text, DIR_FLAGS, Mode::empty()).unwrap();
    rustix::fs::open(text.clone(), DIR_FLAGS, Mode::empty()).unwrap();
    rustix::fs::open(path.as_path(), DIR_FLAGS, Mode::empty()).unwrap();
    rustix::fs::open(&path, DIR_FLAGS, Mode::empty()).unwrap();
    rustix::fs::open(path.as_os_str(), DIR_FLAGS, Mode::empty()).unwrap();
    rustix::fs::open(path.clone(), DIR_FLAGS, Mode::empty()).unwrap();

    // A zero byte would end the path early: the call is refused before Linux sees it.
    let cut = format!("{text}\0/missing");
    assert_eq!(
        rustix::fs::open(cut.as_str(), DIR_FLAGS, Mode::empty()).unwrap_err(),
        Errno::INVAL
    );
}

#[test]
fn mkdirat_makes_a_directory_once() {
    let scratch = Scratch::new("mkdirat");
    let dir = scratch.open();

    rustix::fs::mkdirat(&dir, "made", Mode::from_bits_truncate(0o777)).unwrap();
    assert!(fs::symlink_metadata(scratch.path("made")).unwrap().is_dir());
    assert_eq!(permissions(&scratch.path("made")) & 0o700, 0o700);

    assert_eq!(
        rustix::fs::mkdirat(&dir, "made", Mode::from_bits_truncate(0o777)).unwrap_err(),
        Errno::EXIST
    );
    assert_eq!(
        rustix::fs::mkdirat(&dir, "missing/made", Mode::from_bits_truncate(0o777)).unwrap_err(),
        Errno::NOENT
    );
}

#[test]
fn unlinkat_removes_a_file_or_an_empty_directory() {
    let scratch = Scratch::new("unlinkat");
    fs::write(scratch.path("file"), b"x").unwrap();
    fs::create_dir(scratch.path("empty")).unwrap();
    fs::create_dir(scratch.path("full")).unwrap();
    fs::write(scratch.path("full/inside"), b"x").unwrap();
    let dir = scratch.open();

    assert_eq!(
        rustix::fs::unlinkat(&dir, "file", AtFlags::REMOVEDIR).unwrap_err(),
        Errno::NOTDIR
    );
    rustix::fs::unlinkat(&dir, "file", AtFlags::empty()).unwrap();
    assert!(!scratch.path("file").exists());
    assert_eq!(
        rustix::fs::unlinkat(&dir, "file", AtFlags::empty()).unwrap_err(),
        Errno::NOENT
    );

    let full = rustix::fs::unlinkat(&dir, "full", AtFlags::REMOVEDIR).unwrap_err();
    assert!(full == Errno::NOTEMPTY || full == Errno::EXIST, "{full:?}");
    assert!(scratch.path("full/inside").exists());
    rustix::fs::unlinkat(&dir, "empty", AtFlags::REMOVEDIR).unwrap();
    assert!(!scratch.path("empty").exists());
}

#[test]
fn renameat_moves_a_name_between_directories() {
    let scratch = Scratch::new("renameat");
    fs::create_dir(scratch.path("from")).unwrap();
    fs::create_dir(scratch.path("to")).unwrap();
    fs::write(scratch.path("from/a"), b"moved").unwrap();
    fs::write(scratch.path("to/b"), b"replaced").unwrap();
    let dir = scratch.open();
    let from = rustix::fs::openat(&dir, "from", DIR_FLAGS, Mode::empty()).unwrap();
    let to = rustix::fs::openat(&dir, "to", DIR_FLAGS, Mode::empty()).unwrap();

    rustix::fs::renameat(&from, "a", &to, "b").unwrap();
    assert!(!scratch.path("from/a").exists());
    assert_eq!(fs::read(scratch.path("to/b")).unwrap(), b"moved");

    assert_eq!(
        rustix::fs::renameat(&from, "a", &to, "c").unwrap_err(),
        Errno::NOENT
    );
    assert!(!scratch.path("to/c").exists());
}

#[test]
#[cfg(target_os = "linux")]
fn renameat_with_replaces_nothing_when_told_not_to() {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    let scratch = Scratch::new("renameat-with");
    fs::write(scratch.path("a"), b"a").unwrap();
    fs::write(scratch.path("b"), b"b").unwrap();
    let (a, b, c) = (scratch.path("a"), scratch.path("b"), scratch.path("c"));

    assert_eq!(
        renameat_with(CWD, a.as_path(), CWD, b.as_path(), RenameFlags::NOREPLACE).unwrap_err(),
        Errno::EXIST
    );
    assert_eq!(fs::read(&b).unwrap(), b"b");
    renameat_with(CWD, a.as_path(), CWD, c.as_path(), RenameFlags::NOREPLACE).unwrap();
    assert_eq!(fs::read(&c).unwrap(), b"a");
    assert!(!a.exists());

    renameat_with(CWD, b.as_path(), CWD, c.as_path(), RenameFlags::EXCHANGE).unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"a");
    assert_eq!(fs::read(&c).unwrap(), b"b");
}

#[test]
fn symlinkat_makes_a_link_that_holds_its_target() {
    let scratch = Scratch::new("symlinkat");
    let dir = scratch.open();

    rustix::fs::symlinkat("../somewhere/else", &dir, "link").unwrap();
    assert_eq!(
        fs::read_link(scratch.path("link")).unwrap(),
        Path::new("../somewhere/else")
    );
    assert!(
        fs::symlink_metadata(scratch.path("link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        rustix::fs::symlinkat("other", &dir, "link").unwrap_err(),
        Errno::EXIST
    );
    assert_eq!(
        fs::read_link(scratch.path("link")).unwrap(),
        Path::new("../somewhere/else")
    );
}

#[test]
fn statat_and_fstat_tell_a_file_a_directory_and_a_link_apart() {
    let scratch = Scratch::new("stat-kinds");
    fs::write(scratch.path("file"), b"12345").unwrap();
    fs::create_dir(scratch.path("sub")).unwrap();
    std::os::unix::fs::symlink("file", scratch.path("link")).unwrap();
    let dir = scratch.open();
    let kind = |name: &str, flags: AtFlags| {
        FileType::from_raw_mode(rustix::fs::statat(&dir, name, flags).unwrap().st_mode)
    };

    assert_eq!(
        kind("file", AtFlags::SYMLINK_NOFOLLOW),
        FileType::RegularFile
    );
    assert_eq!(kind("sub", AtFlags::SYMLINK_NOFOLLOW), FileType::Directory);
    assert_eq!(kind("link", AtFlags::SYMLINK_NOFOLLOW), FileType::Symlink);
    assert_eq!(kind("link", AtFlags::empty()), FileType::RegularFile);
    assert_eq!(
        rustix::fs::statat(&dir, "missing", AtFlags::SYMLINK_NOFOLLOW).unwrap_err(),
        Errno::NOENT
    );

    let opened = rustix::fs::fstat(&dir).unwrap();
    assert_eq!(FileType::from_raw_mode(opened.st_mode), FileType::Directory);
    assert_eq!(
        FileType::from_raw_mode(FileType::Fifo.as_raw_mode()),
        FileType::Fifo
    );
}

#[test]
#[cfg(target_os = "linux")]
fn statat_and_fstat_agree_with_the_standard_library() {
    let scratch = Scratch::new("stat-fields");
    fs::write(scratch.path("file"), b"12345").unwrap();
    fs::hard_link(scratch.path("file"), scratch.path("again")).unwrap();
    let dir = scratch.open();
    let known = fs::metadata(scratch.path("file")).unwrap();

    let seen = rustix::fs::statat(&dir, "file", AtFlags::SYMLINK_NOFOLLOW).unwrap();
    let fd = rustix::fs::openat(&dir, "again", READ_FLAGS, Mode::empty()).unwrap();
    let opened = rustix::fs::fstat(&fd).unwrap();
    for stat in [seen, opened] {
        assert_eq!(stat.st_dev, known.dev());
        assert_eq!(stat.st_ino, known.ino());
        assert_eq!(stat.st_nlink, 2);
        assert_eq!(stat.st_mode, known.mode());
        assert_eq!(stat.st_uid, known.uid());
        assert_eq!(stat.st_gid, known.gid());
        assert_eq!(stat.st_size, 5);
        assert_eq!(stat.st_mtime, known.mtime());
    }

    let other = rustix::fs::statat(&dir, ".", AtFlags::empty()).unwrap();
    assert_eq!(other.st_dev, seen.st_dev);
    assert_ne!(other.st_ino, seen.st_ino);
}

#[test]
fn fchmod_sets_the_mode_of_the_open_file() {
    let scratch = Scratch::new("fchmod");
    fs::write(scratch.path("file"), b"x").unwrap();
    let dir = scratch.open();
    let fd = rustix::fs::openat(&dir, "file", READ_FLAGS, Mode::empty()).unwrap();

    rustix::fs::fchmod(&fd, Mode::from_bits_truncate(0o640)).unwrap();
    assert_eq!(permissions(&scratch.path("file")), 0o640);
    rustix::fs::fchmod(&fd, Mode::from_bits_truncate(0o600)).unwrap();
    assert_eq!(permissions(&scratch.path("file")), 0o600);
    // Bits above the permission bits are no part of a `Mode`.
    rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o100_644)).unwrap();
    assert_eq!(permissions(&scratch.path("file")), 0o644);
}

#[test]
#[cfg(target_os = "linux")]
fn mknodat_makes_a_fifo() {
    use std::os::unix::fs::FileTypeExt;

    use rustix::fs::CWD;

    let scratch = Scratch::new("mknodat");
    let path = scratch.path("fifo");
    let mode = Mode::from_raw_mode(0o600);

    rustix::fs::mknodat(CWD, path.as_path(), FileType::Fifo, mode, 0).unwrap();
    assert!(fs::symlink_metadata(&path).unwrap().file_type().is_fifo());
    assert_eq!(permissions(&path), 0o600);
    assert_eq!(
        rustix::fs::mknodat(CWD, path.as_path(), FileType::Fifo, mode, 0).unwrap_err(),
        Errno::EXIST
    );
}

#[test]
#[cfg(target_os = "linux")]
fn statfs_names_the_kind_of_filesystem() {
    let scratch = Scratch::new("statfs");

    // `PROC_SUPER_MAGIC`: the one filesystem whose kind is the same on every Linux.
    let proc = rustix::fs::statfs("/proc").unwrap();
    assert_eq!(proc.f_type, 0x9fa0);
    let here = rustix::fs::statfs(scratch.path("").as_path()).unwrap();
    assert_ne!(here.f_type, 0);
    assert_ne!(here.f_type, 0x9fa0);
    assert!(here.f_bsize > 0);

    let missing = scratch.path("missing");
    assert_eq!(
        rustix::fs::statfs(missing.as_path()).unwrap_err(),
        Errno::NOENT
    );
}

#[test]
fn dup_gives_a_second_descriptor_of_the_same_open_file() {
    let scratch = Scratch::new("dup");
    let mut file = fs::File::create(scratch.path("file")).unwrap();

    let copy = rustix::io::dup(&file).unwrap();
    assert_ne!(copy.as_raw_fd(), file.as_raw_fd());
    file.write_all(b"one ").unwrap();
    drop(file);
    // The copy is open still, at the position the first left.
    fs::File::from(copy).write_all(b"two").unwrap();
    assert_eq!(fs::read(scratch.path("file")).unwrap(), b"one two");
}

#[test]
fn umask_swaps_the_mask_and_new_files_obey_it() {
    let scratch = Scratch::new("umask");
    let dir = scratch.open();

    // No other test relies on a bit this mask takes: the owner's stay.
    let before = rustix::process::umask(Mode::from_raw_mode(0o027));
    let made = rustix::fs::openat(&dir, "new", NEW_FLAGS, Mode::from_bits_truncate(0o666));
    let mine = rustix::process::umask(before);
    drop(made.unwrap());

    assert_eq!(mine.bits(), 0o027);
    assert_eq!(permissions(&scratch.path("new")), 0o640);
}

#[test]
fn geteuid_is_the_owner_of_what_this_process_makes() {
    let scratch = Scratch::new("geteuid");
    let user = rustix::process::geteuid();

    assert_eq!(user.as_raw(), fs::metadata(scratch.path("")).unwrap().uid());
    assert_eq!(user.is_root(), user.as_raw() == 0);
}

/// The forms SwarmOps writes its calls in, which have to compile as they stand: a call as a
/// function value, an error turned into the standard library's by `?` and by `into`, a name
/// behind two references.
#[test]
fn the_forms_swarmops_writes_compile_and_run() {
    fn find(dir: &OwnedFd, names: &[&str]) -> std::io::Result<Option<OwnedFd>> {
        let mut found = None;
        for name in names {
            found = match rustix::fs::openat(dir, *name, READ_FLAGS, Mode::empty()) {
                Ok(fd) => Some(fd),
                Err(Errno::NOENT) => None,
                Err(e) if e == Errno::LOOP || e == Errno::MLINK => None,
                Err(e) => return Err(e.into()),
            };
        }
        let stat = rustix::fs::fstat(dir)?;
        assert_eq!(FileType::from_raw_mode(stat.st_mode), FileType::Directory);
        Ok(found)
    }

    let scratch = Scratch::new("forms");
    fs::write(scratch.path("file"), b"x").unwrap();
    let dir = scratch.open();
    assert!(find(&dir, &["missing"]).unwrap().is_none());
    assert!(find(&dir, &["missing", "file"]).unwrap().is_some());

    let file = fs::File::open(scratch.path("file")).unwrap();
    let inherit = Some(&file);
    let duplicate = inherit
        .map(rustix::io::dup)
        .transpose()
        .map_err(std::io::Error::from)
        .unwrap();
    assert!(duplicate.is_some());

    let group = u32::MAX;
    assert!(i32::try_from(group).ok().and_then(Pid::from_raw).is_none());
    let mode = Mode::from_bits_truncate(rustix::fs::RawMode::try_from(0o644_u32).unwrap_or(0o7777));
    assert_eq!(mode.bits(), 0o644);
}

#[test]
fn a_pid_is_a_number_above_zero() {
    assert!(Pid::from_raw(0).is_none());
    let one = Pid::from_raw(1).unwrap();
    assert_eq!(one.as_raw_nonzero().get(), 1);
    assert!(one.is_init());
    assert_eq!(Pid::as_raw(Some(one)), 1);
    assert_eq!(Pid::as_raw(None), 0);
}

#[test]
fn a_signal_reaches_only_a_process_that_exists() {
    let me = Pid::from_raw(i32::try_from(std::process::id()).unwrap()).unwrap();
    assert!(!me.is_init());
    rustix::process::test_kill_process(me).unwrap();

    // Linux numbers no process above 2^22.
    let nobody = Pid::from_raw(i32::MAX).unwrap();
    assert_eq!(
        rustix::process::test_kill_process(nobody).unwrap_err(),
        Errno::SRCH
    );
    assert_eq!(
        rustix::process::test_kill_process_group(nobody).unwrap_err(),
        Errno::SRCH
    );
    assert_eq!(
        rustix::process::kill_process(nobody, Signal::TERM).unwrap_err(),
        Errno::SRCH
    );
    assert_eq!(
        rustix::process::kill_process_group(nobody, Signal::KILL).unwrap_err(),
        Errno::SRCH
    );
}

#[test]
fn a_childs_pid_is_its_process_number() {
    // 1. A child that ends at once: its pid is the number the child itself reports.
    let mut child = swarmops_process::Command::new("true").spawn().unwrap();
    let pid = Pid::from_child(&child);
    assert_eq!(pid.as_raw_nonzero().get().cast_unsigned(), child.id());

    // 2. That pid names the child to `waitid`, which sees it exit and leaves it to be reaped.
    let how = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    let seen = rustix::process::waitid(WaitId::Pid(pid), how).unwrap();
    assert!(seen.is_some_and(|status| status.exited()));
    assert!(child.wait().unwrap().success());
}

#[test]
fn waitid_refuses_a_process_that_is_no_child() {
    let me = Pid::from_raw(i32::try_from(std::process::id()).unwrap()).unwrap();
    let how = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;

    assert_eq!(
        rustix::process::waitid(WaitId::Pid(me), how).unwrap_err(),
        Errno::CHILD
    );
}

#[test]
fn an_errno_is_the_systems_error() {
    let error = std::io::Error::from(Errno::NOENT);
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(error.raw_os_error(), Some(Errno::NOENT.raw_os_error()));
    assert_eq!(Errno::NOENT.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(Errno::EXIST.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(
        Errno::from_raw_os_error(Errno::LOOP.raw_os_error()),
        Errno::LOOP
    );
    assert_ne!(Errno::NOENT, Errno::NOTDIR);
    assert_ne!(format!("{}", Errno::NOENT), "");
    assert_ne!(format!("{:?}", Errno::NOTEMPTY), "");

    // The patterns SwarmOps matches a failed call against.
    let named = |error: Errno| match error {
        Errno::NOENT => "missing",
        Errno::NOTEMPTY | Errno::EXIST => "taken",
        e if e == Errno::LOOP || e == Errno::MLINK => "link",
        _ => "other",
    };
    assert_eq!(named(Errno::NOENT), "missing");
    assert_eq!(named(Errno::EXIST), "taken");
    assert_eq!(named(Errno::MLINK), "link");
    assert_eq!(named(Errno::NOTDIR), "other");
}

#[test]
#[cfg(target_os = "linux")]
fn error_numbers_are_linuxs() {
    for (error, number) in [
        (Errno::NOENT, 2),
        (Errno::EXIST, 17),
        (Errno::NOTDIR, 20),
        (Errno::MLINK, 31),
        (Errno::NOTEMPTY, 39),
        (Errno::LOOP, 40),
        (Errno::NOTSUP, 95),
    ] {
        assert_eq!(error.raw_os_error(), number);
    }
    assert_eq!(Signal::KILL.as_raw(), 9);
    assert_eq!(Signal::TERM.as_raw(), 15);
    assert_eq!(Signal::HUP.as_raw(), 1);
    assert_eq!(Signal::INT.as_raw(), 2);
}
