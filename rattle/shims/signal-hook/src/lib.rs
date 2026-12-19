//! Flags that signals set: the part of the `signal-hook` crate's interface that SwarmOps
//! calls, for x86-64 Linux under Rattle, under the same paths and names.
//!
//! No handler runs here, since Rattle's code cannot run in one. The first registration blocks
//! `SIGHUP`, `SIGINT` and `SIGTERM` for the whole process and starts a thread that reads them
//! as they come (`std::signal::Signals`, a `signalfd`); that thread does what was registered
//! for a signal, in the order of registration, a moment after the signal comes and not, as
//! the crate does, before the sender's `kill` returns. Where the crate would leave a signal to
//! its default, which ends the process, the thread lets the signal through to itself and
//! raises it again, so the process ends by that signal as it would have.
//!
//! The first registration has to come before the program starts any thread: a thread that is
//! already running would not block the signals, and one of them would end the process there.
//! After a thread has started, it is refused. Later registrations may come from any thread.
//!
//! The C library's `pthread_sigmask` and `raise`, which Rattle's `std` does not have, are
//! what lets a signal through, so a program that holds this crate is linked with an image.

use std::ffi::c_int;
use std::io;
use std::signal::{Signal, Signals};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};

/// The numbers of the signals, on x86-64 Linux.
pub mod consts {
    use std::ffi::c_int;

    /// The terminal hung up, or the process that controls this one ended.
    pub const SIGHUP: c_int = 1;
    /// An interrupt from the keyboard.
    pub const SIGINT: c_int = 2;
    /// The process is asked to end.
    pub const SIGTERM: c_int = 15;

    /// The numbers again, where the crate also has them.
    pub mod signal {
        pub use super::{SIGHUP, SIGINT, SIGTERM};
    }
}

/// The calls this crate makes to the C library.
mod c {
    use std::ffi::c_int;

    /// `SIG_UNBLOCK`: the signals of the set are let through.
    pub(super) const UNBLOCK: c_int = 1;

    /// The C library's `sigset_t`: 1024 bits, of which signal `n` is bit `n - 1`.
    #[repr(C)]
    pub(super) struct SigSet {
        pub(super) bits: [u64; 16],
    }

    unsafe extern "C" {
        /// Changes which signals the calling thread blocks, as `how` says, by those of `set`.
        /// It reads `set`, which is as large as the C library's `sigset_t`, and with no `old`
        /// it writes nothing.
        pub(super) safe fn pthread_sigmask(
            how: c_int,
            set: &SigSet,
            old: Option<&mut SigSet>,
        ) -> c_int;

        /// Sends `signal` to the calling thread. It takes a number alone, and no number makes
        /// it touch this process's memory.
        pub(super) safe fn raise(signal: c_int) -> c_int;
    }
}

/// The signals this crate reads, which are those it has numbers for.
const READ: [Signal; 3] = [Signal::Hangup, Signal::Interrupt, Signal::Terminate];

/// What a registration is known by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SigId {
    /// The signal it is for.
    signal: c_int,
    /// Its place among the registrations.
    action: usize,
}

/// What a signal does once it is read.
enum Action {
    /// The flag becomes true.
    Set(Arc<AtomicBool>),
    /// If the flag is true, the signal does what it does by default.
    DefaultIf(Arc<AtomicBool>),
}

/// The registrations, in their order, each with its signal's number.
static ACTIONS: Mutex<Vec<(c_int, Action)>> = Mutex::new(Vec::new());

/// Whether the signals are blocked and the thread that reads them runs.
static READING: Mutex<bool> = Mutex::new(false);

/// The set of the signals in [`READ`], as the C library holds one.
fn read_set() -> c::SigSet {
    let mut set = c::SigSet { bits: [0; 16] };
    for signal in READ {
        set.bits[0] |= 1 << (signal.number() - 1);
    }
    set
}

/// Does what `signal` does by default, which for the signals of [`READ`] ends the process.
fn default_action(signal: c_int) -> ! {
    // The signal is blocked in every thread, and its disposition was never changed: let through
    // to this thread and raised here, it ends the process as it would have unregistered.
    let _ = c::pthread_sigmask(c::UNBLOCK, &read_set(), None);
    let _ = c::raise(signal);
    // Not reached while the default is to end the process; the status is a shell's for it.
    std::process::exit(128 + signal)
}

/// Reads the signals as they come, and does what is registered for each.
fn watch(signals: &Signals) {
    while let Ok(signal) = signals.wait() {
        let number = signal.number().cast_signed();
        let actions = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
        let mut registered = false;
        for (_, action) in actions.iter().filter(|(of, _)| *of == number) {
            registered = true;
            match action {
                Action::Set(flag) => flag.store(true, Ordering::SeqCst),
                Action::DefaultIf(flag) => {
                    if flag.load(Ordering::SeqCst) {
                        default_action(number);
                    }
                }
            }
        }
        // A signal nobody registered is blocked only since it is read with the others.
        if !registered {
            default_action(number);
        }
    }
    // The signals cannot be read any more: this thread takes them as they were by default.
    let _ = c::pthread_sigmask(c::UNBLOCK, &read_set(), None);
}

/// Adds `action` to what `signal` does, after blocking the signals and starting the thread
/// that reads them if this is the first registration.
fn add(signal: c_int, action: Action) -> io::Result<SigId> {
    if ![consts::SIGHUP, consts::SIGINT, consts::SIGTERM].contains(&signal) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only SIGHUP, SIGINT and SIGTERM can be registered",
        ));
    }
    let mut reading = READING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut actions = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    actions.push((signal, action));
    let id = SigId {
        signal,
        action: actions.len() - 1,
    };
    drop(actions);
    if !*reading {
        match Signals::new(&READ) {
            Ok(signals) => {
                drop(std::thread::spawn(move || watch(&signals)));
                *reading = true;
            }
            Err(error) => {
                // Nothing reads the signals, so nothing is registered.
                ACTIONS.lock().unwrap_or_else(PoisonError::into_inner).pop();
                return Err(error);
            }
        }
    }
    Ok(id)
}

/// Registrations that work on a flag.
pub mod flag {
    use std::ffi::c_int;
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::{Action, SigId, add};

    /// From now on `signal` sets `flag` to true, and does not end the process.
    ///
    /// # Errors
    ///
    /// A signal other than `SIGHUP`, `SIGINT` and `SIGTERM`; a first registration that comes
    /// after the program started a thread; and what the system refuses.
    pub fn register(signal: c_int, flag: Arc<AtomicBool>) -> io::Result<SigId> {
        add(signal, Action::Set(flag))
    }

    /// From now on `signal` does what it does by default, which ends the process, if
    /// `condition` is true when it comes; what was registered for the signal before this
    /// still happens first, and what is registered after it happens only if it is false.
    ///
    /// # Errors
    ///
    /// As [`register`].
    pub fn register_conditional_default(
        signal: c_int,
        condition: Arc<AtomicBool>,
    ) -> io::Result<SigId> {
        add(signal, Action::DefaultIf(condition))
    }
}
