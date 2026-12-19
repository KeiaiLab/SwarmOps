//! A command: a program, its arguments and what its process starts with.

use std::collections::BTreeMap;
use std::collections::btree_map;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::OpenOptions;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::slice;

use super::child::{Child, ChildStderr, ChildStdin, ChildStdout, Output};
use super::status::ExitStatus;
use super::stdio::{Source, Stdio};
use super::sys::{self, Actions, Attributes, Text};

/// Where the C library looks for a program when the environment has no `PATH`.
const DEFAULT_PATH: &str = "/bin:/usr/bin";

/// A program to start, with its arguments, its environment, its directory and its standard
/// streams. One command can start any number of children.
pub struct Command {
    /// The program: a path, or a name to look for in `PATH`.
    program: OsString,
    /// The arguments after the program's own name.
    arguments: Vec<OsString>,
    /// Whether the child starts without this process's environment.
    clear: bool,
    /// The variables the child gets beside those, and for none the ones it does not.
    variables: BTreeMap<OsString, Option<OsString>>,
    /// The directory the child starts in, if not this process's.
    directory: Option<PathBuf>,
    /// The child's standard input, if set.
    stdin: Option<Stdio>,
    /// The child's standard output, if set.
    stdout: Option<Stdio>,
    /// The child's standard error, if set.
    stderr: Option<Stdio>,
    /// The process group the child joins, 0 for one of its own, if set.
    group: Option<i32>,
}

/// One of a child's standard streams as it starts.
struct Stream {
    /// The descriptor the child's stream is a copy of; none for this process's own.
    theirs: Option<OwnedFd>,
    /// This process's end of a new pipe.
    ours: Option<OwnedFd>,
}

/// `descriptor`, or a copy of it that is none of the numbers 0, 1 and 2: copying one of those
/// onto another in the child could overwrite one still to be copied.
fn above_standard(descriptor: OwnedFd) -> io::Result<OwnedFd> {
    let mut held = Vec::new();
    let mut descriptor = descriptor;
    while descriptor.as_raw_fd() <= 2 {
        let copy = descriptor.try_clone()?;
        held.push(descriptor);
        descriptor = copy;
    }
    Ok(descriptor)
}

/// The stream that `source` asks for. `input` says which end of a pipe the child reads.
fn stream(source: &Source, input: bool) -> io::Result<Stream> {
    let (theirs, ours) = match source {
        Source::Inherit => (None, None),
        Source::Null => {
            let null = OpenOptions::new()
                .read(input)
                .write(!input)
                .open("/dev/null")?;
            (Some(OwnedFd::from(null)), None)
        }
        Source::Piped => {
            let (reader, writer) = io::pipe()?;
            let (reader, writer) = (OwnedFd::from(reader), OwnedFd::from(writer));
            if input {
                (Some(reader), Some(writer))
            } else {
                (Some(writer), Some(reader))
            }
        }
        Source::Descriptor(descriptor) => (Some(descriptor.try_clone()?), None),
    };
    Ok(Stream {
        theirs: theirs.map(above_standard).transpose()?,
        ours,
    })
}

impl Command {
    /// A command that runs `program` with no argument, this process's environment and
    /// directory, and its standard streams.
    pub fn new<S: AsRef<OsStr>>(program: S) -> Self {
        Self {
            program: program.as_ref().to_os_string(),
            arguments: Vec::new(),
            clear: false,
            variables: BTreeMap::new(),
            directory: None,
            stdin: None,
            stdout: None,
            stderr: None,
            group: None,
        }
    }

    /// Adds one argument.
    pub fn arg<S: AsRef<OsStr>>(&mut self, argument: S) -> &mut Self {
        self.arguments.push(argument.as_ref().to_os_string());
        self
    }

    /// Adds arguments, in order.
    pub fn args<I, S>(&mut self, arguments: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for argument in arguments {
            self.arg(argument);
        }
        self
    }

