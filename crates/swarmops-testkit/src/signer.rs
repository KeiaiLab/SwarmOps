//! A stand-in for `ssh-keygen`, for the tests of signing: SwarmOps asks the host's `ssh-keygen`
//! to sign a commit's bytes and to check a signature, and a test must neither need a key of the
//! host's nor depend on what the host's OpenSSH would print.
//!
//! ```text
//!   SwarmOps ── SWARMOPS_SSH_KEYGEN=<dir>/ssh-keygen ── the stand-in
//!                    -Y sign   -f <key>              stdin: the payload ──► an armor
//!                    -Y verify -f <allowed> -s <sig> stdin: the payload ──► exit 0 or 1
//! ```
//!
//! [`FakeSigner::path`] is the value for the product's variable ([`SSH_KEYGEN_ENV`]). Each run
//! records its arguments, stdin and variables ([`FakeSigner::calls`]).
//!
//! The answer is a function of the input, so that a test that expects a good signature fails
//! when the payload or the key is not the one that was signed. A key ([`FakeSigner::key`]) is a
//! file of one line, `<type> <base64>`, a well-formed `ssh-ed25519` blob made from its name, and
//! beside it `<file>.head`: the armor's bytes up to and including the length of the signature
//! field, which is 30. The signature field is thirty digits: the CRC and the length of what the
//! run read on stdin, and the CRC of the key file, each padded to ten. A sign prints the head
//! and the digits, in base64 between the two marker lines; a verify decodes the signature it is
//! given, works the three numbers out again from stdin and from the key of the allowed signers'
//! line, and exits 0 when they are equal, 1 when not.
//!
//! One instruction queued ([`FakeSigner::fail`], [`FakeSigner::print`], [`FakeSigner::hang`],
//! [`FakeSigner::hold`]) overrides the next run that starts, for the tests of a bound, of a
//! lock and of a kill. A run takes its number, and an instruction, by making a directory, which
//! only one of several runs at once can. The script runs `cksum`, `base64`, `sed`, `tail`,
//! `cat`, `mkdir` and `sleep` by `PATH=/usr/bin:/bin`, set after the run's variables are
//! recorded.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use swarmops_process::{Command, Stdio};
use tempfile::TempDir;

use crate::remote;

/// The variable that names the `ssh-keygen` the product runs: `swarmops-ops`'s, which this crate
/// cannot name by its constant.
pub const SSH_KEYGEN_ENV: &str = "SWARMOPS_SSH_KEYGEN";

/// The armor's first line.
pub const BEGIN: &str = "-----BEGIN SSH SIGNATURE-----";

/// The armor's last line.
pub const END: &str = "-----END SSH SIGNATURE-----";

/// The width of the signature field the stand-in makes: three numbers of ten digits.
pub const SIGNATURE_BYTES: usize = 30;

/// The part of every stand-in that comes first: it records a run, then takes the instruction
/// queued for it if there is one ([`crate::gpg`] shares it).
pub(crate) const PROLOGUE: &str = r#"#!/bin/sh
dir=@DIR@
n=1
while ! /bin/mkdir "$dir/calls/$n" 2>/dev/null; do n=$((n + 1)); done
for arg in "$@"; do printf '%s\n' "$arg"; done > "$dir/calls/$n/args"
/bin/cat > "$dir/calls/$n/stdin"
/usr/bin/env > "$dir/calls/$n/env"
PATH=/usr/bin:/bin

for queued in "$dir"/queue/*; do
  [ -e "$queued" ] || continue
  /bin/mkdir "$dir/claimed/${queued##*/}" 2>/dev/null || continue
  case "$queued" in
    *.fail) read -r code < "$queued"; exit "$code" ;;
    *.print) cat "$queued"; exit 0 ;;
    *.hang) exec sleep 3600 ;;
    *.leak) sleep 600 & ;;
    *.hold) while [ ! -e "$dir/release" ]; do sleep 0.05; done ;;
  esac
  break
