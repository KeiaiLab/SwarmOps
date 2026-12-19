//! `missing`: the error for a subcommand that was not given.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// The error for a subcommand that was not given.
pub(super) fn missing() -> ::clap::Error {
    ::clap::Error::raw(
        ::clap::error::ErrorKind::MissingSubcommand,
        "a subcommand is required but one was not provided",
    )
}