    /// Gives the child the variable `key` with `value`, whatever this process has for it.
    pub fn env<K, V>(&mut self, key: K, value: V) -> &mut Self
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.variables.insert(
            key.as_ref().to_os_string(),
            Some(value.as_ref().to_os_string()),
        );
        self
    }

    /// Gives the child each of `variables`.
    pub fn envs<I, K, V>(&mut self, variables: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        for (key, value) in variables {
            self.env(key, value);
        }
        self
    }

    /// Keeps the variable `key` from the child, whether this process has it or the command
    /// gave it.
    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Self {
        if self.clear {
            self.variables.remove(key.as_ref());
        } else {
            self.variables.insert(key.as_ref().to_os_string(), None);
        }
        self
    }

    /// Keeps every variable from the child, this process's and those the command gave so far.
    pub fn env_clear(&mut self) -> &mut Self {
        self.clear = true;
        self.variables.clear();
        self
    }

    /// Starts the child in the directory `directory`.
    pub fn current_dir<P: AsRef<Path>>(&mut self, directory: P) -> &mut Self {
        self.directory = Some(directory.as_ref().to_path_buf());
        self
    }

    /// Sets the child's standard input.
    pub fn stdin<T: Into<Stdio>>(&mut self, stream: T) -> &mut Self {
        self.stdin = Some(stream.into());
        self
    }

    /// Sets the child's standard output.
    pub fn stdout<T: Into<Stdio>>(&mut self, stream: T) -> &mut Self {
        self.stdout = Some(stream.into());
        self
    }

    /// Sets the child's standard error.
    pub fn stderr<T: Into<Stdio>>(&mut self, stream: T) -> &mut Self {
        self.stderr = Some(stream.into());
        self
    }

    /// The program, as [`Command::new`] took it.
    #[must_use]
    pub fn get_program(&self) -> &OsStr {
        &self.program
    }

    /// The arguments, in order, without the program's own name.
    #[must_use]
    pub fn get_args(&self) -> CommandArgs<'_> {
        CommandArgs(self.arguments.iter())
    }

    /// The variables the command gives the child, each with its value, and those it keeps from
    /// it, each with none, in the order of their names. After [`Command::env_clear`] they are
    /// all the child has.
    #[must_use]
    pub fn get_envs(&self) -> CommandEnvs<'_> {
        CommandEnvs(self.variables.iter())
    }

    /// The directory the child starts in, if the command names one.
    #[must_use]
    pub fn get_current_dir(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    /// Starts the child. A standard stream that is not set is this process's own.
    ///
    /// # Errors
    ///
    /// The error the system gave: `NotFound` when there is no such program or directory.
    /// `InvalidInput` when the program, an argument, a variable or the directory holds a zero
    /// byte.
    pub fn spawn(&mut self) -> io::Result<Child> {
        self.start(&Source::Inherit, true)
    }

    /// Starts the child, and waits for it while reading what it writes. A standard output or
    /// error that is not set is a pipe, read into the result, and a standard input that is not
    /// set is `/dev/null`.
    ///
    /// # Errors
    ///
    /// As [`Command::spawn`], and the error of a read or of the wait.
    pub fn output(&mut self) -> io::Result<Output> {
        self.start(&Source::Piped, false)?.wait_with_output()
    }

    /// Starts the child, and waits for it to end. A standard stream that is not set is this
    /// process's own.
    ///
    /// # Errors
    ///
    /// As [`Command::spawn`], and the error of the wait.
    pub fn status(&mut self) -> io::Result<ExitStatus> {
        self.start(&Source::Inherit, true)?.wait()
    }

    /// The child's environment: this process's unless cleared, with the command's changes.
    fn environment(&self) -> BTreeMap<OsString, OsString> {
        let mut all = BTreeMap::new();
        if !self.clear {
            all.extend(std::env::vars_os());
        }
        for (key, value) in &self.variables {
            match value {
                Some(value) => all.insert(key.clone(), value.clone()),
                None => all.remove(key),
            };
        }
        all
    }

    /// The paths to try for the program, in order. One with a slash is tried as it is. A name
    /// is left to the C library, which looks in this process's `PATH`, unless the command
    /// changes the child's `PATH`: then it is each directory of that one.
    fn candidates(&self, environment: &BTreeMap<OsString, OsString>) -> Vec<PathBuf> {
        let name = Path::new(&self.program);
        let changed = self.clear || self.variables.contains_key(OsStr::new("PATH"));
        if !changed || self.program.as_bytes().contains(&b'/') {
            return vec![name.to_path_buf()];
        }
        let path = environment
            .get(OsStr::new("PATH"))
            .map_or(DEFAULT_PATH.as_bytes(), |path| path.as_bytes());
        path.split(|byte| *byte == b':')
            .map(|directory| {
                if directory.is_empty() {
                    Path::new(".").join(name)
                } else {
                    Path::new(OsStr::from_bytes(directory)).join(name)
                }
            })
            .collect()
    }

    /// Starts the child. `unset` is what an output or error stream that is not set is, and
    /// `inherit_input` whether an input that is not set is this process's, not `/dev/null`.
    fn start(&mut self, unset: &Source, inherit_input: bool) -> io::Result<Child> {
        let mut arguments = vec![Text::new(self.program.as_bytes())?];
        for argument in &self.arguments {
            arguments.push(Text::new(argument.as_bytes())?);
        }
        let environment = self.environment();
        let mut variables = Vec::with_capacity(environment.len());
        for (key, value) in &environment {
            let mut line = key.as_bytes().to_vec();
            line.push(b'=');
            line.extend_from_slice(value.as_bytes());
            variables.push(Text::new(&line)?);
        }

        let unset_input = if inherit_input {
            &Source::Inherit
        } else {
            &Source::Null
        };
        let chosen =
            |set: &Option<Stdio>, unset| stream(set.as_ref().map_or(unset, |s| &s.0), false);
        let input = stream(self.stdin.as_ref().map_or(unset_input, |s| &s.0), true)?;
        let output = chosen(&self.stdout, unset)?;
        let error = chosen(&self.stderr, unset)?;

        let mut actions = Actions::new()?;
        for (stream, number) in [(&input, 0), (&output, 1), (&error, 2)] {
            if let Some(theirs) = &stream.theirs {
                actions.copy(theirs, number)?;
            }
        }
        if let Some(directory) = &self.directory {
            actions.enter(&Text::new(directory.as_os_str().as_bytes())?)?;
        }
        let attributes = Attributes::new(self.group)?;

        // As the C library's own search does: the first directory that has the program wins,
        // and one that refuses it is remembered while the others are tried.
        let mut refused = None;
        for candidate in self.candidates(&environment) {
            let program = Text::new(candidate.as_os_str().as_bytes())?;
            match sys::spawn(&program, &arguments, &variables, &actions, &attributes) {
                Ok(pid) => {
                    return Ok(Child::of(
                        pid,
                        input.ours.map(ChildStdin::of),
                        output.ours.map(ChildStdout::of),
                        error.ours.map(ChildStderr::of),
                    ));
                }
                Err(error) => match error.kind() {
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {}
                    io::ErrorKind::PermissionDenied => refused = Some(error),
                    _ => return Err(error),
                },
            }
        }
        Err(refused.unwrap_or_else(|| io::Error::from(io::ErrorKind::NotFound)))
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(directory) = &self.directory {
            write!(f, "cd {directory:?} && ")?;
        }
        if self.clear {
            write!(f, "env -i ")?;
        } else if self.variables.values().any(Option::is_none) {
            write!(f, "env ")?;
            for (key, _) in self.variables.iter().filter(|(_, value)| value.is_none()) {
                write!(f, "-u {} ", key.to_string_lossy())?;
            }
        }
        for (key, value) in &self.variables {
            if let Some(value) = value {
                write!(f, "{}={value:?} ", key.to_string_lossy())?;
            }
        }
        write!(f, "{:?}", self.program)?;
        for argument in &self.arguments {
            write!(f, " {argument:?}")?;
        }
        Ok(())
    }
}

