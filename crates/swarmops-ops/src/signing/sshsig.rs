//! An ssh signature's armor, and the public keys the signing file and the tool's answers hold.
//!
//! SwarmOps runs the user's `ssh-keygen` to sign and to check, and reads from what it prints only
//! what it needs to know: which key signed, and under which namespace. The armor is, by the
//! published layout (OpenSSH's `PROTOCOL.sshsig`):
//!
//! ```text
//!   -----BEGIN SSH SIGNATURE-----
//!   base64, with line breaks anywhere, of
//!       "SSHSIG"                 6 bytes
//!       version, 1               u32, big-endian
//!       public key               u32 length, bytes (at most 8 KiB)
//!       namespace                u32 length, bytes
//!       reserved                 u32 length, bytes
//!       hash algorithm           u32 length, bytes
//!       signature                u32 length, bytes
//!   -----END SSH SIGNATURE-----
//! ```
//!
//! Nothing comes after the last field: any other bytes are no signature. The key's blob is, in
//! its turn, a string naming the key's type, then what that type holds, which is not read.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// The armor's first line.
const BEGIN: &str = "-----BEGIN SSH SIGNATURE-----";

/// The armor's last line.
const END: &str = "-----END SSH SIGNATURE-----";

/// The blob's first bytes.
const MAGIC: &[u8] = b"SSHSIG";

/// The layout's only version.
const VERSION: u32 = 1;

/// The most bytes a public key's blob may hold.
pub const MAX_KEY_BYTES: usize = 8 * 1024;

/// A public key of ssh: its type and its blob, which is what a signature names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// The type, the blob's first string: `ssh-ed25519`.
    kind: String,
    /// The blob.
    blob: Vec<u8>,
}

impl PublicKey {
    /// The key whose blob is `blob`, or `None` if it is over [`MAX_KEY_BYTES`] or its first string
    /// is not a type: some printable ASCII, no space.
    pub fn from_blob(blob: &[u8]) -> Option<PublicKey> {
        if blob.len() > MAX_KEY_BYTES {
            return None;
        }
        let mut fields = Fields(blob);
        let kind = std::str::from_utf8(fields.string()?).ok()?;
        is_type(kind).then(|| PublicKey {
            kind: kind.to_owned(),
            blob: blob.to_vec(),
        })
    }

    /// The key `text` is, `<type> <base64>` and nothing after: why not, in a few words.
    pub fn parse(text: &str) -> Result<PublicKey, &'static str> {
        PublicKey::parse_with(text, false)
    }

    /// The key a public key file's one line is, `<type> <base64>` and perhaps a comment after a
    /// space: `None` if it is neither.
    pub fn parse_line(text: &str) -> Option<PublicKey> {
        PublicKey::parse_with(text, true).ok()
    }

    /// The key `text` is, with a comment after it if `comment` allows one.
    fn parse_with(text: &str, comment: bool) -> Result<PublicKey, &'static str> {
        let mut parts = text.splitn(3, ' ');
        let (kind, base64) = (parts.next().unwrap_or_default(), parts.next());
        let Some(base64) = base64.filter(|base64| !base64.is_empty()) else {
            return Err("is not a type and a key");
        };
        if !is_type(kind) {
            return Err("has no type");
        }
        if parts.next().is_some() && !comment {
            return Err("has text after the key");
        }
        if base64.len() > MAX_KEY_BYTES.div_ceil(3) * 4 {
            return Err("is over 8 KiB");
        }
        let Ok(blob) = STANDARD.decode(base64) else {
            return Err("is not base64");
        };
        if blob.len() > MAX_KEY_BYTES {
            return Err("is over 8 KiB");
        }
        match PublicKey::from_blob(&blob) {
            Some(key) if key.kind == kind => Ok(key),
            _ => Err("holds another type than it names"),
        }
    }

    /// The key's type.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The key's blob.
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }
}

impl fmt::Display for PublicKey {
    /// `<type> <base64>`: the form the signing file writes a key in.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind, STANDARD.encode(&self.blob))
    }
}

/// What an armor tells: the key that signed, and the namespace it signed under.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Armor {
    /// The key the signature names.
    pub key: PublicKey,
    /// The namespace, as bytes: `git` for a commit.
    pub namespace: Vec<u8>,
}