done
"#;

/// The part of the `ssh-keygen` stand-in that signs or verifies.
const SSH_BODY: &str = r#"
mode= file= sigfile=
while [ $# -gt 0 ]; do
  case "$1" in
    -Y) mode=$2; shift 2 ;;
    -f) file=$2; shift 2 ;;
    -s) sigfile=$2; shift 2 ;;
    -n|-I) shift 2 ;;
    *) shift ;;
  esac
done

case "$mode" in
  sign)
    set -- $(cksum < "$dir/calls/$n/stdin"); payload=$1; length=$2
    set -- $(cksum < "$file"); key=$1
    digits=$(printf '%010d%010d%010d' "$payload" "$length" "$key")
    echo '-----BEGIN SSH SIGNATURE-----'
    { cat "$file.head"; printf '%s' "$digits"; } | base64
    echo '-----END SSH SIGNATURE-----'
    ;;
  verify)
    signed=$(sed -e '/^-----/d' "$sigfile" | base64 -d | tail -c 30)
    set -- $(cat "$file"); type=$3; blob=$4
    set -- $(printf '%s %s\n' "$type" "$blob" | cksum); key=$1
    set -- $(cksum < "$dir/calls/$n/stdin")
    [ "$signed" = "$(printf '%010d%010d%010d' "$1" "$2" "$key")" ] && exit 0
    exit 1
    ;;
  *) exit 2 ;;
esac
"#;

/// A stand-in for ssh-keygen in a directory of its own, with the keys a test makes and the
/// record of each run.
#[derive(Debug)]
pub struct FakeSigner {
    /// The stand-in (`ssh-keygen`, or the program of [`FakeSigner::build`]), its keys (`keys/`),
    /// its queue (`queue/`, `claimed/`), its runs (`calls/`), and the files a
    /// [`FakeSigner::verify`] writes (`work/`).
    dir: TempDir,
    /// The stand-in's file name.
    program: &'static str,
}

/// One run of the stand-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignerCall {
    /// Its arguments.
    pub args: Vec<String>,
    /// All it read on stdin: the payload.
    pub stdin: Vec<u8>,
    /// The names of the variables it ran with, the shell's own (`PWD`, `SHLVL`, `_`) among them.
    pub env: Vec<String>,
}

impl Default for FakeSigner {
    fn default() -> FakeSigner {
        FakeSigner::new()
    }
}

impl FakeSigner {
    /// A stand-in with no key and no instruction queued.
    pub fn new() -> FakeSigner {
        let script = format!("{PROLOGUE}{SSH_BODY}");
        FakeSigner::build("ssh-keygen", &script)
    }

    /// A stand-in named `program` whose script is `script`, whose `@DIR@` is its directory.
    pub(crate) fn build(program: &'static str, script: &str) -> FakeSigner {
        let dir = tempfile::tempdir().expect("a temp dir for the signer stand-in");
        for sub in ["keys", "queue", "claimed", "calls", "work"] {
            fs::create_dir(dir.path().join(sub)).expect("make the stand-in's directory");
        }
        let at = dir.path().to_str().expect("a UTF-8 temp dir");
        let script = script.replace("@DIR@", &remote::sh_quote(at));
        remote::write_script(&dir.path().join(program), &script);
        FakeSigner { dir, program }
    }

    /// The directory the stand-in lives in.
    pub(crate) fn dir_path(&self) -> &Path {
        self.dir.path()
    }

    /// The stand-in's path: the value for [`SSH_KEYGEN_ENV`].
    pub fn path(&self) -> PathBuf {
        self.dir.path().join(self.program)
    }

    /// The directory the stand-in lives in, which holds no other `ssh-keygen`: the value for a
    /// `PATH` that finds it.
    pub fn bin_dir(&self) -> &Path {
        self.dir.path()
    }

