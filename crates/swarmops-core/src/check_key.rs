//! The check key and the input digest, version 1 (M32-1): two derived ids, each under a domain
//! of its own, by the hash recipe of [`crate::hash_object`] (`blake3(domain ‖ u64le(len) ‖
//! payload)`) with their domains in place of an object kind's. They name no stored object, so
//! [`crate::ObjectKind`] has no variant for them.
//!
//! These recipes are part of the hash contract and frozen: the golden vectors in
//! `tests/golden/check_inputs_v1_*.hex` and `check_key_v1_*.hex` pin every byte. A different
//! recipe later is a new domain, `v2`, and a new function; these two never change.
//!
//! ```text
//! input digest   domain "swarmops:check-inputs:v1\0"
//!   payload = u8 form ‖ body
//!     form 0  the whole tree   the tree's id (32)
//!     form 1  entries          u64le(count) ‖ each, in bytewise path order, no path twice:
//!                              u64le(path_len) ‖ path ‖ u8 kind (0 file, 1 exec, 2 symlink) ‖
//!                              id (32)
//!
//! check key      domain "swarmops:check-key:v1\0"
//!   payload = for each field present, in tag order: u8 tag ‖ u64le(len) ‖ bytes
//!     tag 1  name            always       UTF-8
//!     tag 2  definition      check file   32 bytes, the digest of the check's definition;
//!                                         absent for an outside result
//!     tag 3  inputs          always       32 bytes, the input digest
//!     tag 4  needs           if any       u64le(count) ‖ sorted by name: u64le(len) name ‖ key (32)
//!     tag 5  variant values  if any       u64le(count) ‖ sorted by name: u64le(len) name ‖
//!                                         u64le(len) value
//!     tag 6  image digest    if any       UTF-8
//!     tag 7  variables       if any       as tag 5
//!     tag 8  labels          if any       u64le(count) ‖ sorted bytewise: u64le(len) label
//!     tag 9  env stamp       if any       UTF-8, 1 to 128 bytes
//! ```
//!
//! A field that is absent is left out, never written empty: given but empty, it is a
//! [`KeyError`]. The key of a result recorded from outside has no tag 2; a check file's key always
//! has it, even of all-zero bytes, so the two never meet.

use crate::bytes::to_u64;
use crate::error::KeyError;
use crate::object::LeafKind;

/// What every input digest's hash starts with: its domain and version.
pub const INPUT_DIGEST_DOMAIN: &[u8] = b"swarmops:check-inputs:v1\0";

/// What every check key's hash starts with: its domain and version.
pub const CHECK_KEY_DOMAIN: &[u8] = b"swarmops:check-key:v1\0";

/// The most entries a check's inputs may list for a digest: part of the recipe. A check whose
/// patterns match more is keyed as its whole tree.
pub const MAX_KEY_INPUT_ENTRIES: usize = 100_000;

/// The most bytes of an environment stamp.
const MAX_ENV_STAMP_BYTES: usize = 128;

/// The form byte of a whole tree.
const FORM_WHOLE: u8 = 0;

/// The form byte of a list of entries.
const FORM_ENTRIES: u8 = 1;

/// What a check reads of a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckInputs<'a> {
    /// The whole tree: a check with no inputs, or one whose inputs match too many entries to
    /// list.
    Whole {
        /// The tree's id.
        tree: [u8; 32],
    },
    /// The entries its patterns match, in bytewise path order, no path twice, none a directory.
    /// A symlink is keyed by its blob, the link's own text, and never by what it points at.
    Entries(&'a [(&'a str, LeafKind, [u8; 32])]),
}

/// The fields of a check key, version 1. The optional ones are `None` when absent; none is
/// ever `Some` of nothing.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct CheckKeyV1<'a> {
    /// The check's name.
    pub name: &'a str,
    /// The digest of the check's definition; `None` for the result of a check recorded from
    /// outside, which has no definition.
    pub definition: Option<[u8; 32]>,
    /// The input digest ([`input_digest_v1`]).
    pub inputs: [u8; 32],
    /// The checks it needs and their keys, sorted bytewise by name, none twice.
    pub needs: Option<&'a [(&'a str, [u8; 32])]>,
    /// The values of its variants by name, sorted bytewise, none twice.
    pub variants: Option<&'a [(&'a str, &'a str)]>,
    /// The digest of its image.
    pub image: Option<&'a str>,
    /// The values of its declared variables by name, sorted bytewise, none twice.
    pub variables: Option<&'a [(&'a str, &'a str)]>,
    /// Its labels, sorted bytewise, none twice.
    pub labels: Option<&'a [&'a str]>,
    /// The runner's environment stamp: 1 to 128 bytes.
    pub env_stamp: Option<&'a str>,
}

impl<'a> CheckKeyV1<'a> {
    /// The key of the check `name` with `definition` and `inputs`, and no optional field.
    pub fn new(name: &'a str, definition: Option<[u8; 32]>, inputs: [u8; 32]) -> Self {
        Self {
            name,
            definition,
            inputs,
            needs: None,
            variants: None,
            image: None,
            variables: None,
            labels: None,
            env_stamp: None,
        }
    }
}

/// `blake3(domain ‖ u64le(len) ‖ payload)`.
fn derive(domain: &[u8], payload: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(&to_u64(payload.len()).to_le_bytes());
    hasher.update(payload);
    *hasher.finalize().as_bytes()
}

/// Appends `u64le(n)`.
fn put_len(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&to_u64(n).to_le_bytes());
}

/// Appends `u64le(len) ‖ bytes`.
fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_len(out, bytes.len());
    out.extend_from_slice(bytes);
}

