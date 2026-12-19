//! `subcommands`: adds the subcommands of a type to a command.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Adds the subcommands of `T` to `command`.
pub(super) fn subcommands<T>(command: ::clap::Command, update: bool) -> ::clap::Command
where
    T: ::clap::Subcommand,
{
    if update {
        T::augment_subcommands_for_update(command)
    } else {
        T::augment_subcommands(command)
    }
}
