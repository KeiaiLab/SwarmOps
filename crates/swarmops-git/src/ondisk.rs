//! git's formats on disk, read and written with this crate's own code: what [`GixSource`] and
//! [`GixSink`] stand on, and the SHA-1 behind [`git_hash`].
//!
//! Every module here is plain safe Rust over the standard library alone and names nothing of the
//! crate outside this directory (a sibling is `super::<name>`), so that they are a crate of
//! their own for the Rattle build, with this file as its root (`rattle/build.sh`), and so that
//! their unit tests run there as they do under Cargo. Each `#[path]` below is what lets the file
//! be that root and a module of this crate at once: it reads the same from both.
//!
//! - [`sha1dc`]: SHA-1 with git's collision detection.
//! - [`zlib`]: zlib streams inflated and deflated.
//! - [`config`]: git's configuration files read.
//! - [`discover`]: the git directory behind a path, and its common directory.
//! - [`refname`]: the names git takes for a ref.
//! - [`refs`]: loose refs and `packed-refs` read.
//! - [`loose`]: loose objects read and written.
//! - [`pack`]: packs and their indexes read.
//! - [`odb`]: an object directory with its packs and its alternates.
//!
//! [`GixSource`]: ../struct.GixSource.html
//! [`GixSink`]: ../struct.GixSink.html
//! [`git_hash`]: ../fn.git_hash.html

#[path = "ondisk/config.rs"]
pub mod config;
#[path = "ondisk/discover.rs"]
pub mod discover;
#[path = "ondisk/loose.rs"]
pub mod loose;
#[path = "ondisk/odb.rs"]
pub mod odb;
#[path = "ondisk/pack.rs"]
pub mod pack;
#[path = "ondisk/refname.rs"]
pub mod refname;
#[path = "ondisk/refs.rs"]
pub mod refs;
#[path = "ondisk/sha1dc.rs"]
pub mod sha1dc;
#[path = "ondisk/zlib.rs"]
pub mod zlib;
