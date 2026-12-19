//! `unrecognized`: the error for a subcommand no variant has.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// The error for the subcommand `name`, which no variant has.
pub(super) fn unrecognized(name: &str) -> ::clap::Error {
    let message = format!("the subcommand '{name}' wasn't recognized");
    ::clap::Error::raw(::clap::error::ErrorKind::InvalidSubcommand, message)
}
