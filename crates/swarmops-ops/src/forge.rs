//! The forge a remote lives on (M41-1): `github`, `forgejo` or `gitea`, and the base address of
//! its API, both recorded in `remotes.toml` by `remote add` and `remote set`.
//!
//! This build makes no request to a forge: it records which forge a remote names, and gives the
//! bridge commands the one function they open their remote through, [`LocalOps::forge_remote`].
//! It answers a remote that names none (a plain git remote) with `E_INVALID_ARG`
//! `forge_unset`, so that no bridge command ever guesses a forge from a URL.
//!
//! The keys are checked where they are used, not where the file is read: a mistaken `forge` or
//! `api` must not stop `fetch`, `push`, `sync` and `remote list` for every remote. The same
//! rules run before `remote add` and `remote set` write them.
//!
//! The seam the bridge commands call (M41-2): a remote opened here becomes a [`ForgeClient`]
//! over a [`ForgeTransport`] (the CLI's curl; `Recorded` in a test), which reads the remote's
//! token at each request, sends it under the remote's API base and nowhere else, and puts it in
//! no record, log line or envelope. A remote's token comes from the variable or the file it
//! names, never from a login (`auth login`), whose tokens serve git transfers alone.
//!
//! ```text
//!   forge_remote(name) ──▶ ForgeRemote (kind, base, token source; owned, no lock held)
//!     .client(transport, env) ──▶ ForgeClient
//!       .call(method, path, body) / .follow(address)
//!         token read ──▶ address under the base ──▶ ForgeCall ──▶ transport.send
//! ```

mod address;
mod base;
mod client;
#[cfg(any(test, feature = "test-hooks"))]
mod recorded;

use swarmops_api::{ErrorCode, ForgeKind, OpError};

use crate::auth::{self, TokenRef};
use crate::error;
use crate::local::{LocalOps, Recording, Resolved};
use crate::native;

pub use address::segment;
pub use base::{ApiBase, ForgeRemote};
pub use client::{
    ForgeAnswer, ForgeCall, ForgeClient, ForgeFailed, ForgeTransport, MAX_FORGE_ANSWER_BYTES,
    MAX_FORGE_BODY_BYTES, Method, ascii_json,
};
#[cfg(any(test, feature = "test-hooks"))]
pub use recorded::{Recorded, RecordedCall};

/// [`ForgeClient::call`]'s address for `path` under the base `base`, for the fuzz targets;
/// `None` when the base or the path is refused.
#[cfg(feature = "fuzzing")]
pub fn fuzz_path(base: &str, path: &str) -> Option<String> {
    address::of_path(&ApiBase::parse(base).ok()?, path)
}

/// [`ForgeClient::follow`]'s address for `address` under the base `base`, for the fuzz
/// targets; `None` when the base or the address is refused.
#[cfg(feature = "fuzzing")]
pub fn fuzz_follow(base: &str, address: &str) -> Option<String> {
    address::followed(&ApiBase::parse(base).ok()?, address)
}

/// The hint of a refusal that a setting of the forge would answer.
fn set_hint(remote: &str) -> String {
    error::hint(format!(
        "swarmops remote set {} --forge <github|forgejo|gitea> --api <address>",
        error::shell_word(remote)
    ))
}

/// `E_INVALID_ARG` for a forge setting: `reason` as `details.reason`, the `key` of
/// `remotes.toml` it is about as `details.key`, and `message`.
pub(crate) fn refused(reason: &str, key: &str, message: impl Into<String>) -> OpError {
    let details = error::details([("reason", reason.into()), ("key", key.into())]);
    error::error(ErrorCode::InvalidArg, message).with_details(details)
}

/// `E_INVALID_ARG` `forge_pair`: the forge and its API address are named together, and `key` is
/// the one that is missing.
pub(crate) fn pair(key: &str) -> OpError {
    let (missing, named) = if key == "api" {
        ("api", "forge")
    } else {
        ("forge", "api")
    };
    refused(
        "forge_pair",
        missing,
        format!("a forge and its API address come together: {named} is named, {missing} is not"),
    )
    .with_hint("name both --forge <github|forgejo|gitea> and --api <address>, or neither")
}

/// `E_INVALID_ARG` `forge_native`: a `so://` remote has no forge.
pub(crate) fn native() -> OpError {
    refused(
        "forge_native",
        "forge",
        "a so:// remote is native sync's and takes no forge",
    )
    .with_hint("name the forge of a git remote: https, ssh or the scp form")
}

