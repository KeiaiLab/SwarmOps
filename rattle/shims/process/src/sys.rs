//! The calls this crate makes to the C library, each behind a safe function: every `unsafe`
//! block of the crate is in this file.

use std::ffi::{c_char, c_int, c_short};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};

/// `POSIX_SPAWN_SETPGROUP`: the child joins the process group the attributes name.
const SET_GROUP: c_short = 0x02;
/// `POSIX_SPAWN_SETSIGDEF`: the child takes the default action for the signals the attributes
/// name.
const SET_DEFAULTS: c_short = 0x04;
/// `POSIX_SPAWN_SETSIGMASK`: the child blocks the signals the attributes name, and no other.
const SET_MASK: c_short = 0x08;
/// `SIGPIPE`.
const BROKEN_PIPE: c_int = 13;
/// `SIGKILL`.
const KILL: c_int = 9;
/// `WNOHANG`: `waitpid` does not wait.
const NO_WAIT: c_int = 1;

/// The C library's `sigset_t`: 1024 bits.
#[repr(C)]
struct SignalSet {
    bits: [u64; 16],
}

/// Room for the C library's `posix_spawnattr_t`, which is 336 bytes of numbers and signal sets
/// and holds no pointer.
#[repr(C)]
struct RawAttributes {
    space: [u64; 64],
}

/// Room for the C library's `posix_spawn_file_actions_t`, which is 80 bytes and holds a pointer
/// to the list of actions.
#[repr(C)]
struct RawActions {
    space: [u64; 16],
}

unsafe extern "C" {
    /// Ends this process by `SIGABRT`, which it lets through and raises. It returns to no one,
    /// and reads nothing of this process's.
    safe fn abort() -> !;

    /// Empties `set`. It writes within `set`.
    safe fn sigemptyset(set: &mut SignalSet) -> c_int;

    /// Adds `signal` to `set`, or refuses the number. It writes within `set`.
    safe fn sigaddset(set: &mut SignalSet, signal: c_int) -> c_int;

    /// Fills `attributes` with the defaults. It writes within the record, and allocates
    /// nothing.
    safe fn posix_spawnattr_init(attributes: &mut RawAttributes) -> c_int;

    /// Ends the use of `attributes`. glibc's frees nothing, as the record holds no pointer.
    safe fn posix_spawnattr_destroy(attributes: &mut RawAttributes) -> c_int;

    /// Records which of the attributes a spawn applies. It writes a number in the record.
    safe fn posix_spawnattr_setflags(attributes: &mut RawAttributes, flags: c_short) -> c_int;

    /// Records the process group of the child. It writes a number in the record.
    safe fn posix_spawnattr_setpgroup(attributes: &mut RawAttributes, group: c_int) -> c_int;

    /// Copies `mask` into the record as the signals the child blocks.
    safe fn posix_spawnattr_setsigmask(attributes: &mut RawAttributes, mask: &SignalSet) -> c_int;

    /// Copies `signals` into the record as those the child handles by default.
    safe fn posix_spawnattr_setsigdefault(
        attributes: &mut RawAttributes,
        signals: &SignalSet,
    ) -> c_int;

    /// Makes `actions` an empty list. What was in the record before is not freed.
    fn posix_spawn_file_actions_init(actions: &mut RawActions) -> c_int;

    /// Frees the list of `actions`, which an `init` has made and no `destroy` has freed yet.
    fn posix_spawn_file_actions_destroy(actions: &mut RawActions) -> c_int;

    /// Adds to the list of `actions`, which is initialized, that the child makes `to` a copy of
    /// its descriptor `from`.
    fn posix_spawn_file_actions_adddup2(actions: &mut RawActions, from: c_int, to: c_int) -> c_int;

    /// Adds to the list of `actions`, which is initialized, that the child moves to the
    /// directory `path`, a string that a zero byte ends. The list keeps a copy of the string.
    fn posix_spawn_file_actions_addchdir_np(actions: &mut RawActions, path: *const c_char)
    -> c_int;

    /// Starts `program`, looked for in `PATH` if it has no slash, in a new process whose number
    /// it writes to `pid`. `actions` is initialized; `program` and each string of `arguments`
    /// and `environment` end with a zero byte, and each of those two lists ends with a null
    /// pointer. It answers 0, or the error's number.
    fn posix_spawnp(
        pid: &mut c_int,
        program: *const c_char,
        actions: &RawActions,
        attributes: &RawAttributes,
        arguments: *const *const c_char,
        environment: *const *const c_char,
    ) -> c_int;

    /// Waits for the child `pid` to change, and writes how it did to `status`. It takes numbers
    /// and writes one `c_int`.
    safe fn waitpid(pid: c_int, status: &mut c_int, options: c_int) -> c_int;

    /// Sends `signal` to the process `pid`. It takes numbers alone.
    safe fn kill(pid: c_int, signal: c_int) -> c_int;

    /// Where the calling thread's `errno` is.
    safe fn __errno_location() -> *mut c_int;
}

/// The error the C library recorded for the call that just failed on this thread.
fn last_error() -> io::Error {
    // SAFETY: the C library gives each thread an `errno` that lives as long as the thread, and
    // only that thread writes it.
    io::Error::from_raw_os_error(unsafe { *__errno_location() })
}

/// What an answer says that is 0 or an error's number, as the `posix_spawn` family gives.
fn numbered(answer: c_int) -> io::Result<()> {
    if answer == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(answer))
    }
}

/// A string as C reads it: bytes with no zero among them, then a zero byte.
pub(super) struct Text(Vec<u8>);

