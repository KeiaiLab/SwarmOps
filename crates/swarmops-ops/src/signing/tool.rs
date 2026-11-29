//! The user's `ssh-keygen` or `gpg`, run to sign a payload and to check a signature (M42), after
//! the curl runner of `auth login`: the binary by an absolute path in a variable, else the first
//! on `PATH`; a cleared environment and a short kept list; the input on stdin; a bounded read of
//! stdout; stderr dropped; the working directory the temp directory.
//!
//! ```text
//!   sign    ssh-keygen -Y sign   -n git -f <key file>                       payload on stdin, armor on stdout
//!   verify  ssh-keygen -Y verify -n git -f <allowed> -I swarmops -s <sig>   payload on stdin, exit 0 is good
//!
//!   sign    gpg --batch --no-tty -bsau <fingerprint>                        payload on stdin, armor on stdout
//!   verify  gpg --batch --no-tty --no-auto-key-locate --no-auto-key-retrieve
//!               --status-fd=1 --verify <sig> -                              payload on stdin, status lines on stdout
//! ```
//!
//! An OpenPGP verify is read by the tool's status lines ([`super::gpgstatus`]), and is good only
//! when the tool exits 0 and the lines say one good signature. The keyring is the host's
//! (`HOME` and `GNUPGHOME` are kept for it); no key is imported and none is fetched. `gpg` starts
//! an agent of its own when none runs, which leaves its session; a run does not wait for it, and
//! whatever of the run's group is left when the tool has ended is killed with it, an agent
//! included if it stayed in the group, which the next run starts again: no signing depends on
//! the agent a run left behind.
//!
//! SwarmOps reads no private key. The public half of the configured key is the file
//! `SWARMOPS_SIGNING_KEY` names when it is one line `<type> <base64> [comment]`, else the file of
//! the same path with `.pub` added ([`public_half`]); the tool is given the path as it stands,
//! so a private key file works, and so does a public one whose private half an agent holds. No
//! prompt is supported: a key that needs a passphrase is used through an agent.
//!
//! A run is bounded: it is polled and killed past `sign_wait` or `verify_wait` of the
//! [`SignerEnv`], with its process group, and what it printed is read to at most
//! [`MAX_SIGNATURE_BYTES`] and one byte more, which is a failure.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use swarmops_api::{ErrorCode, OpError};

use super::gpgstatus::{self, Verdict};
use super::sshsig::{Armor, PublicKey};
use crate::serve::refused;

/// The variable that names the `ssh-keygen` to run, by an absolute path; else the first on
/// `PATH`.
pub const SSH_KEYGEN_ENV: &str = "SWARMOPS_SSH_KEYGEN";

/// The variable that names the `gpg` to run, by an absolute path; else the first on `PATH`.
pub const GPG_ENV: &str = "SWARMOPS_GPG";

/// The variable that names the key to sign with, by an absolute path.
pub const SIGNING_KEY_ENV: &str = "SWARMOPS_SIGNING_KEY";

/// The most bytes read of what a run prints: one more is a failure.
pub const MAX_SIGNATURE_BYTES: usize = 64 * 1024;

/// How long a sign runs before it is killed, by default.
pub const SIGN_WAIT: Duration = Duration::from_secs(120);

/// How long a verify runs before it is killed, by default.
pub const VERIFY_WAIT: Duration = Duration::from_secs(10);

/// The most bytes read of a public half, either file.
const MAX_PUBLIC_HALF_BYTES: u64 = 16 * 1024;

/// How often a run is looked at to see whether it has ended.
const POLL: Duration = Duration::from_millis(5);

/// How long what a run printed is waited for once its process group is gone: a helper that left
/// the group and holds the pipe does not hold the run.
const GRACE: Duration = Duration::from_secs(2);

/// The namespace a commit's signature is made and checked in.
const NAMESPACE: &str = "git";

/// The signer the allowed signers' line names, which a verify asks for.
const PRINCIPAL: &str = "swarmops";

/// The program's name on `PATH`.
const SSH_KEYGEN: &str = "ssh-keygen";

/// `gpg`'s name on `PATH`.
const GPG: &str = "gpg";

/// The variable an agent's socket is named in, which a run of `ssh-keygen` keeps.
const SSH_AUTH_SOCK: &str = "SSH_AUTH_SOCK";

/// The variables [`SignerEnv`] reads.
const READ: [&str; 7] = [
    SSH_KEYGEN_ENV,
    GPG_ENV,
    SIGNING_KEY_ENV,
    "PATH",
    SSH_AUTH_SOCK,
    "HOME",
    "GNUPGHOME",
];

/// The variables a run of `ssh-keygen` keeps, of those it reads: the agent's socket alone.
const KEPT_SSH: [&str; 1] = [SSH_AUTH_SOCK];

/// The variables a run of `gpg` keeps, of those it reads: the ones that name its keyring.
const KEPT_GPG: [&str; 2] = ["HOME", "GNUPGHOME"];

/// The program a [`Tool`] runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    /// OpenSSH's `ssh-keygen`.
    SshKeygen,
    /// GnuPG's `gpg`.
    Gpg,
}

impl Program {
    /// Its name on `PATH`.
    fn name(self) -> &'static str {
        match self {
            Program::SshKeygen => SSH_KEYGEN,
            Program::Gpg => GPG,
        }
    }

    /// The variable that names it.
    fn variable(self) -> &'static str {
        match self {
            Program::SshKeygen => SSH_KEYGEN_ENV,
            Program::Gpg => GPG_ENV,
        }
    }

    /// The variables a run of it keeps.
    fn kept(self) -> &'static [&'static str] {
        match self {
            Program::SshKeygen => &KEPT_SSH,
            Program::Gpg => &KEPT_GPG,
        }
    }
}

/// The variables the signer reads, once, when the operations are built.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SignerEnv {
    /// The variables it read: [`SSH_KEYGEN_ENV`], [`GPG_ENV`], [`SIGNING_KEY_ENV`], `PATH`,
    /// `SSH_AUTH_SOCK`, `HOME`, `GNUPGHOME`.
    vars: BTreeMap<String, OsString>,
    /// How long a sign runs before it is killed.
    pub sign_wait: Duration,
    /// How long a verify runs before it is killed.
    pub verify_wait: Duration,
}

