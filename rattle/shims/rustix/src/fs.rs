//! Files, directories and links, named by a path or by a name in an open directory.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::linux;

use super::call::{count, descriptor, done, number};
use super::io;
use super::path::Arg;

/// A file's mode as Linux holds it: its type and its permission bits.
pub type RawMode = u32;

/// A device's number.
pub type Dev = u64;

/// The directory a relative path starts from when no open directory is given (`AT_FDCWD`).
// SAFETY: Linux reserves this number for the current directory. It is no open descriptor, so
// nothing can close it, and it is not -1.
pub const CWD: BorrowedFd<'static> = unsafe { BorrowedFd::borrow_raw(-100) };

/// The size of Linux's `struct stat` on x86-64.
const STAT_LEN: usize = 144;

/// The size of Linux's `struct statfs` on x86-64.
const STATFS_LEN: usize = 120;

/// The bits of a mode that hold the file's type (`S_IFMT`).
const TYPE_MASK: RawMode = 0o170_000;

flags! {
    /// The permission bits of a file's mode.
    Mode: RawMode {
        /// `S_IRWXU`: its owner may read, write and execute.
        RWXU = 0o700;
        /// `S_IRUSR`: its owner may read.
        RUSR = 0o400;
        /// `S_IWUSR`: its owner may write.
        WUSR = 0o200;
        /// `S_IXUSR`: its owner may execute.
        XUSR = 0o100;
        /// `S_IRWXG`: its group may read, write and execute.
        RWXG = 0o070;
        /// `S_IRGRP`: its group may read.
        RGRP = 0o040;
        /// `S_IWGRP`: its group may write.
        WGRP = 0o020;
        /// `S_IXGRP`: its group may execute.
        XGRP = 0o010;
        /// `S_IRWXO`: anyone may read, write and execute.
        RWXO = 0o007;
        /// `S_IROTH`: anyone may read.
        ROTH = 0o004;
        /// `S_IWOTH`: anyone may write.
        WOTH = 0o002;
        /// `S_IXOTH`: anyone may execute.
        XOTH = 0o001;
        /// `S_ISUID`: it runs as its owner.
        SUID = 0o4000;
        /// `S_ISGID`: it runs as its group.
        SGID = 0o2000;
        /// `S_ISVTX`: in this directory, only a file's owner may remove it.
        SVTX = 0o1000;
    }
}

impl Mode {
    /// The permission bits of `mode`; its type bits are dropped.
    #[must_use]
    pub const fn from_raw_mode(mode: RawMode) -> Self {
        Self::from_bits_truncate(mode)
    }

    /// The permission bits as a mode with no type.
    #[must_use]
    pub const fn as_raw_mode(self) -> RawMode {
        self.bits()
    }
}

flags! {
    /// How a file is opened (`O_*`): the flags SwarmOps passes.
    OFlags: u32 {
        /// `O_RDONLY`: for reading. It has no bit: it is the absence of the other two.
        RDONLY = 0;
        /// `O_WRONLY`: for writing.
        WRONLY = 1;
        /// `O_RDWR`: for reading and writing.
        RDWR = 2;
        /// `O_CREAT`: made if it is missing.
        CREATE = 0o100;
        /// `O_EXCL`: with `CREATE`, the open fails if it exists.
        EXCL = 0o200;
        /// `O_TRUNC`: emptied.
        TRUNC = 0o1000;
        /// `O_NONBLOCK`: neither the open nor a later read or write waits.
        NONBLOCK = 0o4000;
        /// `O_DIRECTORY`: the open fails unless it is a directory.
        DIRECTORY = 0o200_000;
        /// `O_NOFOLLOW`: the open fails if the last name is a symbolic link.
        NOFOLLOW = 0o400_000;
        /// `O_CLOEXEC`: a program this process starts does not inherit the descriptor.
        CLOEXEC = 0o2_000_000;
    }
}

flags! {
    /// How a call that names a file in a directory reads the name (`AT_*`).
    AtFlags: u32 {
        /// `AT_SYMLINK_NOFOLLOW`: a symbolic link is the file meant, not what it names.
        SYMLINK_NOFOLLOW = 0x100;
        /// `AT_REMOVEDIR`: `unlinkat` removes a directory, which has to be empty.
        REMOVEDIR = 0x200;
    }
}

