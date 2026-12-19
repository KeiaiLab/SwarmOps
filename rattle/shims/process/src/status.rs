//! How a child ended.

use std::fmt;

/// How a process ended: the wait status Linux gives for it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct ExitStatus(i32);

impl ExitStatus {
    /// The status of a child that the system reported as `raw`.
    pub(super) const fn of(raw: i32) -> Self {
        Self(raw)
    }

    /// The signal's number in the status of a process that a signal ended or stopped.
    const fn low(self) -> i32 {
        self.0 & 0x7f
    }

    /// Whether the process exited of itself (`WIFEXITED`).
    const fn exited(self) -> bool {
        self.low() == 0
    }

    /// Whether a signal ended the process (`WIFSIGNALED`).
    const fn signaled(self) -> bool {
        self.low() != 0 && self.low() != 0x7f
    }

    /// Whether the process exited with code 0.
    #[must_use]
    pub const fn success(&self) -> bool {
        self.0 == 0
    }

    /// The code the process exited with; none if a signal ended it.
    #[must_use]
    pub const fn code(&self) -> Option<i32> {
        if self.exited() {
            Some((self.0 >> 8) & 0xff)
        } else {
            None
        }
    }
}

/// What a wait status says beyond an exit code, as `std::os::unix::process::ExitStatusExt` does.
pub trait ExitStatusExt {
    /// The status that the wait status `raw` stands for.
    #[must_use]
    fn from_raw(raw: i32) -> Self;

    /// The signal that ended the process, if one did.
    #[must_use]
    fn signal(&self) -> Option<i32>;

    /// Whether the process left a core dump as a signal ended it.
    #[must_use]
    fn core_dumped(&self) -> bool;

    /// The signal that stopped the process, if it is stopped and has not ended.
    #[must_use]
    fn stopped_signal(&self) -> Option<i32>;

    /// Whether the process went on after a stop.
    #[must_use]
    fn continued(&self) -> bool;

    /// The wait status itself.
    #[must_use]
    fn into_raw(self) -> i32;
}

impl ExitStatusExt for ExitStatus {
    fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    fn signal(&self) -> Option<i32> {
        if self.signaled() {
            Some(self.low())
        } else {
            None
        }
    }

    fn core_dumped(&self) -> bool {
        self.signaled() && self.0 & 0x80 != 0
    }

    fn stopped_signal(&self) -> Option<i32> {
        if self.0 & 0xff == 0x7f {
            Some((self.0 >> 8) & 0xff)
        } else {
            None
        }
    }

    fn continued(&self) -> bool {
        self.0 == 0xffff
    }

    fn into_raw(self) -> i32 {
        self.0
    }
}

/// The name of the signal `number` on x86-64 Linux, in brackets after a space; nothing for a
/// number with no name.
const fn signal_name(number: i32) -> &'static str {
    match number {
        1 => " (SIGHUP)",
        2 => " (SIGINT)",
        3 => " (SIGQUIT)",
        4 => " (SIGILL)",
        5 => " (SIGTRAP)",
        6 => " (SIGABRT)",
        7 => " (SIGBUS)",
        8 => " (SIGFPE)",
        9 => " (SIGKILL)",
        10 => " (SIGUSR1)",
        11 => " (SIGSEGV)",
        12 => " (SIGUSR2)",
        13 => " (SIGPIPE)",
        14 => " (SIGALRM)",
        15 => " (SIGTERM)",
        16 => " (SIGSTKFLT)",
        17 => " (SIGCHLD)",
        18 => " (SIGCONT)",
        19 => " (SIGSTOP)",
        20 => " (SIGTSTP)",
        21 => " (SIGTTIN)",
        22 => " (SIGTTOU)",
        23 => " (SIGURG)",
        24 => " (SIGXCPU)",
        25 => " (SIGXFSZ)",
        26 => " (SIGVTALRM)",
        27 => " (SIGPROF)",
        28 => " (SIGWINCH)",
        29 => " (SIGIO)",
        30 => " (SIGPWR)",
        31 => " (SIGSYS)",
        _ => "",
    }
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(code) = self.code() {
            write!(f, "exit status: {code}")
        } else if let Some(signal) = self.signal() {
            let name = signal_name(signal);
            if self.core_dumped() {
                write!(f, "signal: {signal}{name} (core dumped)")
            } else {
                write!(f, "signal: {signal}{name}")
            }
        } else if let Some(signal) = self.stopped_signal() {
            let name = signal_name(signal);
            write!(f, "stopped (not terminated) by signal: {signal}{name}")
        } else if self.continued() {
            write!(f, "continued (WIFCONTINUED)")
        } else {
            write!(f, "unrecognised wait status: {} {:#x}", self.0, self.0)
        }
    }
}

impl fmt::Debug for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ExitStatus(unix_wait_status({}))", self.0)
    }
}