impl SignerEnv {
    /// The variables `get` gives.
    pub fn read(get: impl Fn(&str) -> Option<OsString>) -> SignerEnv {
        let vars = READ
            .iter()
            .filter_map(|name| get(name).map(|value| ((*name).to_owned(), value)))
            .collect();
        SignerEnv {
            vars,
            sign_wait: SIGN_WAIT,
            verify_wait: VERIFY_WAIT,
        }
    }

    /// The variables of this process.
    pub fn process() -> SignerEnv {
        SignerEnv::read(crate::auth::process_env)
    }

    /// The same with the variable `name` set to `value`.
    #[must_use]
    pub fn with_var(mut self, name: &str, value: impl Into<OsString>) -> SignerEnv {
        self.vars.insert(name.to_owned(), value.into());
        self
    }

    /// The same with another bound for a sign.
    #[must_use]
    pub fn with_sign_wait(mut self, wait: Duration) -> SignerEnv {
        self.sign_wait = wait;
        self
    }

    /// The same with another bound for a verify.
    #[must_use]
    pub fn with_verify_wait(mut self, wait: Duration) -> SignerEnv {
        self.verify_wait = wait;
        self
    }

    /// The variable `name`, as read.
    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.vars.get(name).map(OsString::as_os_str)
    }
}

/// The host's `ssh-keygen` or `gpg`, and the environment its runs get.
#[derive(Debug)]
pub struct Tool {
    /// Which program.
    program: Program,
    /// The program.
    binary: PathBuf,
    /// The kept variables the caller has set.
    env: Vec<(&'static str, OsString)>,
    /// How long a sign runs.
    sign_wait: Duration,
    /// How long a verify runs.
    verify_wait: Duration,
}

impl Tool {
    /// The `ssh-keygen` `env` names: [`SSH_KEYGEN_ENV`]'s absolute path when set, else the first
    /// one on `PATH`. `E_INVALID_ARG` (`details.reason` `signer_tool_missing`) when there is
    /// none.
    pub fn find(env: &SignerEnv) -> Result<Tool, OpError> {
        Tool::find_program(Program::SshKeygen, env)
    }

    /// The `gpg` `env` names: [`GPG_ENV`]'s absolute path when set, else the first one on
    /// `PATH`. `E_INVALID_ARG` (`details.reason` `signer_tool_missing`) when there is none.
    pub fn find_gpg(env: &SignerEnv) -> Result<Tool, OpError> {
        Tool::find_program(Program::Gpg, env)
    }

    /// The `program` `env` names, as [`Tool::find`] says.
    fn find_program(program: Program, env: &SignerEnv) -> Result<Tool, OpError> {
        let name = program.name();
        let variable = program.variable();
        let binary = match env.var(variable).filter(|named| !named.is_empty()) {
            Some(named) => {
                let named = PathBuf::from(named);
                (named.is_absolute() && named.is_file()).then_some(named)
            }
            None => env.var("PATH").and_then(|path| {
                std::env::split_paths(path)
                    .map(|dir| dir.join(name))
                    .find(|candidate| candidate.is_file())
            }),
        };
        let Some(binary) = binary else {
            return Err(missing(
                program,
                &format!(
                    "signing runs {name}, and there is none: {variable} names no file by an \
                     absolute path, or no directory of PATH holds one"
                ),
            ));
        };
        let kept = program
            .kept()
            .iter()
            .filter_map(|name| env.var(name).map(|value| (*name, value.to_owned())));
        Ok(Tool {
            program,
            binary,
            env: kept.collect(),
            sign_wait: env.sign_wait,
            verify_wait: env.verify_wait,
        })
    }

    /// The program's path.
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// The armor `gpg -bsau <fingerprint>` prints for `payload`: a detached, armored signature
    /// by the key of that fingerprint. `E_POLICY_DENIED` `signing_failed` for an exit other than
    /// 0, a run past its bound, or more than [`MAX_SIGNATURE_BYTES`] printed. Whether what it
    /// printed is a signature, and the key's, is the caller's to check ([`Tool::verify_openpgp`]).
    pub fn sign_openpgp(&self, fingerprint: &str, payload: &[u8]) -> Result<Vec<u8>, OpError> {
        let args = [
            OsStr::new("--batch"),
            OsStr::new("--no-tty"),
            OsStr::new("-bsau"),
            OsStr::new(fingerprint),
        ];
        self.printed_by_a_sign(&args, payload)
    }

    /// What `gpg --verify` says of `armor` over `payload`, by its status lines
    /// ([`gpgstatus::read`]). An armor that is no OpenPGP signature's is `Bad` and no tool is
    /// run. The verdict is `Good` only when the tool also exited 0. `E_POLICY_DENIED`
    /// `signing_failed` for a run past its bound, or more than [`MAX_SIGNATURE_BYTES`] printed.
    pub fn verify_openpgp(&self, armor: &[u8], payload: &[u8]) -> Result<Verdict, OpError> {
        // 1. Only an armor of a signature is given to the tool.
        if !is_openpgp_armor(armor) {
            return Ok(gpgstatus::read(b""));
        }

        // 2. The tool takes the signature as a file, in a directory of this run's own.
        let not_written = |e: io::Error| {
            let why = format!("cannot write the file {GPG} checks a signature from: {e}");
            OpError::new(ErrorCode::Io, why)
        };
        let dir = tempfile::Builder::new()
            .prefix("swarmops-verify-")
            .tempdir()
            .map_err(not_written)?;
        let signature = dir.path().join("sig");
        std::fs::write(&signature, armor).map_err(not_written)?;

        // 3. The status lines are on stdout; the keyring is the host's, and nothing is fetched.
        let args = [
            OsStr::new("--batch"),
            OsStr::new("--no-tty"),
            OsStr::new("--no-auto-key-locate"),
            OsStr::new("--no-auto-key-retrieve"),
            OsStr::new("--status-fd=1"),
            OsStr::new("--verify"),
            signature.as_os_str(),
            OsStr::new("-"),
        ];
        let run = self.run(&args, payload, self.verify_wait)?;
        let Some(status) = run.status else {
            let why = "ran past its bound and was killed";
            return Err(failed_by(self.program, "verify", None, true, why));
        };
        if run.stdout.len() > MAX_SIGNATURE_BYTES {
            let why = "printed more than a check may hold";
            return Err(failed_by(self.program, "verify", status.code(), false, why));
        }
        let mut verdict = gpgstatus::read(&run.stdout);
        if !status.success() && verdict.outcome == gpgstatus::Outcome::Good {
            verdict.outcome = gpgstatus::Outcome::Bad;
        }
        Ok(verdict)
    }