/// The forge a request names, checked: `None` when it names neither the kind nor the base,
/// the kind with its base when it names both, and `forge_pair` or `forge_api` otherwise.
pub(crate) fn named(
    forge: Option<ForgeKind>,
    api: Option<&str>,
) -> Result<Option<(ForgeKind, ApiBase)>, OpError> {
    match (forge, api) {
        (None, None) => Ok(None),
        (Some(_), None) => Err(pair("api")),
        (None, Some(_)) => Err(pair("forge")),
        (Some(kind), Some(api)) => Ok(Some((kind, ApiBase::parse(api)?))),
    }
}

impl Recording<'_> {
    /// The remote `remote`, read as one that names a forge: the one function every bridge
    /// command opens its remote through. It holds no lock, and returns an owned value, so a
    /// command reads its remote, releases, and only then calls the forge.
    ///
    /// A remote the store does not record is `E_REMOTE_NOT_FOUND`. Every other refusal is
    /// `E_INVALID_ARG` with `details.remote` and a `details.reason`: `forge_unset` (a plain git
    /// remote), `forge_pair` (a forge without its API address or the reverse, `details.key`
    /// naming the missing one), `forge_unknown` (a kind this build does not know,
    /// `details.forge`), `forge_api` (a base the rules refuse, `details.key`) and
    /// `forge_native` (a `so://` remote), `token_source` (both a token variable and a token
    /// file) and `token_file_path` (a token file's path that is not absolute).
    pub fn forge_remote(&self, remote: &str) -> Result<ForgeRemote, OpError> {
        let info = self.remote(remote)?;
        let name = info.name.as_str();
        let in_remote = |mut e: OpError| {
            e.details.insert("remote".to_owned(), name.into());
            e
        };

        // 1. What it names: a kind and a base together, or neither (a plain git remote).
        let (kind, api) = match (info.forge.as_deref(), info.api.as_deref()) {
            (Some(kind), Some(api)) => (kind, api),
            (None, None) => {
                let unset = refused(
                    "forge_unset",
                    "forge",
                    format!("the remote {name:?} names no forge: it is a plain git remote"),
                );
                return Err(in_remote(unset).with_hint(set_hint(name)));
            }
            (Some(_), None) => return Err(in_remote(pair("api")).with_hint(set_hint(name))),
            (None, Some(_)) => return Err(in_remote(pair("forge")).with_hint(set_hint(name))),
        };

        // 2. The kind this build knows, and a base the rules take.
        let Some(known) = ForgeKind::named(kind) else {
            let unknown = refused(
                "forge_unknown",
                "forge",
                format!("the remote {name:?} names a forge this build does not know"),
            );
            let mut unknown = in_remote(unknown);
            unknown.details.insert("forge".to_owned(), kind.into());
            return Err(unknown.with_hint(set_hint(name)));
        };
        let base = ApiBase::parse(api).map_err(in_remote)?;
        if native::url::is_native(&info.url) {
            return Err(in_remote(native()));
        }

        // 3. Where its token is: a variable or a file, one at most, the file by an absolute path.
        let source = match (info.token_env.as_deref(), info.token_file.as_deref()) {
            (Some(_), Some(_)) => {
                let both = refused(
                    "token_source",
                    "token_file",
                    format!("the remote {name:?} names both a token variable and a token file"),
                );
                let fix = format!(
                    "swarmops remote set {} --token-env VAR, or --token-file PATH",
                    error::shell_word(name)
                );
                return Err(in_remote(both).with_hint(error::hint(fix)));
            }
            (Some(var), None) => Some(TokenRef::Env(var.to_owned())),
            (None, Some(path)) => {
                auth::check_token_file_path(path).map_err(in_remote)?;
                Some(TokenRef::File(path.into()))
            }
            (None, None) => None,
        };
        Ok(ForgeRemote::new(info.name.clone(), known, base, source))
    }
}

impl LocalOps {
    /// [`Recording::forge_remote`] as a request of its own.
    pub fn forge_remote(&self, remote: &str) -> Result<ForgeRemote, OpError> {
        self.recording(&Resolved::default()).forge_remote(remote)
    }
}

/// `E_INVALID_ARG` `forge_unsupported`: a bridge command that has no implementation for a
/// forge of `kind`, as `op` names it.
pub fn unsupported(kind: ForgeKind, op: &str) -> OpError {
    let details = error::details([
        ("reason", "forge_unsupported".into()),
        ("forge", kind.as_str().into()),
        ("op", op.into()),
    ]);
    error::error(
        ErrorCode::InvalidArg,
        format!("{op} is not implemented for a {} remote", kind.as_str()),
    )
    .with_details(details)
}