flags! {
    /// How [`renameat_with`] renames (`RENAME_*`).
    RenameFlags: u32 {
        /// `RENAME_NOREPLACE`: the rename fails if the new name exists.
        NOREPLACE = 1;
        /// `RENAME_EXCHANGE`: the two names, which both exist, change places.
        EXCHANGE = 2;
        /// `RENAME_WHITEOUT`: a whiteout is left at the old name.
        WHITEOUT = 4;
    }
}

/// What kind of file a mode's type bits name (`S_IF*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    /// `S_IFREG`: a regular file.
    RegularFile,
    /// `S_IFDIR`: a directory.
    Directory,
    /// `S_IFLNK`: a symbolic link.
    Symlink,
    /// `S_IFIFO`: a named pipe.
    Fifo,
    /// `S_IFSOCK`: a socket.
    Socket,
    /// `S_IFCHR`: a character device.
    CharacterDevice,
    /// `S_IFBLK`: a block device.
    BlockDevice,
    /// Type bits that name none of these.
    Unknown,
}

impl FileType {
    /// The kind of file that `st_mode`, a mode as [`Stat`] holds it, belongs to.
    #[must_use]
    pub const fn from_raw_mode(st_mode: RawMode) -> Self {
        match st_mode & TYPE_MASK {
            0o100_000 => Self::RegularFile,
            0o040_000 => Self::Directory,
            0o120_000 => Self::Symlink,
            0o010_000 => Self::Fifo,
            0o140_000 => Self::Socket,
            0o020_000 => Self::CharacterDevice,
            0o060_000 => Self::BlockDevice,
            _ => Self::Unknown,
        }
    }

    /// The type bits of this kind of file. [`FileType::Unknown`] gives them all.
    #[must_use]
    pub const fn as_raw_mode(self) -> RawMode {
        match self {
            Self::RegularFile => 0o100_000,
            Self::Directory => 0o040_000,
            Self::Symlink => 0o120_000,
            Self::Fifo => 0o010_000,
            Self::Socket => 0o140_000,
            Self::CharacterDevice => 0o020_000,
            Self::BlockDevice => 0o060_000,
            Self::Unknown => TYPE_MASK,
        }
    }
}

/// What Linux records of a file (`struct stat`, as x86-64 lays it out).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Stat {
    /// The device that holds the file.
    pub st_dev: u64,
    /// The file's number on that device.
    pub st_ino: u64,
    /// How many names the file has.
    pub st_nlink: u64,
    /// The file's type and permission bits.
    pub st_mode: u32,
    /// The user that owns the file.
    pub st_uid: u32,
    /// The group that owns the file.
    pub st_gid: u32,
    /// The device a device file stands for.
    pub st_rdev: u64,
    /// The file's size in bytes.
    pub st_size: i64,
    /// The block size the filesystem prefers for reads and writes.
    pub st_blksize: i64,
    /// How many 512-byte blocks the file takes.
    pub st_blocks: i64,
    /// When the file was last read, in seconds since 1970.
    pub st_atime: i64,
    /// The nanoseconds of that time.
    pub st_atime_nsec: u64,
    /// When the file's content last changed, in seconds since 1970.
    pub st_mtime: i64,
    /// The nanoseconds of that time.
    pub st_mtime_nsec: u64,
    /// When the file's record last changed, in seconds since 1970.
    pub st_ctime: i64,
    /// The nanoseconds of that time.
    pub st_ctime_nsec: u64,
}

/// What Linux records of a filesystem (`struct statfs`): the fields SwarmOps reads.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct StatFs {
    /// The magic number of the filesystem's kind, such as `0xEF53` for ext4.
    pub f_type: i64,
    /// The size of a block, in bytes.
    pub f_bsize: i64,
}

/// The eight bytes of `record` from `at`, which Linux wrote as one number.
fn word(record: &[u8], at: usize) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&record[at..at + 8]);
    bytes
}

/// The unsigned 64-bit field of `record` at `at`.
fn unsigned(record: &[u8], at: usize) -> u64 {
    u64::from_ne_bytes(word(record, at))
}

/// The signed 64-bit field of `record` at `at`.
fn signed(record: &[u8], at: usize) -> i64 {
    i64::from_ne_bytes(word(record, at))
}