    /// What a sign run with `args` over `payload` printed, or the failure it ended in.
    fn printed_by_a_sign(&self, args: &[&OsStr], payload: &[u8]) -> Result<Vec<u8>, OpError> {
        let program = self.program;
        let run = self.run(args, payload, self.sign_wait)?;
        let Some(status) = run.status else {
            let why = "ran past its bound and was killed";
            return Err(failed_by(program, "sign", None, true, why));
        };
        if !status.success() {
            return Err(failed_by(
                program,
                "sign",
                status.code(),
                false,
                "did not sign",
            ));
        }
        if run.stdout.len() > MAX_SIGNATURE_BYTES {
            let why = "printed more than a signature may hold";
            return Err(failed_by(program, "sign", status.code(), false, why));
        }
        Ok(run.stdout)
    }

    /// The armor `ssh-keygen -Y sign` prints for `payload`, signed with the key file `key`:
    /// `E_POLICY_DENIED` `signing_failed` for an exit other than 0, a run past its bound, or
    /// more than [`MAX_SIGNATURE_BYTES`] printed.
    pub fn sign(&self, key: &Path, payload: &[u8]) -> Result<Vec<u8>, OpError> {
        let args = [
            OsStr::new("-Y"),
            OsStr::new("sign"),
            OsStr::new("-n"),
            OsStr::new(NAMESPACE),
            OsStr::new("-f"),
            key.as_os_str(),
        ];
        self.printed_by_a_sign(&args, payload)
    }

    /// Whether `ssh-keygen -Y verify` says `armor` is a good signature of `payload` by the key
    /// the armor names, namespace `git`. An armor that names no key is not good. `E_POLICY_DENIED`
    /// `signing_failed` for a run past its bound.
    pub fn verify(&self, armor: &[u8], payload: &[u8]) -> Result<bool, OpError> {
        // 1. The one key the signature names is the one allowed; an armor that names none is
        // no signature, and no tool is run for it.
        let Some(read) = Armor::read(armor) else {
            return Ok(false);
        };

        // 2. The tool takes the signature and the allowed signers as files, in a directory of
        // this run's own, which goes with it.
        let not_written = |e: io::Error| {
            let why = format!("cannot write the files {SSH_KEYGEN} checks a signature with: {e}");
            OpError::new(ErrorCode::Io, why)
        };
        let dir = tempfile::Builder::new()
            .prefix("swarmops-verify-")
            .tempdir()
            .map_err(not_written)?;
        let (allowed, signature) = (dir.path().join("allowed"), dir.path().join("sig"));
        let line = format!("{PRINCIPAL} namespaces=\"{NAMESPACE}\" {}\n", read.key);
        std::fs::write(&allowed, line).map_err(not_written)?;
        std::fs::write(&signature, armor).map_err(not_written)?;

        // 3. Exit 0 is good; another end is not, and a run past its bound is a failure.
        let args = [
            OsStr::new("-Y"),
            OsStr::new("verify"),
            OsStr::new("-n"),
            OsStr::new(NAMESPACE),
            OsStr::new("-f"),
            allowed.as_os_str(),
            OsStr::new("-I"),
            OsStr::new(PRINCIPAL),
            OsStr::new("-s"),
            signature.as_os_str(),
        ];
        let Some(status) = self.run(&args, payload, self.verify_wait)?.status else {
            let why = "ran past its bound and was killed";
            return Err(failed("verify", None, true, why));
        };
        Ok(status.success())
    }

