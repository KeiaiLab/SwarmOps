//! `refresh`: updates a subcommand that may be left out.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Updates `value` from `matches`, or reads it when there is none yet.
pub(super) fn refresh<T>(
    value: &mut Option<T>,
    matches: &mut ::clap::ArgMatches,
) -> Result<(), ::clap::Error>
where
    T: ::clap::FromArgMatches,
{
    if let Some(value) = value {
        value.update_from_arg_matches_mut(matches)
    } else {
        *value = Some(T::from_arg_matches_mut(matches)?);
        Ok(())
    }
}