/// Appends a field: `tag ‖ u64le(len) ‖ body`.
fn put_field(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    put_bytes(out, body);
}

/// Whether `names` ascend strictly, bytewise: sorted, none twice.
fn strictly_ascending<'n>(names: impl Iterator<Item = &'n str>) -> bool {
    let mut last: Option<&str> = None;
    for name in names {
        if last.is_some_and(|last| last.as_bytes() >= name.as_bytes()) {
            return false;
        }
        last = Some(name);
    }
    true
}

/// The digest of what a check reads: `blake3("swarmops:check-inputs:v1\0" ‖ u64le(len) ‖
/// payload)`, the payload a form byte and its body (the module's table).
///
/// A check with no inputs is [`CheckInputs::Whole`]; inputs that match nothing are form 1 with a
/// count of 0. A symlink keys its blob, the link's text, never its target.
///
/// # Errors
///
/// [`KeyError::TooManyEntries`] for more than [`MAX_KEY_INPUT_ENTRIES`] entries, and
/// [`KeyError::Unsorted`] for entries not in strictly ascending bytewise path order.
pub fn input_digest_v1(inputs: &CheckInputs<'_>) -> Result<[u8; 32], KeyError> {
    let mut payload = Vec::new();
    match inputs {
        CheckInputs::Whole { tree } => {
            payload.push(FORM_WHOLE);
            payload.extend_from_slice(tree);
        }
        CheckInputs::Entries(entries) => {
            if entries.len() > MAX_KEY_INPUT_ENTRIES {
                return Err(KeyError::TooManyEntries(entries.len()));
            }
            if !strictly_ascending(entries.iter().map(|(path, _, _)| *path)) {
                return Err(KeyError::Unsorted("entries"));
            }
            payload.push(FORM_ENTRIES);
            put_len(&mut payload, entries.len());
            for (path, kind, id) in *entries {
                put_bytes(&mut payload, path.as_bytes());
                payload.push(kind.as_u8());
                payload.extend_from_slice(id);
            }
        }
    }
    Ok(derive(INPUT_DIGEST_DOMAIN, &payload))
}

/// The pairs of tag 5 or 7: the count, then each name and value with its length.
fn pairs(what: &'static str, pairs: &[(&str, &str)]) -> Result<Vec<u8>, KeyError> {
    if pairs.is_empty() {
        return Err(KeyError::Empty(what));
    }
    if !strictly_ascending(pairs.iter().map(|(name, _)| *name)) {
        return Err(KeyError::Unsorted(what));
    }
    let mut body = Vec::new();
    put_len(&mut body, pairs.len());
    for (name, value) in pairs {
        put_bytes(&mut body, name.as_bytes());
        put_bytes(&mut body, value.as_bytes());
    }
    Ok(body)
}

/// The check key, version 1: `blake3("swarmops:check-key:v1\0" ‖ u64le(len) ‖ payload)`, the
/// payload the fields present in tag order (the module's table). Tags 1 and 3 are always there,
/// tag 2 unless `k.definition` is `None`, the others when `Some`.
///
/// # Errors
///
/// [`KeyError::Empty`] for a `Some` of no needs, variants, variables, labels or image, or an
/// empty stamp; [`KeyError::StampTooLong`] for a stamp of over 128 bytes; [`KeyError::Unsorted`]
/// for needs, pairs or labels not in strictly ascending bytewise order.
pub fn check_key_v1(k: &CheckKeyV1<'_>) -> Result<[u8; 32], KeyError> {
    let mut payload = Vec::new();
    put_field(&mut payload, 1, k.name.as_bytes());
    if let Some(definition) = &k.definition {
        put_field(&mut payload, 2, definition);
    }
    put_field(&mut payload, 3, &k.inputs);

    if let Some(needs) = k.needs {
        if needs.is_empty() {
            return Err(KeyError::Empty("needs"));
        }
        if !strictly_ascending(needs.iter().map(|(name, _)| *name)) {
            return Err(KeyError::Unsorted("needs"));
        }
        let mut body = Vec::new();
        put_len(&mut body, needs.len());
        for (name, key) in needs {
            put_bytes(&mut body, name.as_bytes());
            body.extend_from_slice(key);
        }
        put_field(&mut payload, 4, &body);
    }
    if let Some(variants) = k.variants {
        put_field(&mut payload, 5, &pairs("variant values", variants)?);
    }
    if let Some(image) = k.image {
        if image.is_empty() {
            return Err(KeyError::Empty("image digest"));
        }
        put_field(&mut payload, 6, image.as_bytes());
    }
    if let Some(variables) = k.variables {
        put_field(&mut payload, 7, &pairs("variables", variables)?);
    }
    if let Some(labels) = k.labels {
        if labels.is_empty() {
            return Err(KeyError::Empty("labels"));
        }
        if !strictly_ascending(labels.iter().copied()) {
            return Err(KeyError::Unsorted("labels"));
        }
        let mut body = Vec::new();
        put_len(&mut body, labels.len());
        for label in labels {
            put_bytes(&mut body, label.as_bytes());
        }
        put_field(&mut payload, 8, &body);
    }
    if let Some(stamp) = k.env_stamp {
        if stamp.is_empty() {
            return Err(KeyError::Empty("environment stamp"));
        }
        if stamp.len() > MAX_ENV_STAMP_BYTES {
            return Err(KeyError::StampTooLong(stamp.len()));
        }
        put_field(&mut payload, 9, stamp.as_bytes());
    }
    Ok(derive(CHECK_KEY_DOMAIN, &payload))
}