    /// One run of the tool with `args`, `payload` on its stdin and no more than `wait` to end:
    /// how it ended (`None` when it was killed for its time), and what it printed, of which no
    /// more than one byte over [`MAX_SIGNATURE_BYTES`] is kept.
    fn run(&self, args: &[&OsStr], payload: &[u8], wait: Duration) -> Result<Run, OpError> {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        own_group(&mut command);
        let mut child = command.spawn().map_err(|e| {
            missing(
                self.program,
                &format!("cannot run {}: {e}", self.program.name()),
            )
        })?;

        // 1. The payload goes in, and the answer comes out, on threads of their own: a tool
        // that reads none of it, or prints without end, is still looked at on time.
        let writer = child.stdin.take().map(|mut stdin| {
            let payload = payload.to_vec();
            thread::spawn(move || {
                let _ = stdin.write_all(&payload);
            })
        });
        let reader = child.stdout.take().map(|mut stdout| {
            let (sender, receiver) = mpsc::channel();
            thread::spawn(move || {
                let mut kept = Vec::new();
                let most = u64::try_from(MAX_SIGNATURE_BYTES).unwrap_or(u64::MAX);
                let _ = (&mut stdout).take(most + 1).read_to_end(&mut kept);
                let _ = sender.send(kept);
                let _ = io::copy(&mut stdout, &mut io::sink());
            });
            receiver
        });

        // 2. Until it ends, or its bound does.
        let deadline = Instant::now() + wait;
        // It is looked at without being reaped, so that its pid, and its group's id, stay its
        // own while the group is killed: the group goes when the run ends either way, with a
        // helper that holds a pipe.
        let ended = loop {
            match exited(&mut child) {
                Ok(true) => break Some(true),
                Ok(false) if Instant::now() < deadline => thread::sleep(POLL),
                Ok(false) => break Some(false),
                Err(e) => {
                    kill(&mut child);
                    let _ = child.wait();
                    let why = format!("cannot wait for {}: {e}", self.program.name());
                    return Err(missing(self.program, &why));
                }
            }
        };
        kill(&mut child);
        let waited = child.wait().ok();
        let status = if ended == Some(true) { waited } else { None };

        // 3. What it printed, once the end of the group has closed the pipe; a helper that left
        // the group and holds it is given a moment and then left, with its thread.
        drop(writer);
        let stdout = reader
            .and_then(|receiver| receiver.recv_timeout(GRACE).ok())
            .unwrap_or_default();
        Ok(Run { status, stdout })
    }
}

/// The key `env` names to sign with and its public half: the file when it is one line
/// `<type> <base64> [comment]`, else the file beside it with `.pub` added, at most 16 KiB
/// either. `E_POLICY_DENIED` `signing_key_unset` when the variable names no key file by an
/// absolute path, or no public half is there.
pub fn public_half(env: &SignerEnv) -> Result<(PathBuf, PublicKey), OpError> {
    let Some(named) = env.var(SIGNING_KEY_ENV).filter(|named| !named.is_empty()) else {
        return Err(key_unset());
    };
    let path = PathBuf::from(named);
    if !path.is_absolute() {
        return Err(key_unset());
    }
    let mut beside = path.clone().into_os_string();
    beside.push(".pub");
    for candidate in [path.clone(), PathBuf::from(beside)] {
        if let Some(key) = read_public(&candidate) {
            return Ok((path, key));
        }
    }
    Err(key_unset())
}

/// The public key the file `path` holds as its one line, or `None` if it is no regular file,
/// is over 16 KiB, or holds anything else.
fn read_public(path: &Path) -> Option<PublicKey> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_PUBLIC_HALF_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > MAX_PUBLIC_HALF_BYTES {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(&text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.contains(['\n', '\r']) {
        return None;
    }
    PublicKey::parse_line(line)
}

/// How a run of the tool ended.
struct Run {
    /// Its exit status, or `None` if it was killed for running past its bound.
    status: Option<ExitStatus>,
    /// What it printed: at most [`MAX_SIGNATURE_BYTES`] and one byte more.
    stdout: Vec<u8>,
}

/// Whether `child` has exited, looked at without reaping it: its pid, and so its group's id,
/// stays its own until the caller waits for it.
#[cfg(unix)]
fn exited(child: &mut Child) -> io::Result<bool> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let how = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    Ok(waitid(WaitId::Pid(Pid::from_child(child)), how)?.is_some())
}

/// Whether `child` has exited.
#[cfg(not(unix))]
fn exited(child: &mut Child) -> io::Result<bool> {
    Ok(child.try_wait()?.is_some())
}

/// Starts the command in a process group of its own, so that a kill takes what it started.
#[cfg(unix)]
fn own_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

/// Windows: no process group; only the child is killed.
#[cfg(not(unix))]
fn own_group(_command: &mut Command) {}

/// Kills `child`'s process group, which it leads, with every process in it, and `child` itself
/// should it have left the group. `child` has not been waited for, so its pid is its own still.
#[cfg(unix)]
fn kill(child: &mut Child) {
    use rustix::process::{Pid, Signal};
    let _ = rustix::process::kill_process_group(Pid::from_child(child), Signal::KILL);
    let _ = child.kill();
}

/// Kills `child` alone: Windows has no process group to kill.
#[cfg(not(unix))]
fn kill(child: &mut Child) {
    let _ = child.kill();
}

/// `E_INVALID_ARG` `signer_tool_missing`: `why`.
fn missing(program: Program, why: &str) -> OpError {
    let (name, variable) = (program.name(), program.variable());
    let package = match program {
        Program::SshKeygen => "OpenSSH's",
        Program::Gpg => "GnuPG's",
    };
    let hint = format!("install {package} {name}, or name it by an absolute path in {variable}");
    let mut error = refused(ErrorCode::InvalidArg, "signer_tool_missing", why).with_hint(hint);
    error.details.insert("tool".to_owned(), name.into());
    error
}

/// Whether `armor` is the armor of a detached OpenPGP signature: its first line is the marker of
/// one, and its last is the marker's end. Nothing of its packets is read.
pub(super) fn is_openpgp_armor(armor: &[u8]) -> bool {
    let text = armor.strip_suffix(b"\n").unwrap_or(armor);
    let text = text.strip_suffix(b"\r").unwrap_or(text);
    text.starts_with(b"-----BEGIN PGP SIGNATURE-----")
        && text.ends_with(b"-----END PGP SIGNATURE-----")
}

/// `E_POLICY_DENIED` `signing_key_unset`: no key to sign with is named, or no public half of it
/// is there.
fn key_unset() -> OpError {
    refused(
        ErrorCode::PolicyDenied,
        "signing_key_unset",
        format!(
            "{SIGNING_KEY_ENV} names no key file by an absolute path, or no public half is in \
             it or beside it as <file>.pub"
        ),
    )
    .with_hint(format!(
        "set {SIGNING_KEY_ENV} to the absolute path of your key file"
    ))
}

/// `E_POLICY_DENIED` `signing_failed`: the tool, in `mode` (`sign` or `verify`), `why`: it ended
/// with `exit` (`None` when a signal ended it, or it did not end), and `timed_out` says whether
/// it was killed for its time.
pub(crate) fn failed(mode: &str, exit: Option<i32>, timed_out: bool, why: &str) -> OpError {
    failed_by(Program::SshKeygen, mode, exit, timed_out, why)
}

/// [`failed`] of the OpenPGP tool (`gpg`).
pub(crate) fn failed_gpg(mode: &str, exit: Option<i32>, timed_out: bool, why: &str) -> OpError {
    failed_by(Program::Gpg, mode, exit, timed_out, why)
}

/// [`failed`] of `program`.
fn failed_by(
    program: Program,
    mode: &str,
    exit: Option<i32>,
    timed_out: bool,
    why: &str,
) -> OpError {
    let name = program.name();
    let (command, hint) = match program {
        Program::SshKeygen => (
            format!("{name} -Y {mode}"),
            format!(
                "run {name} -Y {mode} by hand with the same key; a key with a passphrase needs an \
                 agent"
            ),
        ),
        Program::Gpg => (
            format!("{name} {mode}"),
            format!(
                "run {name} by hand to {mode} with the same key; a key with a passphrase needs \
                 gpg-agent to hold it"
            ),
        ),
    };
    let mut error = refused(
        ErrorCode::PolicyDenied,
        "signing_failed",
        format!("{command} {why}"),
    )
    .with_hint(hint);
    error.details.insert("tool".to_owned(), name.into());
    error.details.insert("exit".to_owned(), exit.into());
    error
        .details
        .insert("timed_out".to_owned(), timed_out.into());
    error
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;
    use std::time::Duration;

    use swarmops_api::{ErrorCode, OpError};
    use swarmops_testkit::signer::{FakeSigner, public_key};

    use super::{
        MAX_SIGNATURE_BYTES, SIGNING_KEY_ENV, SSH_KEYGEN_ENV, SignerEnv, Tool, public_half,
    };
    use crate::signing::sshsig::{Armor, PublicKey};

    /// The environment that names the stand-in.
    fn env_of(signer: &FakeSigner) -> SignerEnv {
        SignerEnv::read(|_| None).with_var(SSH_KEYGEN_ENV, signer.path())
    }

    /// `error` has code `code` and `details.reason` `reason`.
    fn assert_reason(error: &OpError, code: ErrorCode, reason: &str) {
        assert_eq!(error.code, code.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], reason, "{error:?}");
    }