/// The arguments of a [`Command`], in order.
#[derive(Debug, Clone)]
pub struct CommandArgs<'a>(slice::Iter<'a, OsString>);

impl<'a> Iterator for CommandArgs<'a> {
    type Item = &'a OsStr;

    fn next(&mut self) -> Option<&'a OsStr> {
        self.0.next().map(OsString::as_os_str)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for CommandArgs<'_> {}

/// The variables a [`Command`] gives its child, each with its value, and those it keeps from
/// it, each with none.
#[derive(Debug, Clone)]
pub struct CommandEnvs<'a>(btree_map::Iter<'a, OsString, Option<OsString>>);

impl<'a> Iterator for CommandEnvs<'a> {
    type Item = (&'a OsStr, Option<&'a OsStr>);

    fn next(&mut self) -> Option<Self::Item> {
        self.0
            .next()
            .map(|(key, value)| (key.as_os_str(), value.as_deref()))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for CommandEnvs<'_> {}

/// What Unix adds to a [`Command`], as `std::os::unix::process::CommandExt` does: of that
/// trait, the one method SwarmOps calls.
pub trait CommandExt {
    /// The child joins the process group `group`, or leads a new one of its own for 0.
    fn process_group(&mut self, group: i32) -> &mut Command;
}

impl CommandExt for Command {
    fn process_group(&mut self, group: i32) -> &mut Command {
        self.group = Some(group);
        self
    }
}
