//! A started child, its pipes, and what it left.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::thread;

use super::status::ExitStatus;
use super::sys;

/// Declares one end of a pipe to a child: a type around the file that is this process's end.
macro_rules! pipe_end {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name(File);

        impl $name {
            /// The end of a pipe that `descriptor` is.
            pub(super) fn of(descriptor: OwnedFd) -> Self {
                Self(File::from(descriptor))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0.as_raw_fd())
            }
        }

        impl AsFd for $name {
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.0.as_fd()
            }
        }

        impl AsRawFd for $name {
            fn as_raw_fd(&self) -> RawFd {
                self.0.as_raw_fd()
            }
        }

        impl From<$name> for OwnedFd {
            fn from(end: $name) -> Self {
                end.0.into()
            }
        }

        impl From<OwnedFd> for $name {
            fn from(descriptor: OwnedFd) -> Self {
                Self::of(descriptor)
            }
        }
    };
}

pipe_end! {
    /// The pipe into a child's standard input. Dropping it closes it, which the child reads as
    /// the end of its input.
    ChildStdin
}

pipe_end! {
    /// The pipe out of a child's standard output.
    ChildStdout
}

pipe_end! {
    /// The pipe out of a child's standard error.
    ChildStderr
}

impl Write for ChildStdin {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Write for &ChildStdin {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&self.0).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.0).flush()
    }
}

impl Read for ChildStdout {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Read for ChildStderr {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

/// All that `pipe` gives until its writers are gone.
fn drain<R: Read>(mut pipe: R) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// What a child that has ended left: how it ended, and what it wrote to the two pipes.
#[derive(Clone, PartialEq, Eq)]
pub struct Output {
    /// How the child ended.
    pub status: ExitStatus,
    /// What it wrote to its standard output.
    pub stdout: Vec<u8>,
    /// What it wrote to its standard error.
    pub stderr: Vec<u8>,
}

/// Bytes shown as the text they are, or as numbers if they are not UTF-8.
struct Shown<'a>(&'a [u8]);

impl fmt::Debug for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match std::str::from_utf8(self.0) {
            Ok(text) => fmt::Debug::fmt(text, f),
            Err(_) => fmt::Debug::fmt(self.0, f),
        }
    }
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Output")
            .field("status", &self.status)
            .field("stdout", &Shown(&self.stdout))
            .field("stderr", &Shown(&self.stderr))
            .finish()
    }
}

/// A child process. Dropping it neither ends the child nor waits for it: the child runs on,
/// and stays in the process table after it ends until something waits for it.
pub struct Child {
    /// The child's process number.
    pid: i32,
    /// How the child ended, once a wait has seen it: its number may be another process's then.
    status: Option<ExitStatus>,
    /// The pipe into the child's standard input, if it was [`Stdio::piped`](super::Stdio::piped).
    pub stdin: Option<ChildStdin>,
    /// The pipe out of the child's standard output, if it was piped.
    pub stdout: Option<ChildStdout>,
    /// The pipe out of the child's standard error, if it was piped.
    pub stderr: Option<ChildStderr>,
}

impl Child {
    /// The child numbered `pid`, with this process's ends of its pipes.
    pub(super) fn of(
        pid: i32,
        stdin: Option<ChildStdin>,
        stdout: Option<ChildStdout>,
        stderr: Option<ChildStderr>,
    ) -> Self {
        Self {
            pid,
            status: None,
            stdin,
            stdout,
            stderr,
        }
    }

    /// The child's process number.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.pid.cast_unsigned()
    }

    /// Ends the child with `SIGKILL`. It does nothing to a child that a wait has seen end.
    ///
    /// # Errors
    ///
    /// The error the system gave.
    pub fn kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        sys::end(self.pid)
    }

    /// Closes the pipe into the child's standard input, if this still holds it, and waits for
    /// the child to end. A later call gives the same status again.
    ///
    /// # Errors
    ///
    /// The error the system gave.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        self.seen(true)?
            .ok_or_else(|| io::Error::other("the wait ended and the child had not"))
    }

    /// How the child ended, or none while it still runs. It does not wait.
    ///
    /// # Errors
    ///
    /// The error the system gave.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.seen(false)
    }

    /// The status a wait has seen already, or what a wait says now.
    fn seen(&mut self, block: bool) -> io::Result<Option<ExitStatus>> {
        if self.status.is_none() {
            self.status = sys::wait(self.pid, block)?.map(ExitStatus::of);
        }
        Ok(self.status)
    }

    /// Closes the pipe into the child's standard input, reads its two other pipes to their
    /// ends, both at once so that neither fills while the other is read, and waits for it.
    ///
    /// # Errors
    ///
    /// The error the system gave for a read or for the wait.
    pub fn wait_with_output(mut self) -> io::Result<Output> {
        drop(self.stdin.take());
        let (stdout, stderr) = match (self.stdout.take(), self.stderr.take()) {
            (None, None) => (Vec::new(), Vec::new()),
            (Some(out), None) => (drain(out)?, Vec::new()),
            (None, Some(err)) => (Vec::new(), drain(err)?),
            (Some(out), Some(err)) => {
                let other = thread::spawn(move || drain(err));
                let stdout = drain(out);
                let stderr = other
                    .join()
                    .map_err(|_| io::Error::other("the thread that read stderr panicked"))?;
                (stdout?, stderr?)
            }
        };
        let status = self.wait()?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }
}

impl fmt::Debug for Child {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Child")
            .field("stdin", &self.stdin)
            .field("stdout", &self.stdout)
            .field("stderr", &self.stderr)
            .finish_non_exhaustive()
    }
}