    /// A file at `dir/name` with `text`, made executable.
    fn program(dir: &Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        path
    }

    #[test]
    fn the_tool_is_the_one_named_else_the_first_on_the_path() {
        let (first, second, named) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let on_path = program(first.path(), "ssh-keygen");
        program(second.path(), "ssh-keygen");
        let other = program(named.path(), "mine");
        let path = std::env::join_paths([first.path(), second.path()]).unwrap();
        let env = SignerEnv::read(|_| None).with_var("PATH", path);

        // 1. No variable: the first on PATH, a directory without one skipped.
        assert_eq!(Tool::find(&env).unwrap().binary(), on_path);
        let empty = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([empty.path(), second.path()]).unwrap();
        let skipped = Tool::find(&SignerEnv::read(|_| None).with_var("PATH", path)).unwrap();
        assert_eq!(skipped.binary(), second.path().join("ssh-keygen"));

        // 2. The variable, by an absolute path: that file, whatever PATH holds.
        let named_env = env.clone().with_var(SSH_KEYGEN_ENV, &other);
        assert_eq!(Tool::find(&named_env).unwrap().binary(), other);

        // 3. A variable that names no file, or one by a relative path, or one that is empty:
        // not the first on PATH, which is not what was asked for; empty is not set.
        for value in [named.path().join("none"), "mine".into()] {
            let bad = env.clone().with_var(SSH_KEYGEN_ENV, value);
            let error = Tool::find(&bad).unwrap_err();
            assert_reason(&error, ErrorCode::InvalidArg, "signer_tool_missing");
        }
        let empty = env.clone().with_var(SSH_KEYGEN_ENV, "");
        assert_eq!(Tool::find(&empty).unwrap().binary(), on_path);

        // 4. Neither: missing, naming the tool and the variable.
        let none = SignerEnv::read(|_| None);
        let error = Tool::find(&none).unwrap_err();
        assert_reason(&error, ErrorCode::InvalidArg, "signer_tool_missing");
        assert_eq!(error.details["tool"], "ssh-keygen", "{error:?}");
        assert!(
            error.hint.as_deref().unwrap().contains(SSH_KEYGEN_ENV),
            "{error:?}"
        );
    }

    #[test]
    fn a_run_gets_only_the_kept_variables_and_the_payload_on_stdin() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        let env = SignerEnv::read(|name| Some(OsString::from(format!("<{name}>"))))
            .with_var(SSH_KEYGEN_ENV, signer.path())
            .with_var("SSH_AUTH_SOCK", "/run/agent");
        let tool = Tool::find(&env).unwrap();

