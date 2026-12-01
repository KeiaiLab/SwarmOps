//! SwarmOps core: object ids, repository paths and the canonical object codec, with the
//! bounds-checked cursor ([`bytes::Reader`]) that the codec and the store's journal decode with.
//!
//! This crate performs no I/O. The byte layouts it produces are the hash
//! contract of the whole system (see the storage-core design spec).

pub mod bytes;
pub mod check_key;
pub mod error;
pub mod id;
pub mod object;
pub mod path;
pub mod portable;

pub use check_key::{
    CHECK_KEY_DOMAIN, CheckInputs, CheckKeyV1, INPUT_DIGEST_DOMAIN, MAX_KEY_INPUT_ENTRIES,
    check_key_v1, input_digest_v1,
};
pub use error::{IdError, KeyError, PathError};
pub use id::{
    BlobId, ChangesetId, Hashed, ObjectHasher, ObjectId, ObjectKind, TreeId, hash_object,
};
pub use object::{
    Changeset, CodecError, DeltaEntry, DeltaOp, EntryKind, EntryTarget, LeafKind, Signature, Tree,
    TreeEntry,
};
pub use path::RepoPath;
