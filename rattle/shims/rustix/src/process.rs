//! Processes: who this one runs as, its umask, and signals to others. `kill` and `waitid` are
//! the C library's, the only calls of this crate that Rattle's `std` does not make.

use std::ffi::c_int;
use std::num::NonZeroI32;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::linux;

use super::call::count;
use super::fs::Mode;
use super::io;

/// A process's number as Linux holds it.
pub type RawPid = i32;

/// A user's number as Linux holds it.
pub type RawUid = u32;

/// The calls this crate makes to the C library.
mod c {
    use std::ffi::{c_int, c_uint};

    /// The size and layout of the C library's `siginfo_t` for a child's change of state.
    #[repr(C)]
    pub(super) struct SigInfo {
        pub(super) signo: c_int,
        pub(super) errno: c_int,
        pub(super) code: c_int,
        pub(super) pad: c_int,
        pub(super) pid: c_int,
        pub(super) uid: c_uint,
        pub(super) status: c_int,
        pub(super) more: c_int,
        pub(super) rest: [u64; 12],
    }

    unsafe extern "C" {
        /// Sends `signal` to the process `pid`, or to the group `-pid`; signal 0 only asks
        /// whether it may be sent. It takes numbers alone, and no number makes it touch this
        /// process's memory.
        pub(super) safe fn kill(pid: c_int, signal: c_int) -> c_int;

        /// Writes into `info` how a child that `kind` and `id` name has changed. It writes
        /// within `info`, which is as large as the C library's `siginfo_t`.
        pub(super) safe fn waitid(
            kind: c_uint,
            id: c_uint,
            info: &mut SigInfo,
            options: c_int,
        ) -> c_int;

        /// Where the calling thread's `errno` is.
        pub(super) safe fn __errno_location() -> *mut c_int;
    }
}

/// The error the C library recorded for the call that just failed on this thread.
fn last_error() -> io::Errno {
    // SAFETY: the C library gives each thread an `errno` that lives as long as the thread, and
    // only that thread writes it.
    io::Errno::from_raw_os_error(unsafe { *c::__errno_location() })
}