    /// Makes the key `name`: its file, which holds the one line [`public_key`] gives, and
    /// `<file>.head` beside it. Returns the file's path. Making a key again rewrites it.
    pub fn key(&self, name: &str) -> PathBuf {
        let file = self.dir.path().join("keys").join(name);
        fs::write(&file, format!("{}\n", public_key(name))).expect("write a key file");
        let mut head_name = file.clone().into_os_string();
        head_name.push(".head");
        fs::write(head_name, armor_head(name)).expect("write a key's head");
        file
    }

    /// Queues a failure for the next run that has no instruction: nothing printed, exit `exit`.
    pub fn fail(&self, exit: i32) -> &FakeSigner {
        self.queue("fail", format!("{exit}\n").as_bytes())
    }

    /// Queues `printed`, as it stands, as all the next run prints; exit 0.
    pub fn print(&self, printed: &[u8]) -> &FakeSigner {
        self.queue("print", printed)
    }

    /// Queues a run that does not end: it sleeps until it is killed.
    pub fn hang(&self) -> &FakeSigner {
        self.queue("hang", b"")
    }

    /// Queues a run that leaves a helper behind: it starts a `sleep` that holds the run's stdout
    /// and stdin, then answers as it would and exits 0 while the helper lives on.
    pub fn leak(&self) -> &FakeSigner {
        self.queue("leak", b"")
    }

    /// Queues a run that waits, once it has recorded itself, until [`FakeSigner::release`], and
    /// then answers as it would.
    pub fn hold(&self) -> &FakeSigner {
        self.queue("hold", b"")
    }

    /// Lets every held run go on, now and later.
    pub fn release(&self) {
        fs::write(self.dir.path().join("release"), "").expect("release the held runs");
    }

    /// Queues `body` as the next instruction of `kind`.
    fn queue(&self, kind: &str, body: &[u8]) -> &FakeSigner {
        let queue = self.dir.path().join("queue");
        let n = fs::read_dir(&queue).expect("read the queue").count() + 1;
        fs::write(queue.join(format!("{n:06}.{kind}")), body).expect("queue an instruction");
        self
    }

    /// The runs so far that have recorded themselves, in the order of their numbers.
    pub fn calls(&self) -> Vec<SignerCall> {
        let calls = self.dir.path().join("calls");
        let mut numbers: Vec<usize> = fs::read_dir(&calls)
            .expect("read the stand-in's directory")
            .filter_map(|entry| entry.expect("an entry").file_name().to_str()?.parse().ok())
            .collect();
        numbers.sort_unstable();
        let read = |file: PathBuf| fs::read(file).expect("read a run's record");
        numbers
            .into_iter()
            .map(|n| calls.join(n.to_string()))
            .filter(|call| call.join("env").is_file())
            .map(|call| SignerCall {
                args: String::from_utf8(read(call.join("args")))
                    .expect("UTF-8 arguments")
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                stdin: read(call.join("stdin")),
                env: String::from_utf8(read(call.join("env")))
                    .expect("UTF-8 variables")
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .map(|(name, _)| name.to_owned())
                    .collect(),
            })
            .collect()
    }

    /// Runs the stand-in as `ssh-keygen -Y sign -n git -f <key>` over `payload`, with no
    /// variable: what it prints, the armor.
    pub fn sign(&self, key: &Path, payload: &[u8]) -> Vec<u8> {
        let output = self.run(
            &[
                "-Y".as_ref(),
                "sign".as_ref(),
                "-n".as_ref(),
                "git".as_ref(),
                "-f".as_ref(),
                key.as_os_str(),
            ],
            payload,
        );
        assert!(output.status.success(), "the stand-in signs: {output:?}");
        output.stdout
    }

