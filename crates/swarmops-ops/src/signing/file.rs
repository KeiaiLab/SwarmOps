//! The signing file (M42-1): who may sign with which key, and which targets require a signed
//! land. `signing.toml` lies in the store's root, beside `access.toml`, and is read as the access
//! file is, through the store's filesystem seam: at most 1 MiB, UTF-8, unknown keys refused, a
//! refusal with its line and no path.
//!
//! ```toml
//! version = 1
//!
//! [[signer]]                  # zero or more
//! who = "claude/*"            # one pattern of access.toml's grammar over family/instance
//! format = "ssh"              # "ssh" | "openpgp"
//! key = "ssh-ed25519 AAAA..." # ssh: "<type> <base64>", nothing after
//!                             # openpgp: the primary key's fingerprint, 40 lowercase hex digits
//!
//! [store]                     # optional: the store's own key
//! format = "ssh"
//! key = "ssh-ed25519 AAAA..."
//!
//! [[target]]                  # zero or more; the first table that matches a ref decides
//! ref = ["main", "release/*"] # the same pattern grammar; a first segment tags, remote, * or
//!                             # ** is refused: it can name a host tag or a tracking ref, which
//!                             # a fetch writes and nothing judges
//! land = "lander"             # "lander" | "store": who signs a land onto it
//! intake = true               # optional, default true: other moves must bring good commits
//! since = "0123456789abcdef0123456789abcdef01234567"
//!                             # optional: a git commit id; that commit and what is below it
//!                             # need no signature
//! ```
//!
//! No file: nothing is signed and nothing is judged. A file this build does not read refuses
//! every land and every judged move in the store: `E_POLICY_DENIED` `signing_file_invalid`.
//! An identity's keys are those of every `[[signer]]` whose `who` matches it, in file order; a
//! key belongs to one table, so the signer a reader reports is that table's `who` as written.

use serde::Deserialize;
use swarmops_api::{ErrorCode, Identity, OpError};
use toml::Spanned;

use super::sshsig::PublicKey;
use crate::LocalOps;
use crate::error::{self, line_of};
use crate::pattern::Pattern;
use crate::serve::access::{Capped, read_present};
use crate::serve::refused;

/// The file's name in the store's root.
pub const SIGNING_TOML: &str = "signing.toml";

/// The `details.reason` of every refusal of the file.
const REASON: &str = "signing_file_invalid";

/// The most bytes `signing.toml` may hold: a longer one is invalid, `E_POLICY_DENIED`.
pub const MAX_SIGNING_BYTES: u64 = 1 << 20;

/// The only `version` of `signing.toml` this build reads.
const VERSION: i64 = 1;

/// The first segments a target's pattern may not have: `tags` and `remote`, under which a fetch
/// writes host tags and tracking refs with no judge, and `*` and `**`, which match those names
/// too.
pub(crate) const UNJUDGED: [&str; 4] = ["tags", "remote", "*", "**"];

/// How a key signs and is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// OpenSSH: a public key, `<type> <base64>`, signed by `ssh-keygen -Y sign`.
    Ssh,
    /// OpenPGP: a primary key's fingerprint, signed by `gpg`.
    Openpgp,
}

impl Format {
    /// The name the file gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Ssh => "ssh",
            Format::Openpgp => "openpgp",
        }
    }
}

/// A key as the file names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Its format.
    format: Format,
    /// Its text: `<type> <base64>` for ssh, the fingerprint for OpenPGP.
    text: String,
}

impl Key {
    /// The key's format.
    pub fn format(&self) -> Format {
        self.format
    }

    /// The key's text as the file gives it.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Who signs a land onto a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LandBy {
    /// The identity that lands.
    Lander,
    /// The store, with its own key.
    Store,
}

/// One `[[target]]`: the refs it names and what a move onto them must be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The ref patterns.
    refs: Vec<Pattern>,
    /// Who signs a land.
    land: LandBy,
    /// Whether other moves must bring good commits.
    intake: bool,
    /// The git commit id at and below which no signature is required.
    since: Option<String>,
}

impl Target {
    /// Whether the table names the ref `name`.
    pub fn names(&self, name: &str) -> bool {
        self.refs.iter().any(|pattern| pattern.matches(name))
    }

    /// Who signs a land onto the refs it names.
    pub fn land(&self) -> LandBy {
        self.land
    }

    /// Whether a move that is no land must bring good commits.
    pub fn intake(&self) -> bool {
        self.intake
    }

    /// The git commit id at and below which no signature is required, if the table has one.
    pub fn since(&self) -> Option<&str> {
        self.since.as_deref()
    }
}

/// One `[[signer]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signer {
    /// The identities, as a pattern.
    who: Pattern,
    /// The pattern as written.
    written: String,
    /// The key.
    key: Key,
}

