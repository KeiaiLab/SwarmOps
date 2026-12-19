//! The part of assert_cmd 2.2 that SwarmOps' tests call: a command that is given its standard
//! input as bytes, may have a deadline, and is run to its end for its exit status and all it
//! wrote.
//!
//! The command and its child are `swarmops-process`'s, which under Cargo are the standard
//! library's own and under Rattle the `process` shim's. So this file is the same in both
//! builds, and `crates/swarmops-cli/tests/shim_assert_cmd.rs` holds it to the crate.
//!
//! What differs from the crate: a command with a deadline looks every few milliseconds whether
//! its child has ended, where the crate waits for `SIGCHLD`, so it may see the end up to five
//! milliseconds late. It has no assertions (`assert`, `ok`, `unwrap`), no `cargo_bin`, and of
//! the builder's calls those below alone.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use swarmops_process::{Child, ExitStatus, Output, Stdio};

/// The longest a command with a deadline sleeps between two looks at its child.
const LONGEST_PAUSE: Duration = Duration::from_millis(5);

/// A program to run to its end, with its arguments, its environment, the bytes of its standard
/// input and a deadline.
#[derive(Debug)]
pub struct Command {
    /// The program, its arguments and its environment.
    process: swarmops_process::Command,
    /// What the child reads from its standard input, if anything was given.
    stdin: Option<Vec<u8>>,
    /// How long the child may run, if a deadline was set.
    timeout: Option<Duration>,
}

/// Reads `stream` to its end on a thread of its own, so that a child that fills one pipe does
/// not wait for the reader of another.
fn read<R: Read + Send + 'static>(mut stream: R) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).map(|_| bytes)
    })
}

/// What the thread `reader` read; nothing if the read failed.
fn all_read(reader: Option<JoinHandle<io::Result<Vec<u8>>>>) -> Vec<u8> {
    reader
        .and_then(|reader| reader.join().expect("the reading thread ended").ok())
        .unwrap_or_default()
}

/// How `child` ended, or none if it still runs at `deadline`.
fn wait_until(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    let mut pause = Duration::from_micros(200);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(None);
        };
        if left.is_zero() {
            return Ok(None);
        }
        thread::sleep(pause.min(left));
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

impl Command {
    /// A command that runs `program`: a path, or a name to look for in `PATH`. The child gets
    /// this process's environment and directory.
    pub fn new<S: AsRef<OsStr>>(program: S) -> Self {
        Self {
            process: swarmops_process::Command::new(program),
            stdin: None,
            timeout: None,
        }
    }

    /// Adds arguments, after those the command has.
    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.process.args(args);
        self
    }

    /// Sets a variable of the child's environment.
    pub fn env<K, V>(&mut self, key: K, val: V) -> &mut Self
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.process.env(key, val);
        self
    }

    /// Sets several variables of the child's environment.
    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.process.envs(vars);
        self
    }

    /// Leaves a variable out of the child's environment, whether this process has it or the
    /// command set it.
    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Self {
        self.process.env_remove(key);
        self
    }

    /// Gives the child `buffer` to read from its standard input, which ends after it.
    pub fn write_stdin<S>(&mut self, buffer: S) -> &mut Self
    where
        S: Into<Vec<u8>>,
    {
        self.stdin = Some(buffer.into());
        self
    }

    /// Sets how long the child may run: [`output`](Self::output) kills one that still runs
    /// then, and the status it gives is that of a process a signal ended.
    pub fn timeout(&mut self, timeout: Duration) -> &mut Self {
        self.timeout = Some(timeout);
        self
    }

    /// Runs the program to its end, and gives how it ended and what it wrote to its standard
    /// output and its standard error.
    ///
    /// The three streams are pipes. The bytes given for the standard input are written first,
    /// all of them unless the child stops reading; then the pipe is closed, as it is at once
    /// for a command that was given none. The deadline counts from the end of that writing.
    ///
    /// # Errors
    ///
    /// The error of starting the program, or of waiting for it.
    pub fn output(&mut self) -> io::Result<Output> {
        self.process.stdin(Stdio::piped());
        self.process.stdout(Stdio::piped());
        self.process.stderr(Stdio::piped());
        let mut child = self.process.spawn()?;

        let writer = self.stdin.clone().and_then(|input| {
            let mut stdin = child.stdin.take()?;
            // The pipe is closed when the thread ends, which is what ends the child's input.
            Some(thread::spawn(move || stdin.write_all(&input)))
        });
        let stdout = child.stdout.take().map(read);
        let stderr = child.stderr.take().map(read);
        if let Some(writer) = writer {
            // A child that ends without reading all of it fails the write, and that is no error.
            let _ = writer.join().expect("the writing thread ended");
        }
        // A child that was given nothing reads the end of its input.
        drop(child.stdin.take());

        let status = match self.timeout {
            Some(timeout) => {
                if let Some(status) = wait_until(&mut child, Instant::now() + timeout)? {
                    status
                } else {
                    let _ = child.kill();
                    child.wait()?
                }
            }
            None => child.wait()?,
        };
        Ok(Output {
            status,
            stdout: all_read(stdout),
            stderr: all_read(stderr),
        })
    }
}