/// The unsigned 32-bit field of `record` at `at`.
fn half(record: &[u8], at: usize) -> u32 {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(&record[at..at + 4]);
    u32::from_ne_bytes(bytes)
}

/// The `struct stat` Linux wrote into `record`.
fn stat_of(record: &[u8; STAT_LEN]) -> Stat {
    Stat {
        st_dev: unsigned(record, 0),
        st_ino: unsigned(record, 8),
        st_nlink: unsigned(record, 16),
        st_mode: half(record, 24),
        st_uid: half(record, 28),
        st_gid: half(record, 32),
        st_rdev: unsigned(record, 40),
        st_size: signed(record, 48),
        st_blksize: signed(record, 56),
        st_blocks: signed(record, 64),
        st_atime: signed(record, 72),
        st_atime_nsec: unsigned(record, 80),
        st_mtime: signed(record, 88),
        st_mtime_nsec: unsigned(record, 96),
        st_ctime: signed(record, 104),
        st_ctime_nsec: unsigned(record, 112),
    }
}

/// Opens the file at `path` (`open`). `mode` is the permission a file it makes asks for, before
/// the umask.
///
/// # Errors
///
/// The error Linux gave, `ENOENT` for a missing file among them.
pub fn open<P: Arg>(path: P, flags: OFlags, mode: Mode) -> io::Result<OwnedFd> {
    let path = path.into_c_bytes()?;
    descriptor(linux::open(&path, flags.bits(), mode.bits()))
}

/// Opens the file `path` names in the directory `dirfd` (`openat`). `mode` is the permission a
/// file it makes asks for, before the umask.
///
/// # Errors
///
/// The error Linux gave: `ENOENT` for a missing file, `EEXIST` for one that `EXCL` found,
/// `ELOOP` for a link that `NOFOLLOW` found, `ENOTDIR` for a file where `DIRECTORY` wants a
/// directory.
pub fn openat<P: Arg, Fd: AsFd>(
    dirfd: Fd,
    path: P,
    flags: OFlags,
    mode: Mode,
) -> io::Result<OwnedFd> {
    let path = path.into_c_bytes()?;
    descriptor(linux::openat(
        number(&dirfd),
        &path,
        flags.bits(),
        mode.bits(),
    ))
}

/// Makes the directory `path` names in the directory `dirfd` (`mkdirat`), asking for the
/// permission `mode` before the umask.
///
/// # Errors
///
/// The error Linux gave, `EEXIST` when the name is taken.
pub fn mkdirat<P: Arg, Fd: AsFd>(dirfd: Fd, path: P, mode: Mode) -> io::Result<()> {
    let path = path.into_c_bytes()?;
    done(linux::mkdirat(number(&dirfd), &path, mode.bits()))
}

/// Removes the name `path` from the directory `dirfd` (`unlinkat`): a file's, or with
/// [`AtFlags::REMOVEDIR`] an empty directory's.
///
/// # Errors
///
/// The error Linux gave: `ENOENT` for a missing name, `ENOTEMPTY` for a directory that holds
/// something, `ENOTDIR` for a file where a directory was to be removed.
pub fn unlinkat<P: Arg, Fd: AsFd>(dirfd: Fd, path: P, flags: AtFlags) -> io::Result<()> {
    let path = path.into_c_bytes()?;
    done(linux::unlinkat(number(&dirfd), &path, flags.bits()))
}

/// Renames `old_path` in the directory `old_dirfd` to `new_path` in `new_dirfd` (`renameat`),
/// replacing what the new name held.
///
/// # Errors
///
/// The error Linux gave, `ENOENT` when the old name is missing.
pub fn renameat<P: Arg, Q: Arg, PFd: AsFd, QFd: AsFd>(
    old_dirfd: PFd,
    old_path: P,
    new_dirfd: QFd,
    new_path: Q,
) -> io::Result<()> {
    let old_path = old_path.into_c_bytes()?;
    let new_path = new_path.into_c_bytes()?;
    done(linux::renameat(
        number(&old_dirfd),
        &old_path,
        number(&new_dirfd),
        &new_path,
    ))
}