/// A store's signing rules, as `signing.toml` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Signing {
    /// Every `[[signer]]`, in file order.
    signers: Vec<Signer>,
    /// The `[store]` key.
    store: Option<Key>,
    /// Every `[[target]]`, in file order.
    targets: Vec<Target>,
}

impl Signing {
    /// The rules of the store `ops` serves, read now: measured through the store's filesystem
    /// seam, its bytes read on a handle of its own, at most one past the limit. Nothing at the
    /// path is `Ok(None)`; anything there that does not read as a regular file (a dangling
    /// symlink, a directory, a read error) is the store's I/O refusal (`E_IO`, or
    /// `E_STORE_CORRUPT` for a path that is no regular file); a
    /// file this build does not read is `E_POLICY_DENIED` `signing_file_invalid`, with its line
    /// and no path.
    pub fn load(ops: &LocalOps) -> Result<Option<Signing>, OpError> {
        // 1. The bytes, bounded before and while they are read. Only nothing at the path is no
        // rule: whatever is there and does not read is refused.
        let fs = ops.repo.store_fs();
        let path = fs.root().join(SIGNING_TOML);
        let Some(bytes) = read_present(&fs, &path, &CAPPED)? else {
            return Ok(None);
        };

        // 2. The rules they give.
        Signing::parse(&bytes).map(Some)
    }

    /// The rules `bytes` give, whatever their number: the size is [`Signing::load`]'s to bound.
    pub fn parse(bytes: &[u8]) -> Result<Signing, OpError> {
        // 1. Text, then the shape and the version.
        let text = std::str::from_utf8(bytes)
            .map_err(|e| invalid(line_of(bytes, e.valid_up_to()), "is not UTF-8"))?;
        let file: FileText = toml::from_str(text).map_err(|e| {
            let at = e.span().map_or(0, |span| span.start);
            invalid(line_of(bytes, at), e.message())
        })?;
        if *file.version.get_ref() != VERSION {
            let line = line_of(bytes, file.version.span().start);
            let found = file.version.get_ref();
            return Err(invalid(
                line,
                &format!("has version {found}, not {VERSION}"),
            ));
        }

        // 2. Each signer, then the store's key; a key belongs to one table.
        let mut held: Vec<Key> = Vec::new();
        let mut signers = Vec::new();
        for table in file.signer {
            let who = who_of(bytes, &table.who)?;
            let key = key_of(bytes, &table.format, &table.key)?;
            claim(bytes, &mut held, &key, &table.key)?;
            let written = table.who.get_ref().clone();
            signers.push(Signer { who, written, key });
        }
        let store = match file.store {
            Some(table) => {
                let key = key_of(bytes, &table.format, &table.key)?;
                claim(bytes, &mut held, &key, &table.key)?;
                Some(key)
            }
            None => None,
        };

        // 3. Each target: its refs, who signs, and where signatures begin.
        let mut targets = Vec::new();
        for table in file.target {
            targets.push(target_of(bytes, table, store.is_some())?);
        }
        Ok(Signing {
            signers,
            store,
            targets,
        })
    }

    /// The first `[[target]]` that names the ref `name`, which decides.
    pub fn rule(&self, name: &str) -> Option<&Target> {
        self.targets.iter().find(|target| target.names(name))
    }

    /// Whether some `[[target]]` has its `intake` on, so that a move of a ref may be judged.
    pub fn judges_any(&self) -> bool {
        self.targets.iter().any(Target::intake)
    }

    /// The keys of `who`: those of every `[[signer]]` whose `who` matches it, in file order.
    pub fn keys_of(&self, who: &Identity) -> Vec<&Key> {
        (self.signers.iter())
            .filter(|signer| signer.who.matches(who.agent()))
            .map(|signer| &signer.key)
            .collect()
    }

    /// The `who` of the `[[signer]]` that holds the key `key` of `format`, as written: a
    /// pattern such as `claude/*`.
    pub fn owner(&self, format: Format, key: &str) -> Option<&str> {
        (self.signers.iter())
            .find(|signer| signer.key.format == format && signer.key.text == key)
            .map(|signer| signer.written.as_str())
    }

    /// The `who` of the `[[signer]]`, as written, and the fingerprint, of the OpenPGP key whose
    /// fingerprint ends in `keyid` (16 lowercase hex digits): how a key is found that a tool
    /// names by its id. The first in file order.
    pub fn owner_of_openpgp_keyid(&self, keyid: &str) -> Option<(&str, &str)> {
        (self.signers.iter())
            .find(|signer| signer.key.format == Format::Openpgp && signer.key.text.ends_with(keyid))
            .map(|signer| (signer.written.as_str(), signer.key.text.as_str()))
    }

