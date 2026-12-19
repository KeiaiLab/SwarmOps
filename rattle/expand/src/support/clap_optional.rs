//! `optional`: reads a subcommand that may be left out.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Reads the subcommand of `matches` if it is one of `T`'s.
pub(super) fn optional<T>(matches: &mut ::clap::ArgMatches) -> Result<Option<T>, ::clap::Error>
where
    T: ::clap::FromArgMatches + ::clap::Subcommand,
{
    if matches.subcommand_name().is_some_and(T::has_subcommand) {
        T::from_arg_matches_mut(matches).map(Some)
    } else {
        Ok(None)
    }
}