impl Text {
    /// `bytes` and the zero byte that ends them.
    ///
    /// # Errors
    ///
    /// `InvalidInput` if `bytes` holds a zero byte: C would read a shorter string.
    pub(super) fn new(bytes: &[u8]) -> io::Result<Self> {
        if bytes.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "nul byte found in provided data",
            ));
        }
        let mut text = Vec::with_capacity(bytes.len() + 1);
        text.extend_from_slice(bytes);
        text.push(0);
        Ok(Self(text))
    }

    /// Where the string starts. It is good for as long as `self` is.
    fn pointer(&self) -> *const c_char {
        self.0.as_ptr().cast()
    }
}

/// The pointers to `texts`, then the null pointer that ends a list of C's.
fn list(texts: &[Text]) -> Vec<*const c_char> {
    let mut pointers: Vec<*const c_char> = texts.iter().map(Text::pointer).collect();
    pointers.push(std::ptr::null());
    pointers
}

/// What a child does to its descriptors and its directory before the program starts.
pub(super) struct Actions(RawActions);

impl Actions {
    /// No action.
    pub(super) fn new() -> io::Result<Self> {
        let mut raw = RawActions { space: [0; 16] };
        // SAFETY: the record is as large as the C library's, and holds no list to lose.
        numbered(unsafe { posix_spawn_file_actions_init(&mut raw) })?;
        Ok(Self(raw))
    }

    /// The child's descriptor `to` becomes a copy of `from`, which has to stay open in this
    /// process until the child has started.
    pub(super) fn copy(&mut self, from: &OwnedFd, to: c_int) -> io::Result<()> {
        // SAFETY: `new` initialized the record, and only `drop` destroys it.
        numbered(unsafe { posix_spawn_file_actions_adddup2(&mut self.0, from.as_raw_fd(), to) })
    }

    /// The child moves to the directory `path`.
    pub(super) fn enter(&mut self, path: &Text) -> io::Result<()> {
        // SAFETY: `new` initialized the record, and only `drop` destroys it. A zero byte ends
        // `path`, which the C library copies before it returns.
        numbered(unsafe { posix_spawn_file_actions_addchdir_np(&mut self.0, path.pointer()) })
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: `new` initialized the record, and nothing has destroyed it or will use it
        // again.
        unsafe { posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

/// What a child starts with beside its descriptors: its signals and its process group.
pub(super) struct Attributes(RawAttributes);

impl Attributes {
    /// The attributes of every child: it blocks no signal, whatever this process blocks, and
    /// `SIGPIPE`, which this process ignores, ends it as it does by default. With a `group`,
    /// the child joins that process group, or leads a new one for 0.
    pub(super) fn new(group: Option<c_int>) -> io::Result<Self> {
        let mut raw = RawAttributes { space: [0; 64] };
        numbered(posix_spawnattr_init(&mut raw))?;
        let mut attributes = Self(raw);
        let mut flags = SET_MASK | SET_DEFAULTS;
        let mut signals = SignalSet { bits: [0; 16] };
        // Neither call can fail: the set is the C library's size, and the signal exists.
        sigemptyset(&mut signals);
        numbered(posix_spawnattr_setsigmask(&mut attributes.0, &signals))?;
        sigaddset(&mut signals, BROKEN_PIPE);
        numbered(posix_spawnattr_setsigdefault(&mut attributes.0, &signals))?;
        if let Some(group) = group {
            flags |= SET_GROUP;
            numbered(posix_spawnattr_setpgroup(&mut attributes.0, group))?;
        }
        numbered(posix_spawnattr_setflags(&mut attributes.0, flags))?;
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        posix_spawnattr_destroy(&mut self.0);
    }
}

/// Starts `program` with `arguments` and `environment`, and gives the new process's number.
/// The C library looks for a `program` that has no slash in this process's `PATH`.
///
/// # Errors
///
/// The error the system gave, of an action or of the program: `NotFound` when there is no such
/// file or directory.
pub(super) fn spawn(
    program: &Text,
    arguments: &[Text],
    environment: &[Text],
    actions: &Actions,
    attributes: &Attributes,
) -> io::Result<c_int> {
    let (arguments, environment) = (list(arguments), list(environment));
    let mut pid = 0;
    // SAFETY: `actions` is initialized. A zero byte ends `program` and each string the two
    // lists point to, as `Text` holds, and a null pointer ends each list; the strings and the
    // lists live until the call returns, and it keeps none of the pointers.
    numbered(unsafe {
        posix_spawnp(
            &mut pid,
            program.pointer(),
            &actions.0,
            &attributes.0,
            arguments.as_ptr(),
            environment.as_ptr(),
        )
    })?;
    Ok(pid)
}

/// How the child `pid` ended, as the system's wait status. Without `block` it gives none while
/// the child still runs. A wait that a signal interrupts starts again.
///
/// # Errors
///
/// The error the system gave, `ECHILD` when `pid` is no child of this process to wait for.
pub(super) fn wait(pid: c_int, block: bool) -> io::Result<Option<c_int>> {
    let mut status = 0;
    loop {
        let answer = waitpid(pid, &mut status, if block { 0 } else { NO_WAIT });
        if answer == pid {
            return Ok(Some(status));
        }
        if answer == 0 {
            return Ok(None);
        }
        let error = last_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Sends `SIGKILL` to the process `pid`.
///
/// # Errors
///
/// The error the system gave.
pub(super) fn end(pid: c_int) -> io::Result<()> {
    if kill(pid, KILL) == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// Ends this process by `SIGABRT`.
pub(super) fn give_up() -> ! {
    abort()
}