    /// The store's own key, if `[store]` is there.
    pub fn store(&self) -> Option<&Key> {
        self.store.as_ref()
    }
}

/// `signing.toml` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileText {
    version: Spanned<i64>,
    #[serde(default)]
    signer: Vec<SignerText>,
    store: Option<KeyText>,
    #[serde(default)]
    target: Vec<TargetText>,
}

/// One `[[signer]]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignerText {
    who: Spanned<String>,
    format: Spanned<String>,
    key: Spanned<String>,
}

/// A format and a key as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyText {
    format: Spanned<String>,
    key: Spanned<String>,
}

/// One `[[target]]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetText {
    #[serde(rename = "ref")]
    refs: Spanned<Vec<Spanned<String>>>,
    land: Spanned<String>,
    #[serde(default = "yes")]
    intake: bool,
    since: Option<Spanned<String>>,
}

/// The default of `intake`.
fn yes() -> bool {
    true
}

/// What `signing.toml` is read as.
const CAPPED: Capped = Capped {
    name: SIGNING_TOML,
    limit: MAX_SIGNING_BYTES,
    too_large,
};

/// The identities `who` names: a pattern of two segments, `<family>/<instance>`.
fn who_of(text: &[u8], who: &Spanned<String>) -> Result<Pattern, OpError> {
    let line = line_of(text, who.span().start);
    let Some(pattern) = Pattern::parse(who.get_ref()) else {
        return Err(invalid(
            line,
            &format!("has a bad pattern {:?}", who.get_ref()),
        ));
    };
    let segments = pattern.segments().len();
    if segments != 2 {
        let what = format!(
            "has who {:?} of {segments} segments, not <family>/<instance>",
            who.get_ref()
        );
        return Err(invalid(line, &what));
    }
    Ok(pattern)
}

/// The key `key` is in the format `format` names.
fn key_of(text: &[u8], format: &Spanned<String>, key: &Spanned<String>) -> Result<Key, OpError> {
    let line = line_of(text, key.span().start);
    let (kind, written) = match format.get_ref().as_str() {
        "ssh" => {
            let parsed = PublicKey::parse(key.get_ref());
            parsed.map_err(|why| invalid(line, &format!("has an ssh key that {why}")))?;
            (Format::Ssh, key.get_ref())
        }
        "openpgp" => {
            if !is_hex40(key.get_ref()) {
                let what = "has a fingerprint that is not 40 lowercase hex digits";
                return Err(invalid(line, what));
            }
            (Format::Openpgp, key.get_ref())
        }
        other => {
            let line = line_of(text, format.span().start);
            let what = format!("has format {other:?}, not \"ssh\" or \"openpgp\"");
            return Err(invalid(line, &what));
        }
    };
    Ok(Key {
        format: kind,
        text: written.clone(),
    })
}

/// Records that `key`, written at `at`, belongs to the table being read: it is invalid in a
/// second one, which would leave a reader two owners to report.
fn claim(text: &[u8], held: &mut Vec<Key>, key: &Key, at: &Spanned<String>) -> Result<(), OpError> {
    if held.contains(key) {
        let line = line_of(text, at.span().start);
        return Err(invalid(line, "has a key that another table holds"));
    }
    held.push(key.clone());
    Ok(())
}

/// The target `table` gives, `has_store` saying whether the file has a `[store]`.
fn target_of(text: &[u8], table: TargetText, has_store: bool) -> Result<Target, OpError> {
    // 1. The refs: at least one, each a pattern.
    let refs_line = line_of(text, table.refs.span().start);
    if table.refs.get_ref().is_empty() {
        return Err(invalid(refs_line, "has an empty ref"));
    }
    let refs = (table.refs.get_ref().iter())
        .map(|item| {
            let line = line_of(text, item.span().start);
            let pattern = Pattern::parse(item.get_ref())
                .ok_or_else(|| invalid(line, &format!("has a bad pattern {:?}", item.get_ref())))?;
            let first = pattern.segments().first().map(String::as_str);
            if first.is_some_and(|first| UNJUDGED.contains(&first)) {
                return Err(unjudged(line, item.get_ref()));
            }
            Ok(pattern)
        })
        .collect::<Result<Vec<_>, _>>()?;

    // 2. Who signs a land: the store only when the file holds its key.
    let land_line = line_of(text, table.land.span().start);
    let land = match table.land.get_ref().as_str() {
        "lander" => LandBy::Lander,
        "store" if has_store => LandBy::Store,
        "store" => return Err(invalid(land_line, "has land \"store\" and no [store]")),
        other => {
            let what = format!("has land {other:?}, not \"lander\" or \"store\"");
            return Err(invalid(land_line, &what));
        }
    };

    // 3. Where signatures begin: a git commit id.
    let since = match table.since {
        Some(since) if !is_hex40(since.get_ref()) => {
            let line = line_of(text, since.span().start);
            return Err(invalid(
                line,
                "has a since that is not 40 lowercase hex digits",
            ));
        }
        Some(since) => Some(since.into_inner()),
        None => None,
    };
    Ok(Target {
        refs,
        land,
        intake: table.intake,
        since,
    })
}