impl Armor {
    /// What the armor `text` tells, or `None` if it is no armor of a signature of this layout.
    pub fn read(text: &[u8]) -> Option<Armor> {
        // 1. The marker lines, each on a line of its own, and nothing but a line break after
        // the last.
        let text = std::str::from_utf8(text).ok()?;
        let (body, after) = text.strip_prefix(BEGIN)?.split_once(END)?;
        if !matches!(after, "" | "\n" | "\r\n") || !body.starts_with(['\n', '\r']) {
            return None;
        }
        if !body.ends_with('\n') {
            return None;
        }

        // 2. The base64, its line breaks anywhere.
        let encoded: String = body.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
        let blob = STANDARD.decode(encoded).ok()?;

        // 3. The layout, to its end.
        let mut fields = Fields(&blob);
        if fields.take(MAGIC.len())? != MAGIC || fields.u32()? != VERSION {
            return None;
        }
        let key = PublicKey::from_blob(fields.string()?)?;
        let namespace = fields.string()?.to_vec();
        for _ in 0..3 {
            fields.string()?;
        }
        fields.0.is_empty().then_some(Armor { key, namespace })
    }
}

/// Whether `kind` can be a key's type: some printable ASCII, no space.
fn is_type(kind: &str) -> bool {
    !kind.is_empty() && kind.bytes().all(|b| b.is_ascii_graphic())
}

/// The bytes of a blob not yet read, a field at a time.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    /// The next `n` bytes, or `None` if fewer are left.
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    /// The next big-endian u32.
    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    }

    /// The next string: a u32 length, then that many bytes.
    fn string(&mut self) -> Option<&'a [u8]> {
        let length = usize::try_from(self.u32()?).ok()?;
        self.take(length)
    }
}

#[cfg(test)]
mod tests {
    use super::{Armor, BEGIN, END, MAGIC, MAX_KEY_BYTES, PublicKey, STANDARD, VERSION};
    use base64::Engine as _;
    use swarmops_testkit::signer::{self, public_key};

    /// Appends `bytes` as a string of the layout.
    fn push(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
        out.extend_from_slice(bytes);
    }

    /// The blob of the key `name`.
    fn blob_of(name: &str) -> Vec<u8> {
        let public = public_key(name);
        let (_, base64) = public.split_once(' ').unwrap();
        STANDARD.decode(base64).unwrap()
    }

    /// The layout's bytes: `key` as the public key, `namespace`, then the three strings after.
    fn layout(key: &[u8], namespace: &[u8]) -> Vec<u8> {
        let mut blob = MAGIC.to_vec();
        blob.extend_from_slice(&VERSION.to_be_bytes());
        push(&mut blob, key);
        push(&mut blob, namespace);
        push(&mut blob, b"");
        push(&mut blob, b"sha512");
        push(&mut blob, &[7; 64]);
        blob
    }

    /// `blob` as an armor, its base64 broken into lines of `width` characters.
    fn armor(blob: &[u8], width: usize) -> String {
        let encoded = STANDARD.encode(blob);
        let mut text = format!("{BEGIN}\n");
        for line in encoded.as_bytes().chunks(width) {
            text.push_str(std::str::from_utf8(line).unwrap());
            text.push('\n');
        }
        text.push_str(END);
        text.push('\n');
        text
    }

    /// The armor gives the key it names and its namespace.
    #[test]
    fn an_armor_gives_its_key_and_namespace() {
        let blob = layout(&blob_of("a"), b"git");
        let read = Armor::read(armor(&blob, 70).as_bytes()).expect("an armor");
        assert_eq!(read.namespace, b"git");
        assert_eq!(read.key.kind(), "ssh-ed25519");
        assert_eq!(read.key.blob(), blob_of("a"));
        assert_eq!(read.key.to_string(), public_key("a"));

        // Another namespace is read as it stands; whether it is wanted is the caller's.
        let other = Armor::read(armor(&layout(&blob_of("a"), b"file"), 70).as_bytes()).unwrap();
        assert_eq!(other.namespace, b"file");

        // The stand-in's own armor is one.
        let stand_in = signer::FakeSigner::new();
        let key = stand_in.key("a");
        let printed = stand_in.sign(&key, b"payload");
        let read = Armor::read(&printed).expect("the stand-in's armor");
        assert_eq!(read.key.to_string(), public_key("a"));
        assert_eq!(read.namespace, b"git");
    }