/// Renames as [`renameat`] does, in the way `flags` asks for (`renameat2`).
///
/// # Errors
///
/// The error Linux gave, `EEXIST` when [`RenameFlags::NOREPLACE`] found the new name taken.
pub fn renameat_with<P: Arg, Q: Arg, PFd: AsFd, QFd: AsFd>(
    old_dirfd: PFd,
    old_path: P,
    new_dirfd: QFd,
    new_path: Q,
    flags: RenameFlags,
) -> io::Result<()> {
    let old_path = old_path.into_c_bytes()?;
    let new_path = new_path.into_c_bytes()?;
    done(linux::renameat2(
        number(&old_dirfd),
        &old_path,
        number(&new_dirfd),
        &new_path,
        flags.bits(),
    ))
}

/// Makes `new_path` in the directory `new_dirfd` a symbolic link that holds `old_path`
/// (`symlinkat`).
///
/// # Errors
///
/// The error Linux gave, `EEXIST` when the name is taken.
pub fn symlinkat<P: Arg, Q: Arg, Fd: AsFd>(
    old_path: P,
    new_dirfd: Fd,
    new_path: Q,
) -> io::Result<()> {
    let old_path = old_path.into_c_bytes()?;
    let new_path = new_path.into_c_bytes()?;
    done(linux::symlinkat(&old_path, number(&new_dirfd), &new_path))
}

/// What Linux records of the file `path` names in the directory `dirfd` (`newfstatat`): of a
/// symbolic link itself with [`AtFlags::SYMLINK_NOFOLLOW`], else of the file it leads to.
///
/// # Errors
///
/// The error Linux gave, `ENOENT` for a missing file.
pub fn statat<P: Arg, Fd: AsFd>(dirfd: Fd, path: P, flags: AtFlags) -> io::Result<Stat> {
    let path = path.into_c_bytes()?;
    let mut record = [0; STAT_LEN];
    done(linux::newfstatat(
        number(&dirfd),
        &path,
        &mut record,
        flags.bits(),
    ))?;
    Ok(stat_of(&record))
}

/// What Linux records of the open file `fd` (`fstat`).
///
/// # Errors
///
/// The error Linux gave.
pub fn fstat<Fd: AsFd>(fd: Fd) -> io::Result<Stat> {
    let mut record = [0; STAT_LEN];
    done(linux::fstat(number(&fd), &mut record))?;
    Ok(stat_of(&record))
}

/// Sets the permission bits of the open file `fd` to `mode` (`fchmod`).
///
/// # Errors
///
/// The error Linux gave, `EPERM` when the file is another user's.
pub fn fchmod<Fd: AsFd>(fd: Fd, mode: Mode) -> io::Result<()> {
    done(linux::fchmod(number(&fd), mode.bits()))
}

/// Makes a file of the kind `file_type` at `path` in the directory `dirfd` (`mknodat`), asking
/// for the permission `mode` before the umask. `dev` is the device a device file stands for, as
/// Linux numbers it; any other kind takes 0.
///
/// # Errors
///
/// The error Linux gave, `EEXIST` when the name is taken; `EINVAL` for a `dev` of more than
/// 32 bits, which the call cannot carry.
pub fn mknodat<P: Arg, Fd: AsFd>(
    dirfd: Fd,
    path: P,
    file_type: FileType,
    mode: Mode,
    dev: Dev,
) -> io::Result<()> {
    let path = path.into_c_bytes()?;
    let dev = u32::try_from(dev).map_err(|_| io::Errno::INVAL)?;
    done(linux::mknodat(
        number(&dirfd),
        &path,
        file_type.as_raw_mode() | mode.bits(),
        dev,
    ))
}

/// What Linux records of the filesystem that holds `path` (`statfs`).
///
/// # Errors
///
/// The error Linux gave, `ENOENT` for a missing path.
pub fn statfs<P: Arg>(path: P) -> io::Result<StatFs> {
    let path = path.into_c_bytes()?;
    let mut record = [0; STATFS_LEN];
    done(linux::statfs(&path, &mut record))?;
    Ok(StatFs {
        f_type: signed(&record, 0),
        f_bsize: signed(&record, 8),
    })
}

/// Asks Linux to write every filesystem's changes to its disk (`sync`).
pub fn sync() {
    // `sync` always succeeds, so its answer says nothing.
    let _ = count(linux::sync());
}
