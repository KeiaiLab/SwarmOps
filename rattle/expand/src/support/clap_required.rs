//! `required`: takes the value of an argument that has one.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Takes the value of the argument `id`, which the parser has seen to.
pub(super) fn required<T>(
    matches: &mut ::clap::ArgMatches,
    id: &str,
) -> Result<T, ::clap::Error>
where
    T: ::core::any::Any + Clone + Send + Sync + 'static,
{
    matches.remove_one::<T>(id).ok_or_else(|| {
        let message = format!("the following required argument was not provided: {id}");
        ::clap::Error::raw(::clap::error::ErrorKind::MissingRequiredArgument, message)
    })
}