/// What the C library's answer to `kill` or `waitid` says: 0, or -1 with the error in `errno`.
fn done(answer: c_int) -> io::Result<()> {
    if answer == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// A process, or a process group by its leader: a number that is not 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pid(NonZeroI32);

impl Pid {
    /// The process numbered `raw`; none for 0, which names no process, and none for a negative
    /// number, which `kill` would read as a group.
    #[must_use]
    pub const fn from_raw(raw: RawPid) -> Option<Self> {
        if raw < 0 {
            return None;
        }
        match NonZeroI32::new(raw) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// The process of `child`, a child this process started.
    ///
    /// # Panics
    ///
    /// If the child's number is not one a process has: 0, or above `i32::MAX`. The system
    /// gives no child such a number.
    #[must_use]
    pub fn from_child(child: &swarmops_process::Child) -> Self {
        let raw = RawPid::try_from(child.id()).ok().and_then(Self::from_raw);
        raw.expect("a child's process number is above 0 and fits an i32")
    }

    /// The process's number, which is not 0.
    #[must_use]
    pub const fn as_raw_nonzero(self) -> NonZeroI32 {
        self.0
    }

    /// The process's number.
    #[must_use]
    pub const fn as_raw_pid(self) -> RawPid {
        self.0.get()
    }

    /// The number of `pid`, or 0 for none.
    #[must_use]
    pub const fn as_raw(pid: Option<Self>) -> RawPid {
        match pid {
            Some(pid) => pid.as_raw_pid(),
            None => 0,
        }
    }

    /// Whether this is process 1, the first of the system.
    #[must_use]
    pub const fn is_init(self) -> bool {
        self.0.get() == 1
    }
}

/// A user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Uid(RawUid);

impl Uid {
    /// The user that the system numbers `raw`.
    #[must_use]
    pub const fn from_raw(raw: RawUid) -> Self {
        Self(raw)
    }

    /// The user's number.
    #[must_use]
    pub const fn as_raw(self) -> RawUid {
        self.0
    }

    /// Whether this is user 0, the superuser.
    #[must_use]
    pub const fn is_root(self) -> bool {
        self.0 == 0
    }
}

/// A signal, by its number on x86-64 Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Signal(c_int);

impl Signal {
    /// `SIGHUP`: the terminal hung up.
    pub const HUP: Self = Self(1);
    /// `SIGINT`: an interrupt from the keyboard.
    pub const INT: Self = Self(2);
    /// `SIGQUIT`: a quit from the keyboard.
    pub const QUIT: Self = Self(3);
    /// `SIGKILL`: the process ends, and cannot refuse.
    pub const KILL: Self = Self(9);
    /// `SIGTERM`: the process is asked to end.
    pub const TERM: Self = Self(15);

    /// The signal's number.
    #[must_use]
    pub const fn as_raw(self) -> i32 {
        self.0
    }
}

flags! {
    /// What [`waitid`] waits for, and how (`W*`).
    WaitIdOptions: u32 {
        /// `WNOHANG`: it does not wait: it says what has happened already.
        NOHANG = 1;
        /// `WSTOPPED`: a child that a signal stopped.
        STOPPED = 2;
        /// `WEXITED`: a child that has ended.
        EXITED = 4;
        /// `WCONTINUED`: a stopped child that goes on.
        CONTINUED = 8;
        /// `WNOWAIT`: the child stays as it is, for a later wait to see again.
        NOWAIT = 0x0100_0000;
    }
}

/// Which children [`waitid`] looks at.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum WaitId<'a> {
    /// Any child (`P_ALL`).
    All,
    /// The child with this number (`P_PID`).
    Pid(Pid),
    /// The children in this process group, or in the caller's own for none (`P_PGID`).
    Pgid(Option<Pid>),
    /// The child this process descriptor names (`P_PIDFD`).
    PidFd(BorrowedFd<'a>),
}

/// How a child has changed, as [`waitid`] found it.
#[derive(Debug, Clone, Copy)]
pub struct WaitIdStatus {
    code: c_int,
    status: c_int,
}

impl WaitIdStatus {
    /// Whether the child ended by exiting (`CLD_EXITED`).
    #[must_use]
    pub const fn exited(&self) -> bool {
        self.code == 1
    }

    /// The exit code of a child that exited.
    #[must_use]
    pub const fn exit_status(&self) -> Option<i32> {
        if self.exited() {
            Some(self.status)
        } else {
            None
        }
    }
}

/// The umask of this process, which becomes `mask` (`umask`): the permission bits that a new
/// file never gets.
pub fn umask(mask: Mode) -> Mode {
    // `umask` always succeeds, and answers with nine permission bits.
    let before = count(linux::umask(mask.bits())).unwrap_or(0);
    Mode::from_bits_truncate(u32::try_from(before).unwrap_or(0))
}

/// The user this process acts as (`geteuid`).
#[must_use]
pub fn geteuid() -> Uid {
    // `geteuid` always succeeds, and a user's number has 32 bits.
    let user = count(linux::geteuid()).unwrap_or(0);
    Uid(u32::try_from(user).unwrap_or(0))
}

/// Sends `sig` to the process `pid` (`kill`).
///
/// # Errors
///
/// The error the system gave: `ESRCH` when there is no such process, `EPERM` when it is not
/// this user's to signal.
pub fn kill_process(pid: Pid, sig: Signal) -> io::Result<()> {
    done(c::kill(pid.as_raw_pid(), sig.as_raw()))
}

/// Sends `sig` to every process of the group that `pid` leads (`kill` of `-pid`).
///
/// # Errors
///
/// The error the system gave, `ESRCH` when the group has no process.
pub fn kill_process_group(pid: Pid, sig: Signal) -> io::Result<()> {
    done(c::kill(-pid.as_raw_pid(), sig.as_raw()))
}

/// Asks whether a signal could be sent to the process `pid`, and sends none (`kill` with
/// signal 0).
///
/// # Errors
///
/// The error the system gave, `ESRCH` when there is no such process.
pub fn test_kill_process(pid: Pid) -> io::Result<()> {
    done(c::kill(pid.as_raw_pid(), 0))
}

/// Asks whether a signal could be sent to the group that `pid` leads, and sends none.
///
/// # Errors
///
/// The error the system gave, `ESRCH` when the group has no process.
pub fn test_kill_process_group(pid: Pid) -> io::Result<()> {
    done(c::kill(-pid.as_raw_pid(), 0))
}

/// How a child among those `id` names has changed, in the ways `options` asks about
/// (`waitid`). With [`WaitIdOptions::NOHANG`] it gives none when no such child has changed yet.
///
/// # Errors
///
/// The error the system gave, `ECHILD` when `id` names no child of this process.
pub fn waitid<'a, Id: Into<WaitId<'a>>>(
    id: Id,
    options: WaitIdOptions,
) -> io::Result<Option<WaitIdStatus>> {
    let (kind, id) = match id.into() {
        WaitId::All => (0, 0),
        WaitId::Pid(pid) => (1, pid.as_raw_pid()),
        WaitId::Pgid(group) => (2, Pid::as_raw(group)),
        WaitId::PidFd(fd) => (3, fd.as_raw_fd()),
    };
    let mut info = c::SigInfo {
        signo: 0,
        errno: 0,
        code: 0,
        pad: 0,
        pid: 0,
        uid: 0,
        status: 0,
        more: 0,
        rest: [0; 12],
    };
    done(c::waitid(
        kind,
        id.cast_unsigned(),
        &mut info,
        options.bits().cast_signed(),
    ))?;
    // A call that found no change leaves the record as it was.
    if info.signo == 0 {
        return Ok(None);
    }
    Ok(Some(WaitIdStatus {
        code: info.code,
        status: info.status,
    }))
}