    /// Line breaks fall anywhere in the base64, and with `\r\n`; a last line break is optional.
    #[test]
    fn a_wrapped_armor_reads_the_same() {
        let blob = layout(&blob_of("a"), b"git");
        let whole = Armor::read(armor(&blob, 10_000).as_bytes()).expect("one line");
        for width in [1, 3, 7, 64, 70, 76] {
            let wrapped = armor(&blob, width);
            assert_eq!(
                Armor::read(wrapped.as_bytes()).as_ref(),
                Some(&whole),
                "{width}"
            );
            let crlf = wrapped.replace('\n', "\r\n");
            assert_eq!(
                Armor::read(crlf.as_bytes()).as_ref(),
                Some(&whole),
                "crlf {width}"
            );
        }
        let bare = armor(&blob, 70);
        let bare = bare.strip_suffix('\n').unwrap();
        assert_eq!(
            Armor::read(bare.as_bytes()).as_ref(),
            Some(&whole),
            "no last break"
        );
    }

    /// Each field cut short, bytes after the last field, a length past the end, a key over the
    /// limit, another magic or version, and text around the armor are no armor.
    #[test]
    fn a_cut_or_padded_armor_is_refused() {
        let blob = layout(&blob_of("a"), b"git");
        assert!(Armor::read(armor(&blob, 70).as_bytes()).is_some());

        // 1. Cut at every length: inside a field, and between two.
        for cut in 0..blob.len() {
            let text = armor(&blob[..cut], 70);
            assert_eq!(Armor::read(text.as_bytes()), None, "cut at {cut}");
        }

        // 2. Bytes after the last field.
        let mut padded = blob.clone();
        padded.push(0);
        assert_eq!(Armor::read(armor(&padded, 70).as_bytes()), None, "padded");

        // 3. A length past the end, in each of the five strings.
        let key = blob_of("a");
        let k = key.len();
        let at = [
            MAGIC.len() + 4,
            MAGIC.len() + 8 + k,
            MAGIC.len() + 15 + k,
            MAGIC.len() + 19 + k,
            MAGIC.len() + 29 + k,
        ];
        for at in at {
            let mut long = blob.clone();
            long[at..at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
            assert_eq!(
                Armor::read(armor(&long, 70).as_bytes()),
                None,
                "length at {at}"
            );
        }

        // 4. A key over the limit, another magic, another version.
        let mut big = key.clone();
        big.resize(MAX_KEY_BYTES + 1, 0);
        assert_eq!(
            Armor::read(armor(&layout(&big, b"git"), 70).as_bytes()),
            None,
            "big"
        );
        let mut magic = blob.clone();
        magic[0] = b'X';
        assert_eq!(Armor::read(armor(&magic, 70).as_bytes()), None, "magic");
        let mut version = blob.clone();
        version[MAGIC.len() + 3] = 2;
        assert_eq!(Armor::read(armor(&version, 70).as_bytes()), None, "version");

        // 5. A key whose first string is no type.
        assert_eq!(
            Armor::read(armor(&layout(b"", b"git"), 70).as_bytes()),
            None,
            "empty key"
        );
        let mut spaced = Vec::new();
        push(&mut spaced, b"ssh ed25519");
        assert_eq!(
            Armor::read(armor(&layout(&spaced, b"git"), 70).as_bytes()),
            None,
            "spaced"
        );

        // 6. The marker lines: missing, doubled, with text around them, base64 that is not.
        let good = armor(&blob, 70);
        for text in [
            good.replace(BEGIN, ""),
            good.replace(END, ""),
            format!("x{good}"),
            format!("{good}x"),
            format!("{good}{good}"),
            good.replace('\n', " "),
            good.replacen("U1NI", "!1NI", 1),
            good.replace(BEGIN, "-----BEGIN SSH SIGNATURE----- "),
            String::new(),
        ] {
            assert_eq!(Armor::read(text.as_bytes()), None, "{text:?}");
        }
        assert_eq!(Armor::read(&[0xff, 0xfe]), None, "not UTF-8");
    }

    /// A key is `<type> <base64>`, and nothing after it for the signing file.
    #[test]
    fn a_key_is_its_type_and_its_blob() {
        let public = public_key("a");
        let key = PublicKey::parse(&public).expect("a key");
        assert_eq!(key.kind(), "ssh-ed25519");
        assert_eq!(key.to_string(), public);

        for text in [
            "",
            "ssh-ed25519",
            "ssh-ed25519 ",
            &format!("{public} comment"),
            &format!("{public} "),
            &format!(" {public}"),
            "ssh-rsa AAAA",
            "ssh-ed25519 not*base64",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA",
        ] {
            assert!(PublicKey::parse(text).is_err(), "{text:?}");
        }

        // A public key file's line may have a comment.
        let line = PublicKey::parse_line(&format!("{public} ada@host")).expect("a line");
        assert_eq!(line, key);
        assert_eq!(PublicKey::parse_line(&public), Some(key));
        assert_eq!(PublicKey::parse_line("ssh-ed25519"), None);
    }
}