/// Whether `text` is 40 lowercase hex digits.
fn is_hex40(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `E_POLICY_DENIED` `signing_file_invalid`: `signing.toml` `what`, at `line`.
fn invalid(line: u64, what: &str) -> OpError {
    let message = error::one_line(format!("{SIGNING_TOML} {what} (line {line})"));
    let mut error = refused(ErrorCode::PolicyDenied, REASON, message).with_hint(format!(
        "the operator corrects {SIGNING_TOML} in the store's root (line {line})"
    ));
    error.details.insert("line".to_owned(), line.into());
    error
}

/// `E_POLICY_DENIED` `signing_file_invalid`: a target's pattern `pattern`, at `line`, can name a
/// host tag or a tracking ref, which this build does not judge ([`UNJUDGED`]).
fn unjudged(line: u64, pattern: &str) -> OpError {
    let what = format!("has a target ref {pattern:?} that can name a tag or a tracking ref");
    invalid(line, &what).with_hint(format!(
        "signed tags and tracking refs are not judged: name the branches the target means \
         instead, in {SIGNING_TOML} in the store's root (line {line})"
    ))
}

/// `E_POLICY_DENIED` `signing_file_invalid` for a file of `len` bytes, over the limit. It is not
/// read, so it names the limit instead of a line.
fn too_large(len: u64) -> OpError {
    let mut error = refused(
        ErrorCode::PolicyDenied,
        REASON,
        format!("{SIGNING_TOML} is {len} bytes, more than {MAX_SIGNING_BYTES}"),
    )
    .with_hint(format!(
        "the operator shortens {SIGNING_TOML} in the store's root"
    ));
    error.details.insert("bytes".to_owned(), len.into());
    error
        .details
        .insert("limit".to_owned(), MAX_SIGNING_BYTES.into());
    error
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;
    use swarmops_api::{ErrorCode, Identity, OpError};
    use swarmops_testkit::fs::RecordingFs;
    use swarmops_testkit::signer::public_key;

    use super::{Format, LandBy, MAX_SIGNING_BYTES, Signing};
    use crate::LocalOps;

    /// The fingerprint of the example.
    const FINGERPRINT: &str = "0123456789abcdef0123456789abcdef01234567";

    /// The file of the design's example: every key of it, none left out.
    fn example() -> String {
        format!(
            r#"version = 1

[[signer]]
who = "claude/*"
format = "ssh"
key = "{a}"

[[signer]]
who = "person/ada"
format = "openpgp"
key = "{FINGERPRINT}"

[store]
format = "ssh"
key = "{b}"

[[target]]
ref = ["main", "release/*"]
land = "lander"
intake = true
since = "{FINGERPRINT}"

[[target]]
ref = ["feature/**"]
land = "store"
intake = false
"#,
            a = public_key("a"),
            b = public_key("b"),
        )
    }

    /// A fresh store, its root, and the directory that holds it.
    fn store() -> (tempfile::TempDir, Utf8PathBuf, LocalOps) {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().join("store")).unwrap();
        let (ops, _) = LocalOps::init(&root, "test").unwrap();
        (dir, root, ops)
    }

    /// What the store's signing.toml `text` gives.
    fn load(text: &str) -> Result<Option<Signing>, OpError> {
        let (_dir, root, ops) = store();
        std::fs::write(root.join("signing.toml"), text).unwrap();
        Signing::load(&ops)
    }

    fn who(agent: &str) -> Identity {
        Identity::parse(agent).unwrap()
    }

    /// `error` is `signing_file_invalid` at `line` and names no host path.
    fn assert_invalid(error: &OpError, line: u64) {
        assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "signing_file_invalid", "{error:?}");
        assert_eq!(error.details["line"], line, "{error:?}");
        assert_no_path(error);
    }

    /// Nothing `error` says holds a host path: an absolute one, or the temp directory's.
    fn assert_no_path(error: &OpError) {
        let text = serde_json::to_string(error).unwrap();
        let tmp = std::env::temp_dir();
        assert!(!text.contains(tmp.to_str().unwrap()), "{text}");
        assert!(!text.contains("/store"), "{text}");
    }

    #[test]
    fn the_example_file_reads() {
        let signing = load(&example()).unwrap().expect("a file");

        // 1. The signers: a pattern's key, and a fingerprint.
        let ssh = signing.keys_of(&who("claude/ci"));
        assert_eq!(ssh.len(), 1);
        assert_eq!(
            (ssh[0].format(), ssh[0].text()),
            (Format::Ssh, public_key("a").as_str())
        );
        let pgp = signing.keys_of(&who("person/ada"));
        assert_eq!(
            (pgp[0].format(), pgp[0].text()),
            (Format::Openpgp, FINGERPRINT)
        );
        assert_eq!(
            signing.owner(Format::Ssh, &public_key("a")),
            Some("claude/*")
        );
        assert_eq!(
            signing.owner(Format::Openpgp, FINGERPRINT),
            Some("person/ada")
        );

        // 2. The store's own key; it is no signer's.
        let store = signing.store().expect("a [store]");
        assert_eq!(
            (store.format(), store.text()),
            (Format::Ssh, public_key("b").as_str())
        );
        assert_eq!(signing.owner(Format::Ssh, &public_key("b")), None);

        // 3. The targets: each key of one, and the defaults of the other's.
        for name in ["main", "release/1"] {
            let target = signing.rule(name).expect(name);
            assert_eq!(target.land(), LandBy::Lander, "{name}");
            assert!(target.intake(), "{name}");
            assert_eq!(target.since(), Some(FINGERPRINT), "{name}");
        }
        let feature = signing.rule("feature/a/b").expect("feature/a/b");
        assert_eq!(
            (feature.land(), feature.intake(), feature.since()),
            (LandBy::Store, false, None)
        );
        let minimal = load("version = 1\n[[target]]\nref = [\"x\"]\nland = \"lander\"\n");
        let minimal = minimal.unwrap().unwrap();
        let target = minimal.rule("x").unwrap();
        assert_eq!(
            (target.intake(), target.since()),
            (true, None),
            "the defaults"
        );
        assert_eq!(minimal.store(), None);
    }

    /// A file, as a case: what it is, its text, and the line of its refusal.
    type Case = (&'static str, String, u64);

    /// A file of one `[[signer]]` table with `body` as its keys, from line 3.
    fn signer(body: &str) -> String {
        format!("version = 1\n[[signer]]\n{body}\n")
    }

    /// A `[[signer]]` of the ssh format whose key is `key`, on line 5.
    fn ssh_signer(key: &str) -> String {
        signer(&format!("who = \"a/b\"\nformat = \"ssh\"\nkey = {key:?}"))
    }

    /// A `[[signer]]` of the OpenPGP format whose key is `key`, on line 5.
    fn pgp_signer(key: &str) -> String {
        let keys = format!("who = \"a/b\"\nformat = \"openpgp\"\nkey = {key:?}");
        signer(&keys)
    }

    /// A file of one `[[target]]` table with `body` as its keys, from line 3.
    fn target(body: &str) -> String {
        format!("version = 1\n[[target]]\n{body}\n")
    }

    /// The cases of a version, an unknown key, a `who` and a `ref`.
    fn shape_cases() -> Vec<Case> {
        let body = |who: &str| signer(&format!("who = {who:?}\nformat = \"ssh\"\nkey = \"\""));
        vec![
            ("another version", "# a\nversion = 2\n".to_owned(), 2),
            (
                "an unknown key",
                "version = 1\nowner = \"x\"\n".to_owned(),
                2,
            ),
            (
                "an unknown key of a signer",
                signer("who = \"a/b\"\nformat = \"ssh\"\nkey = \"\"\nx = 1"),
                6,
            ),
            (
                "an unknown key of the store",
                "version = 1\n[store]\nformat = \"ssh\"\nkey = \"\"\nx = 1\n".to_owned(),
                5,
            ),
            (
                "an unknown key of a target",
                target("ref = [\"x\"]\nland = \"lander\"\nx = 1"),
                5,
            ),
            ("a who that is no pattern", body("a/**/b"), 3),
            ("a who with a star beside a name", body("fe*/b"), 3),
            ("a who of one segment", body("claude"), 3),
            ("a who of three segments", body("a/b/c"), 3),
            ("a who that is empty", body(""), 3),
            (
                "a ref that is no pattern",
                target("ref = [\"main\", \"a//b\"]\nland = \"lander\""),
                3,
            ),
            (
                "a ref with a double star in the middle",
                target("ref = [\"a/**/b\"]\nland = \"lander\""),
                3,
            ),
            ("an empty ref", target("ref = []\nland = \"lander\""), 3),
        ]
    }

    /// The cases of a format and of a key.
    fn key_cases() -> Vec<Case> {
        let a = public_key("a");

        // A key whose blob is over 8 KiB, and well formed otherwise.
        let big = {
            use base64::Engine as _;
            let mut blob = 11_u32.to_be_bytes().to_vec();
            blob.extend_from_slice(b"ssh-ed25519");
            blob.extend_from_slice(&9000_u32.to_be_bytes());
            blob.resize(blob.len() + 9000, 7);
            let encoded = base64::engine::general_purpose::STANDARD.encode(blob);
            format!("ssh-ed25519 {encoded}")
        };
        let other_type = a.replacen("ssh-ed25519", "ssh-rsa", 1);
        vec![
            (
                "another format",
                signer(&format!("who = \"a/b\"\nformat = \"pgp\"\nkey = {a:?}")),
                4,
            ),
            (
                "a store of another format",
                format!("version = 1\n[store]\nformat = \"x\"\nkey = {a:?}\n"),
                3,
            ),
            (
                "an ssh key that is no base64",
                ssh_signer("ssh-ed25519 !!!!"),
                5,
            ),
            ("an ssh key of one word", ssh_signer("ssh-ed25519"), 5),
            (
                "an ssh key with text after it",
                ssh_signer(&format!("{a} comment")),
                5,
            ),
            ("an ssh key over 8 KiB", ssh_signer(&big), 5),
            (
                "an ssh key whose first string is not its type",
                ssh_signer(&other_type),
                5,
            ),
            ("an ssh key that is empty", ssh_signer(""), 5),
            (
                "a fingerprint in capitals",
                pgp_signer(&FINGERPRINT.to_uppercase()),
                5,
            ),
            ("a fingerprint too short", pgp_signer(&FINGERPRINT[1..]), 5),
            (
                "a fingerprint too long",
                pgp_signer(&format!("{FINGERPRINT}0")),
                5,
            ),
            (
                "a fingerprint that is not hex",
                pgp_signer(&FINGERPRINT.replace('0', "g")),
                5,
            ),
        ]
    }

    /// The cases of a `land`, a `since`, and a key in two tables.
    fn table_cases() -> Vec<Case> {
        let a = public_key("a");
        let since = |value: &str| {
            let keys = format!("ref = [\"x\"]\nland = \"lander\"\nsince = {value:?}");
            target(&keys)
        };
        let pair = |format: &str, key: &str, second: &str| {
            let table = |who: &str| format!("[[signer]]\nwho = \"{who}\"\nformat = \"{format}\"\n");
            format!("version = 1\n{}key = {key:?}\n{second}", table("a/b"))
        };
        vec![
            ("a since too short", since(&FINGERPRINT[1..]), 5),
            ("a since in capitals", since(&FINGERPRINT.to_uppercase()), 5),
            (
                "a land of another word",
                target("ref = [\"x\"]\nland = \"anyone\""),
                4,
            ),
            (
                "a store land without a store",
                target("ref = [\"x\"]\nland = \"store\""),
                4,
            ),
            (
                "one key in two signers",
                pair(
                    "ssh",
                    &a,
                    &format!("[[signer]]\nwho = \"c/d\"\nformat = \"ssh\"\nkey = {a:?}\n"),
                ),
                9,
            ),
            (
                "one key in a signer and the store",
                pair(
                    "ssh",
                    &a,
                    &format!("[store]\nformat = \"ssh\"\nkey = {a:?}\n"),
                ),
                8,
            ),
            (
                "one fingerprint in two signers",
                pair(
                    "openpgp",
                    FINGERPRINT,
                    &format!(
                        "[[signer]]\nwho = \"c/d\"\nformat = \"openpgp\"\nkey = {FINGERPRINT:?}\n"
                    ),
                ),
                9,
            ),
        ]
    }

    #[test]
    fn each_invalid_file_names_its_line() {
        let cases = [shape_cases(), key_cases(), table_cases()].concat();
        for (what, text, line) in cases {
            let error = load(&text).expect_err(what);
            assert_eq!(
                error.code,
                ErrorCode::PolicyDenied.as_str(),
                "{what}: {error:?}"
            );
            assert_eq!(
                error.details["reason"], "signing_file_invalid",
                "{what}: {error:?}"
            );
            assert_eq!(error.details["line"], line, "{what}: {error:?}");
            assert_no_path(&error);
        }

        // A file that is not UTF-8 is refused at the line of its first bad byte.
        let (_dir, root, ops) = store();
        std::fs::write(root.join("signing.toml"), b"version = 1\n# \xff\n").unwrap();
        assert_invalid(&Signing::load(&ops).unwrap_err(), 2);
    }

    /// The same key in two tables of another format, or two keys in two tables, is no clash.
    #[test]
    fn two_keys_are_no_clash() {
        let (a, b) = (public_key("a"), public_key("b"));
        let table = |who: &str, key: &str| {
            format!("[[signer]]\nwho = \"{who}\"\nformat = \"ssh\"\nkey = {key:?}\n")
        };
        let text = format!("version = 1\n{}{}", table("a/b", &a), table("c/d", &b));
        assert!(load(&text).is_ok());
    }

    /// A field of the wrong type or missing, and TOML that is none, are refused at a line.
    #[test]
    fn a_file_of_the_wrong_shape_names_a_line() {
        for text in [
            "version = \n",
            "version = 1\n[[signer]]\nwho = \"a/b\"\nformat = \"ssh\"\n",
            "version = 1\n[[target]]\nref = [\"x\"]\n",
            "version = 1\n[[target]]\nland = \"lander\"\n",
            "version = 1\n[[target]]\nref = [\"x\"]\nland = \"lander\"\nintake = \"yes\"\n",
            "version = 1\n[[target]]\nref = \"x\"\nland = \"lander\"\n",
            "[[signer]]\nwho = \"a/b\"\nformat = \"ssh\"\nkey = \"x\"\n",
        ] {
            let error = load(text).expect_err(text);
            assert_eq!(
                error.details["reason"], "signing_file_invalid",
                "{text}: {error:?}"
            );
            assert!(
                error.details["line"].as_u64().is_some_and(|line| line >= 1),
                "{text}: {error:?}"
            );
            assert_no_path(&error);
        }
    }

    #[test]
    fn no_file_is_no_rule() {
        let (_dir, _root, ops) = store();
        assert_eq!(Signing::load(&ops).unwrap(), None);

        // A file with nothing in it names no target and no key.
        let empty = load("version = 1\n").unwrap().expect("a file");
        assert_eq!(empty.rule("main"), None);
        assert_eq!(empty.keys_of(&who("claude/ci")).len(), 0);
        assert_eq!(empty.store(), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_is_not_no_rule() {
        let (_dir, root, ops) = store();
        std::os::unix::fs::symlink("nowhere", root.join("signing.toml")).unwrap();
        let error = Signing::load(&ops).unwrap_err();
        let codes = [ErrorCode::Io.as_str(), ErrorCode::StoreCorrupt.as_str()];
        assert!(codes.contains(&error.code.as_str()), "{error:?}");
        assert_eq!(error.details["store_file"], "signing.toml", "{error:?}");
    }

    #[test]
    fn a_directory_named_signing_toml_is_not_no_rule() {
        let (_dir, root, ops) = store();
        std::fs::create_dir(root.join("signing.toml")).unwrap();
        let error = Signing::load(&ops).unwrap_err();
        let codes = [ErrorCode::Io.as_str(), ErrorCode::StoreCorrupt.as_str()];
        assert!(codes.contains(&error.code.as_str()), "{error:?}");
        assert_eq!(error.details["store_file"], "signing.toml", "{error:?}");
    }

    #[test]
    fn a_file_over_the_limit_is_not_read() {
        // 1. The limit itself is read.
        let limit = usize::try_from(MAX_SIGNING_BYTES).unwrap();
        let mut text = "version = 1\n".to_owned();
        text.push_str(&"#".repeat(limit - text.len()));
        assert!(load(&text).is_ok());

        // 2. One byte over is refused, with no line, and the seam's whole-file read never ran.
        text.push('#');
        let (_dir, root, _ops) = store();
        std::fs::write(root.join("signing.toml"), &text).unwrap();
        let (fs, calls) = RecordingFs::new();
        let ops = LocalOps::open_on(&root, fs);
        calls();
        let error = Signing::load(&ops).unwrap_err();
        assert_eq!(error.code, ErrorCode::PolicyDenied.as_str(), "{error:?}");
        assert_eq!(error.details["reason"], "signing_file_invalid", "{error:?}");
        assert_eq!(error.details["limit"], MAX_SIGNING_BYTES, "{error:?}");
        assert_eq!(error.details["bytes"], MAX_SIGNING_BYTES + 1, "{error:?}");
        assert!(!error.details.contains_key("line"), "{error:?}");
        assert_no_path(&error);
        let calls = calls();
        assert!(
            !calls.contains(&"read signing.toml".to_owned()),
            "{calls:?}"
        );
    }

    #[test]
    fn the_first_matching_target_decides() {
        let text = format!(
            r#"version = 1
[store]
format = "ssh"
key = "{}"

[[target]]
ref = ["release/*"]
land = "lander"
intake = false

[[target]]
ref = ["release/1", "main"]
land = "store"
since = "{FINGERPRINT}"

[[target]]
ref = ["topic", "topic/**"]
land = "lander"
"#,
            public_key("s")
        );
        let signing = load(&text).unwrap().unwrap();

        // 1. A ref two tables name: the first; one only the second names: the second.
        let first = signing.rule("release/1").unwrap();
        assert_eq!(
            (first.land(), first.intake(), first.since()),
            (LandBy::Lander, false, None)
        );
        let second = signing.rule("main").unwrap();
        assert_eq!(
            (second.land(), second.intake(), second.since()),
            (LandBy::Store, true, Some(FINGERPRINT))
        );

        // 2. A ref the last table names by its pattern, and one no table names.
        assert_eq!(signing.rule("topic").unwrap().land(), LandBy::Lander);
        assert_eq!(signing.rule("topic/a").unwrap().land(), LandBy::Lander);
        let narrow = load("version = 1\n[[target]]\nref = [\"main\"]\nland = \"lander\"\n");
        let narrow = narrow.unwrap().unwrap();
        assert_eq!(narrow.rule("mainline"), None);
        assert_eq!(narrow.rule("main/x"), None);
    }

    /// A target whose pattern can name a host tag (`tags/...`) or a tracking ref
    /// (`remote/...`), which a fetch writes without a judge, makes the file invalid at the
    /// pattern's line: a first segment `tags`, `remote`, `*` or `**`. A branch pattern reads.
    #[test]
    fn a_target_that_can_name_a_tag_or_a_tracking_ref_is_invalid() {
        let refused = [
            "tags/*",
            "tags/v1",
            "tags/**",
            "remote/**",
            "remote/origin/main",
            "*",
            "**",
            "*/main",
            "*/*",
        ];
        for pattern in refused {
            let text = format!("version = 1\n[[target]]\nref = [\n\"main\",\n{pattern:?},\n]\n");
            let text = format!("{text}land = \"lander\"\n");
            let error = load(&text).expect_err(pattern);
            assert_invalid(&error, 5);
            assert!(error.message.contains(pattern), "{pattern}: {error:?}");
            let hint = error.hint.as_deref().unwrap_or_default();
            assert!(hint.contains("tags and tracking refs"), "{pattern}: {hint}");
        }
        for pattern in [
            "main",
            "release/*",
            "feature/**",
            "tagsx",
            "release/tags/*",
            "a/remote",
        ] {
            let text = format!("version = 1\n[[target]]\nref = [{pattern:?}]\nland = \"lander\"\n");
            assert!(load(&text).unwrap().is_some(), "{pattern}");
        }
    }

    #[test]
    fn a_who_pattern_gives_each_instance_the_key() {
        let (a, b, c) = (public_key("a"), public_key("b"), public_key("c"));
        let text = format!(
            r#"version = 1
[[signer]]
who = "claude/*"
format = "ssh"
key = "{a}"
[[signer]]
who = "claude/ci"
format = "ssh"
key = "{b}"
[[signer]]
who = "person/ada"
format = "ssh"
key = "{c}"
"#
        );
        let signing = load(&text).unwrap().unwrap();
        let texts = |agent: &str| -> Vec<String> {
            let keys = signing.keys_of(&who(agent));
            keys.into_iter().map(|key| key.text().to_owned()).collect()
        };

        // 1. Each instance of the family has the pattern's key; the exact table adds its own
        // after it, in file order.
        assert_eq!(texts("claude/x"), std::slice::from_ref(&a));
        assert_eq!(texts("claude/y"), std::slice::from_ref(&a));
        assert_eq!(texts("claude/ci"), [a.clone(), b.clone()]);
        assert_eq!(texts("person/ada"), std::slice::from_ref(&c));
        assert_eq!(texts("person/bob").len(), 0);
        assert_eq!(texts("other/x").len(), 0);

        // 2. A key belongs to one table: its owner is that table's who, as written.
        assert_eq!(signing.owner(Format::Ssh, &a), Some("claude/*"));
        assert_eq!(signing.owner(Format::Ssh, &b), Some("claude/ci"));
        assert_eq!(signing.owner(Format::Ssh, &c), Some("person/ada"));
        assert_eq!(signing.owner(Format::Ssh, &public_key("d")), None);
        assert_eq!(signing.owner(Format::Openpgp, &a), None);
    }

    #[test]
    fn an_error_holds_no_path_and_names_signing_toml() {
        let long = format!("version = 1\n{}", "#".repeat(1 << 20));
        for text in [
            "version = 2\n",
            "version = \n",
            "version = 1\nx = 1\n",
            long.as_str(),
        ] {
            let error = load(text).unwrap_err();
            assert!(error.message.contains("signing.toml"), "{error:?}");
            assert!(!error.message.contains("access.toml"), "{error:?}");
            assert!(!error.message.contains('\n'), "{error:?}");
            assert_no_path(&error);
            assert!(error.hint.is_some(), "{error:?}");
        }
    }
}