    /// Runs the stand-in as `ssh-keygen -Y verify` over `payload`, `signature` the armor and
    /// `public` the allowed signers' key (`<type> <base64>`): whether it exits 0.
    pub fn verify(&self, public: &str, signature: &[u8], payload: &[u8]) -> bool {
        let work = self.dir.path().join("work");
        let (allowed, sig) = (work.join("allowed"), work.join("sig"));
        fs::write(&allowed, format!("swarmops namespaces=\"git\" {public}\n")).expect("allowed");
        fs::write(&sig, signature).expect("write a signature");
        let output = self.run(
            &[
                "-Y".as_ref(),
                "verify".as_ref(),
                "-n".as_ref(),
                "git".as_ref(),
                "-f".as_ref(),
                allowed.as_os_str(),
                "-I".as_ref(),
                "swarmops".as_ref(),
                "-s".as_ref(),
                sig.as_os_str(),
            ],
            payload,
        );
        output.status.success()
    }

    /// One run of the stand-in with `args`, `stdin` and no variable.
    fn run(&self, args: &[&std::ffi::OsStr], stdin: &[u8]) -> swarmops_process::Output {
        let mut child = Command::new(self.path())
            .args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run the stand-in");
        let mut pipe = child.stdin.take().expect("a piped stdin");
        pipe.write_all(stdin).expect("write its stdin");
        drop(pipe);
        child.wait_with_output().expect("wait for the stand-in")
    }
}

/// The public key of the key `name`: `ssh-ed25519 <base64>` over a well-formed blob (the type's
/// name, then 32 bytes made from `name`). Two names make two keys.
pub fn public_key(name: &str) -> String {
    format!("ssh-ed25519 {}", base64(&key_blob(name)))
}

/// The blob of the key `name`.
fn key_blob(name: &str) -> Vec<u8> {
    let mut blob = Vec::new();
    push_string(&mut blob, b"ssh-ed25519");
    let seed = name.as_bytes();
    let length = u8::try_from(seed.len() % 256).unwrap_or(0);
    let material: Vec<u8> = (0..32_u8)
        .map(|i| {
            seed.get(usize::from(i) % seed.len().max(1))
                .copied()
                .unwrap_or(0)
                ^ i
                ^ length
        })
        .collect();
    push_string(&mut blob, &material);
    blob
}

/// The armor's bytes up to and including the signature field's length, for the key `name`: the
/// magic, the version, the key, the namespace `git`, no reserved bytes, the hash `sha512`.
pub fn armor_head(name: &str) -> Vec<u8> {
    let mut head = b"SSHSIG".to_vec();
    head.extend_from_slice(&1_u32.to_be_bytes());
    push_string(&mut head, &key_blob(name));
    push_string(&mut head, b"git");
    push_string(&mut head, b"");
    push_string(&mut head, b"sha512");
    let width = u32::try_from(SIGNATURE_BYTES).expect("a small width");
    head.extend_from_slice(&width.to_be_bytes());
    head
}

/// Appends `bytes` to `out` as an SSH string: a big-endian u32 length, then the bytes.
fn push_string(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u32::try_from(bytes.len()).expect("a short string");
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(bytes);
}

