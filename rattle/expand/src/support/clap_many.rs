//! `many`: takes the values of an argument that may have several.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Takes the values of the argument `id`; none when it was not given.
pub(super) fn many<T>(matches: &mut ::clap::ArgMatches, id: &str) -> Vec<T>
where
    T: ::core::any::Any + Clone + Send + Sync + 'static,
{
    matches
        .remove_many::<T>(id)
        .map_or_else(Vec::new, Iterator::collect)
}