        // 1. A sign: its arguments, its stdin, its variables.
        let armor = tool.sign(&key, b"the payload\n\0bytes").unwrap();
        assert!(Armor::read(&armor).is_some(), "{armor:?}");
        let calls = signer.calls();
        assert_eq!(calls.len(), 1);
        let args = ["-Y", "sign", "-n", "git", "-f", key.to_str().unwrap()];
        assert_eq!(calls[0].args, args);
        assert_eq!(calls[0].stdin, b"the payload\n\0bytes");
        let mut names = calls[0].env.clone();
        names.retain(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&name.as_str()));
        assert_eq!(names, ["SSH_AUTH_SOCK"], "only the kept variable");

        // 2. A verify: the same environment, and the payload on stdin.
        assert!(tool.verify(&armor, b"the payload\n\0bytes").unwrap());
        let calls = signer.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].stdin, b"the payload\n\0bytes");
        assert_eq!(calls[1].args[..4], ["-Y", "verify", "-n", "git"]);
        assert_eq!(calls[1].args[6..8], ["-I", "swarmops"]);
        assert_eq!(calls[1].args[4], "-f");
        assert_eq!(calls[1].args[8], "-s");
        let mut names = calls[1].env.clone();
        names.retain(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&name.as_str()));
        assert_eq!(names, ["SSH_AUTH_SOCK"], "only the kept variable");

        // 3. A changed payload, and a signature of another key, are not good.
        assert!(!tool.verify(&armor, b"another payload").unwrap());
        let forged = signer.sign(&signer.key("b"), b"the payload\n\0bytes");
        assert!(
            tool.verify(&forged, b"the payload\n\0bytes").unwrap(),
            "its own key's"
        );
        assert!(!tool.verify(b"not an armor", b"x").unwrap());

        // 4. The tool sees the one key the signature names: `b`'s allowed line is not `a`'s.
        let key_a = Armor::read(&armor).unwrap().key;
        let key_b = Armor::read(&forged).unwrap().key;
        assert_ne!(key_a, key_b);
    }

    #[test]
    fn the_public_half_is_the_file_s_or_its_pub_s() {
        let dir = tempfile::tempdir().unwrap();
        let env = |path: &Path| SignerEnv::read(|_| None).with_var(SIGNING_KEY_ENV, path);
        let public = public_key("a");
        let unset = |env: &SignerEnv| {
            let error = public_half(env).unwrap_err();
            assert_reason(&error, ErrorCode::PolicyDenied, "signing_key_unset");
            assert!(
                error.hint.as_deref().unwrap().contains(SIGNING_KEY_ENV),
                "{error:?}"
            );
        };

        // 1. A file of one line: it is the public half, a comment after it allowed.
        let direct = dir.path().join("direct");
        std::fs::write(&direct, format!("{public} ada@host\n")).unwrap();
        let (path, key) = public_half(&env(&direct)).unwrap();
        assert_eq!(
            (path.as_path(), key.to_string()),
            (direct.as_path(), public.clone())
        );

        // 2. A private key, which is no such line: the file beside it, `.pub` added; the
        // private file is given to the tool as it stands.
        let private = dir.path().join("id");
        std::fs::write(
            &private,
            "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n",
        )
        .unwrap();
        unset(&env(&private));
        std::fs::write(dir.path().join("id.pub"), format!("{public}\n")).unwrap();
        let (path, key) = public_half(&env(&private)).unwrap();
        assert_eq!(
            (path.as_path(), key.to_string()),
            (private.as_path(), public.clone())
        );

        // 3. The file itself wins over a `.pub` beside it.
        std::fs::write(
            dir.path().join("direct.pub"),
            format!("{}\n", public_key("b")),
        )
        .unwrap();
        assert_eq!(public_half(&env(&direct)).unwrap().1.to_string(), public);

        // 4. Neither: no file, a line that is no key, two lines, a file over 16 KiB.
        unset(&env(&dir.path().join("none")));
        let bad = dir.path().join("bad");
        std::fs::write(&bad, "ssh-ed25519\n").unwrap();
        unset(&env(&bad));
        std::fs::write(&bad, format!("{public}\n{public}\n")).unwrap();
        unset(&env(&bad));
        std::fs::write(&bad, format!("{public} {}\n", "c".repeat(16 * 1024))).unwrap();
        unset(&env(&bad));
        std::fs::write(
            dir.path().join("bad.pub"),
            format!("{public} {}\n", "c".repeat(16 * 1024)),
        )
        .unwrap();
        unset(&env(&bad));
        let fits = dir.path().join("fits");
        std::fs::write(
            &fits,
            format!("{public} {}\n", "c".repeat(16 * 1024 - public.len() - 2)),
        )
        .unwrap();
        assert!(
            public_half(&env(&fits)).is_ok(),
            "16 KiB, with its line break, is read"
        );

        // 5. The variable: unset, empty, a relative path, a directory.
        unset(&SignerEnv::read(|_| None));
        unset(&env(Path::new("")));
        unset(&env(Path::new("direct")));
        unset(&env(dir.path()));
        PublicKey::parse(&public).unwrap();
    }

    #[test]
    fn an_answer_over_the_bound_is_a_failure() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        let tool = Tool::find(&env_of(&signer)).unwrap();

        // 1. Exactly the bound is read whole; one byte more is a failure.
        signer.print(&vec![b'x'; MAX_SIGNATURE_BYTES]);
        assert_eq!(tool.sign(&key, b"p").unwrap().len(), MAX_SIGNATURE_BYTES);
        signer.print(&vec![b'x'; MAX_SIGNATURE_BYTES + 1]);
        let error = tool.sign(&key, b"p").unwrap_err();
        assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
        assert_eq!(error.details["tool"], "ssh-keygen", "{error:?}");
        assert_eq!(error.details["timed_out"], false, "{error:?}");

        // 2. A tool that ends with another code than 0 is a failure, with its code.
        signer.fail(3);
        let error = tool.sign(&key, b"p").unwrap_err();
        assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
        assert_eq!(error.details["exit"], 3, "{error:?}");
        assert!(!error.retryable, "{error:?}");
        assert!(
            error.hint.as_deref().unwrap().contains("-Y sign"),
            "{error:?}"
        );
    }

    /// A tool that exits 0 and leaves a helper holding its pipes is answered when it exits: the
    /// run does not wait for the helper. The bound here is far above what a run takes, so a hang
    /// is a failure, not a slow pass.
    #[test]
    fn a_helper_left_holding_the_pipes_does_not_hold_the_run() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        let tool = Tool::find(&env_of(&signer)).unwrap();
        let (sign_tx, sign_rx) = std::sync::mpsc::channel();
        let (verify_tx, verify_rx) = std::sync::mpsc::channel();
        let big = vec![b'p'; 1 << 20];

        // 1. A sign whose helper holds stdout, and a payload larger than a pipe.
        signer.leak();
        let (tool, sign_key) = (std::sync::Arc::new(tool), key.clone());
        let signing = std::sync::Arc::clone(&tool);
        let payload = big.clone();
        std::thread::spawn(move || {
            let _ = sign_tx.send(signing.sign(&sign_key, &payload));
        });
        let armor = sign_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the sign returned")
            .expect("the sign ended 0");
        assert!(Armor::read(&armor).is_some(), "{armor:?}");

        // 2. The same for a verify.
        signer.leak();
        let checking = std::sync::Arc::clone(&tool);
        std::thread::spawn(move || {
            let _ = verify_tx.send(checking.verify(&armor, &big));
        });
        let good = verify_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the verify returned");
        assert!(good.is_ok(), "{good:?}");
    }

    #[test]
    fn a_run_that_does_not_end_is_killed_and_refused() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        let short = env_of(&signer)
            .with_sign_wait(Duration::from_millis(300))
            .with_verify_wait(Duration::from_millis(300));
        let short = Tool::find(&short).unwrap();
        let tool = Tool::find(&env_of(&signer)).unwrap();
        let armor = tool.sign(&key, b"p").unwrap();

        // 1. A sign that hangs.
        signer.hang();
        let error = short.sign(&key, b"p").unwrap_err();
        assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
        assert_eq!(error.details["timed_out"], true, "{error:?}");

        // 2. A verify that hangs, with a good armor.
        signer.hang();
        let error = short.verify(&armor, b"p").unwrap_err();
        assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
        assert_eq!(error.details["timed_out"], true, "{error:?}");

        // 3. The tool runs again after a kill.
        assert!(tool.verify(&armor, b"p").unwrap());
    }

    #[test]
    fn a_missing_tool_is_signer_tool_missing() {
        // 1. No file by the name.
        let dir = tempfile::tempdir().unwrap();
        let env = SignerEnv::read(|_| None).with_var(SSH_KEYGEN_ENV, dir.path().join("none"));
        let error = Tool::find(&env).unwrap_err();
        assert_reason(&error, ErrorCode::InvalidArg, "signer_tool_missing");

        // 2. A file that cannot be run: found, then missing at its first run.
        let not_run = program(dir.path(), "ssh-keygen");
        let mut permissions = std::fs::metadata(&not_run).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o644);
        std::fs::set_permissions(&not_run, permissions).unwrap();
        let env = SignerEnv::read(|_| None).with_var(SSH_KEYGEN_ENV, &not_run);
        let tool = Tool::find(&env).unwrap();
        let error = tool.sign(Path::new("/key"), b"p").unwrap_err();
        assert_reason(&error, ErrorCode::InvalidArg, "signer_tool_missing");
        let error = tool.verify(&swarmops_testkit::signer::armor_head("a"), b"p");
        assert!(
            error.is_ok_and(|good| !good),
            "an armor that names no key runs nothing"
        );
    }

    /// The tests of the `gpg` runs: the same tool, another program.
    mod gpg {
        use std::ffi::OsString;
        use std::time::Duration;

        use swarmops_api::ErrorCode;
        use swarmops_testkit::gpg::FakeGpg;

        use super::{assert_reason, program};
        use crate::signing::gpgstatus::Outcome;
        use crate::signing::tool::{GPG_ENV, MAX_SIGNATURE_BYTES, SignerEnv, Tool};

        /// The environment that names the stand-in.
        fn env_of(gpg: &FakeGpg) -> SignerEnv {
            SignerEnv::read(|_| None).with_var(GPG_ENV, gpg.path())
        }

        /// The names of the variables a run had, without the shell's own.
        fn names(env: &[String]) -> Vec<String> {
            let mut kept = env.to_vec();
            kept.retain(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&name.as_str()));
            kept.sort();
            kept
        }

        #[test]
        fn the_gpg_is_the_one_named_else_the_first_on_the_path() {
            let (first, named) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let on_path = program(first.path(), "gpg");
            let other = program(named.path(), "mine");
            let path = std::env::join_paths([first.path()]).unwrap();
            let env = SignerEnv::read(|_| None).with_var("PATH", path);

            // 1. No variable: the first on PATH. The ssh tool's file is not it.
            assert_eq!(Tool::find_gpg(&env).unwrap().binary(), on_path);
            program(first.path(), "ssh-keygen");
            assert_eq!(
                Tool::find(&env).unwrap().binary(),
                first.path().join("ssh-keygen")
            );

            // 2. The variable, by an absolute path.
            let named_env = env.clone().with_var(GPG_ENV, &other);
            assert_eq!(Tool::find_gpg(&named_env).unwrap().binary(), other);

            // 3. A variable that names no file, or one by a relative path: not PATH's.
            for value in [named.path().join("none"), "mine".into()] {
                let bad = env.clone().with_var(GPG_ENV, value);
                let error = Tool::find_gpg(&bad).unwrap_err();
                assert_reason(&error, ErrorCode::InvalidArg, "signer_tool_missing");
            }

            // 4. Neither: missing, naming the tool and the variable.
            let error = Tool::find_gpg(&SignerEnv::read(|_| None)).unwrap_err();
            assert_reason(&error, ErrorCode::InvalidArg, "signer_tool_missing");
            assert_eq!(error.details["tool"], "gpg", "{error:?}");
            assert!(
                error.hint.as_deref().unwrap().contains(GPG_ENV),
                "{error:?}"
            );
        }

        #[test]
        fn a_run_gets_only_home_and_gnupghome_and_the_payload_on_stdin() {
            let gpg = FakeGpg::new();
            let key = gpg.key("a");
            let env = SignerEnv::read(|name| Some(OsString::from(format!("<{name}>"))))
                .with_var(GPG_ENV, gpg.path())
                .with_var("SSH_AUTH_SOCK", "/run/agent");
            let tool = Tool::find_gpg(&env).unwrap();

            // 1. A sign: its arguments, its stdin, its variables.
            let armor = tool.sign_openpgp(&key, b"the payload\n\0bytes").unwrap();
            assert!(
                armor.starts_with(b"-----BEGIN PGP SIGNATURE-----"),
                "{armor:?}"
            );
            let calls = gpg.calls();
            assert_eq!(
                calls[0].args,
                ["--batch", "--no-tty", "-bsau", key.as_str()]
            );
            assert_eq!(calls[0].stdin, b"the payload\n\0bytes");
            assert_eq!(
                names(&calls[0].env),
                ["GNUPGHOME", "HOME"],
                "only the kept variables"
            );

            // 2. A verify: the status lines read, the payload on stdin.
            let verdict = tool
                .verify_openpgp(&armor, b"the payload\n\0bytes")
                .unwrap();
            assert_eq!(verdict.outcome, Outcome::Good, "{verdict:?}");
            assert_eq!(verdict.primary.as_deref(), Some(key.as_str()));
            let calls = gpg.calls();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[1].stdin, b"the payload\n\0bytes");
            assert_eq!(calls[1].args[4], "--status-fd=1");
            assert_eq!(calls[1].args[5], "--verify");
            assert_eq!(calls[1].args[7], "-");
            assert_eq!(
                names(&calls[1].env),
                ["GNUPGHOME", "HOME"],
                "only the kept variables"
            );

            // 3. Other bytes: bad. A signature of another key: good for that key.
            let changed = tool.verify_openpgp(&armor, b"another payload").unwrap();
            assert_eq!(changed.outcome, Outcome::Bad, "{changed:?}");
            let other = gpg.key("b");
            let forged = gpg.sign(&other, b"x");
            let read = tool.verify_openpgp(&forged, b"x").unwrap();
            assert_eq!(read.primary.as_deref(), Some(other.as_str()));

            // 4. Not an armor of a signature: bad, and no run.
            let runs = gpg.calls().len();
            for junk in [&b"not an armor"[..], b"", b"-----BEGIN PGP MESSAGE-----\n"] {
                let verdict = tool.verify_openpgp(junk, b"x").unwrap();
                assert_eq!(verdict.outcome, Outcome::Bad, "{junk:?}");
            }
            assert_eq!(gpg.calls().len(), runs, "nothing was run");
        }

        #[test]
        fn good_needs_a_clean_exit_and_a_missing_key_is_an_answer() {
            let gpg = FakeGpg::new();
            let tool = Tool::find_gpg(&env_of(&gpg)).unwrap();

            // Good status lines with an exit of 1 are not good.
            let key = gpg.key("a");
            let armor = gpg.sign(&key, b"p");
            gpg.exit_nonzero(&key);
            let verdict = tool.verify_openpgp(&armor, b"p").unwrap();
            assert_eq!(verdict.outcome, Outcome::Bad, "{verdict:?}");

            // A key that is out of the keyring is not a failure: the tool answered.
            let gone = gpg.key("gone");
            let armor = gpg.sign(&gone, b"p");
            gpg.forget(&gone);
            let verdict = tool.verify_openpgp(&armor, b"p").unwrap();
            assert_eq!(verdict.outcome, Outcome::NoKey, "{verdict:?}");
        }

        #[test]
        fn an_answer_over_the_bound_is_a_failure() {
            let gpg = FakeGpg::new();
            let key = gpg.key("a");
            let tool = Tool::find_gpg(&env_of(&gpg)).unwrap();
            let armor = gpg.sign(&key, b"p");

            // 1. Exactly the bound is read whole; one byte more is a failure.
            gpg.print(&vec![b'x'; MAX_SIGNATURE_BYTES]);
            let sign = tool.sign_openpgp(&key, b"p").unwrap();
            assert_eq!(sign.len(), MAX_SIGNATURE_BYTES);
            gpg.print(&vec![b'x'; MAX_SIGNATURE_BYTES + 1]);
            let error = tool.sign_openpgp(&key, b"p").unwrap_err();
            assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
            assert_eq!(error.details["tool"], "gpg", "{error:?}");
            assert_eq!(error.details["timed_out"], false, "{error:?}");

            // 2. The same of the status lines.
            gpg.print(&vec![b'x'; MAX_SIGNATURE_BYTES + 1]);
            let error = tool.verify_openpgp(&armor, b"p").unwrap_err();
            assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");

            // 3. A sign that ends with another code than 0 is a failure, with its code.
            gpg.fail(3);
            let error = tool.sign_openpgp(&key, b"p").unwrap_err();
            assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
            assert_eq!(error.details["exit"], 3, "{error:?}");
            assert!(!error.retryable, "{error:?}");
        }

        /// A `gpg` that exits 0 and leaves a helper (its agent, started in its group) holding the
        /// pipes is answered when it exits, and the run does not wait for the helper.
        #[test]
        fn a_helper_left_holding_the_pipes_does_not_hold_the_run() {
            let gpg = FakeGpg::new();
            let key = gpg.key("a");
            let tool = std::sync::Arc::new(Tool::find_gpg(&env_of(&gpg)).unwrap());
            let (sign_tx, sign_rx) = std::sync::mpsc::channel();
            let (verify_tx, verify_rx) = std::sync::mpsc::channel();
            let big = vec![b'p'; 1 << 20];

            gpg.leak();
            let signing = std::sync::Arc::clone(&tool);
            let (payload, signer) = (big.clone(), key.clone());
            std::thread::spawn(move || {
                let _ = sign_tx.send(signing.sign_openpgp(&signer, &payload));
            });
            let armor = sign_rx
                .recv_timeout(Duration::from_secs(60))
                .expect("the sign returned")
                .expect("the sign ended 0");
            assert!(
                armor.starts_with(b"-----BEGIN PGP SIGNATURE-----"),
                "{armor:?}"
            );

            gpg.leak();
            let checking = std::sync::Arc::clone(&tool);
            std::thread::spawn(move || {
                let _ = verify_tx.send(checking.verify_openpgp(&armor, &big));
            });
            let verdict = verify_rx
                .recv_timeout(Duration::from_secs(60))
                .expect("the verify returned")
                .expect("the verify ended");
            assert_eq!(verdict.outcome, Outcome::Good, "{verdict:?}");
        }

        #[test]
        fn a_run_that_does_not_end_is_killed_and_refused() {
            let gpg = FakeGpg::new();
            let key = gpg.key("a");
            let short = env_of(&gpg)
                .with_sign_wait(Duration::from_millis(300))
                .with_verify_wait(Duration::from_millis(300));
            let short = Tool::find_gpg(&short).unwrap();
            let tool = Tool::find_gpg(&env_of(&gpg)).unwrap();
            let armor = tool.sign_openpgp(&key, b"p").unwrap();

            gpg.hang();
            let error = short.sign_openpgp(&key, b"p").unwrap_err();
            assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
            assert_eq!(error.details["timed_out"], true, "{error:?}");
            assert_eq!(error.details["tool"], "gpg", "{error:?}");

            gpg.hang();
            let error = short.verify_openpgp(&armor, b"p").unwrap_err();
            assert_reason(&error, ErrorCode::PolicyDenied, "signing_failed");
            assert_eq!(error.details["timed_out"], true, "{error:?}");

            // The tool runs again after a kill.
            let verdict = tool.verify_openpgp(&armor, b"p").unwrap();
            assert_eq!(verdict.outcome, Outcome::Good);
        }
    }
}