/// `bytes` in base64, with padding, on one line.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0_u8; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes([0, group[0], group[1], group[2]]);
        for (i, shift) in [18_u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                let index = usize::try_from((bits >> shift) & 63).expect("six bits");
                text.push(char::from(ALPHABET[index]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The armor `signer` printed, its payload and key, and what verify says of them.
    fn good(signer: &FakeSigner, key: &Path, payload: &[u8], armor: &[u8]) -> bool {
        let public = fs::read_to_string(key).expect("read the key");
        signer.verify(public.trim(), armor, payload)
    }

    /// The armor is the marker lines around base64 of the key's head and thirty digits.
    #[test]
    fn a_sign_prints_the_armor_of_its_key() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        let armor = String::from_utf8(signer.sign(&key, b"payload")).expect("text");
        let lines: Vec<&str> = armor.lines().collect();
        assert_eq!(lines.first(), Some(&BEGIN), "{armor}");
        assert_eq!(lines.last(), Some(&END), "{armor}");
        assert!(lines.len() > 2, "{armor}");

        let calls = signer.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].stdin, b"payload");
        assert_eq!(calls[0].args[..4], ["-Y", "sign", "-n", "git"]);
    }

    #[test]
    fn the_double_s_verify_fails_on_one_changed_byte() {
        let signer = FakeSigner::new();
        let (key, other) = (signer.key("a"), signer.key("b"));
        let armor = signer.sign(&key, b"payload");

        // 1. The payload and the key it was signed with: good.
        assert!(good(&signer, &key, b"payload", &armor));

        // 2. One byte of the payload changed, in each place: not good.
        for at in 0..b"payload".len() {
            let mut changed = b"payload".to_vec();
            changed[at] ^= 1;
            assert!(!good(&signer, &key, &changed, &armor), "byte {at}");
        }
        assert!(!good(&signer, &key, b"payloa", &armor), "a byte fewer");
        assert!(!good(&signer, &key, b"payload\n", &armor), "a byte more");

        // 3. Another key, and a key with one byte changed: not good.
        assert!(!good(&signer, &other, b"payload", &armor));
        let public = public_key("a");
        let (kind, blob) = public.split_once(' ').expect("a type and a blob");
        let at = blob.len() / 2;
        let mut bytes = blob.as_bytes().to_vec();
        bytes[at] = if bytes[at] == b'A' { b'B' } else { b'A' };
        let changed = format!("{kind} {}", String::from_utf8(bytes).expect("text"));
        assert!(!signer.verify(&changed, &armor, b"payload"));

        // 4. Not an armor at all: not good.
        assert!(!signer.verify(&public, b"nothing", b"payload"));
    }

    /// A queued instruction overrides one run, and the run after it answers as it would.
    #[test]
    fn a_queued_instruction_overrides_one_run() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        signer.fail(3).print(b"printed");

        let run = |signer: &FakeSigner| {
            signer.run(
                &[
                    "-Y".as_ref(),
                    "sign".as_ref(),
                    "-f".as_ref(),
                    key.as_os_str(),
                ],
                b"x",
            )
        };
        let first = run(&signer);
        assert_eq!((first.status.code(), first.stdout.len()), (Some(3), 0));
        let second = run(&signer);
        assert_eq!(
            (second.status.code(), second.stdout),
            (Some(0), b"printed".to_vec())
        );
        let third = run(&signer);
        assert!(third.stdout.starts_with(BEGIN.as_bytes()), "{third:?}");
        assert_eq!(signer.calls().len(), 3);
    }

    /// A held run has recorded itself and goes on once released.
    #[test]
    fn a_held_run_goes_on_when_it_is_released() {
        let signer = FakeSigner::new();
        let key = signer.key("a");
        signer.hold();
        std::thread::scope(|scope| {
            let run = scope.spawn(|| signer.sign(&key, b"x"));
            while signer.calls().is_empty() {
                std::thread::yield_now();
            }
            assert!(!run.is_finished(), "a held run is still held");
            signer.release();
            let armor = run.join().expect("the run");
            assert!(armor.starts_with(BEGIN.as_bytes()));
        });
    }

    /// The key's blob is well formed: its first string is its type, its second 32 bytes.
    #[test]
    fn a_key_is_a_well_formed_ed25519_blob() {
        let blob = key_blob("name");
        assert_eq!(&blob[..4], 11_u32.to_be_bytes());
        assert_eq!(&blob[4..15], b"ssh-ed25519");
        assert_eq!(&blob[15..19], 32_u32.to_be_bytes());
        assert_eq!(blob.len(), 19 + 32);
        assert_ne!(key_blob("a"), key_blob("aa"));
        assert_ne!(key_blob("a"), key_blob("b"));
    }

    /// The encoder is base64 as the standard says.
    #[test]
    fn the_encoder_is_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
    }
}
