//! `args`: adds the arguments of a type to a command.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Adds the arguments of `T` to `command`.
pub(super) fn args<T: ::clap::Args>(command: ::clap::Command, update: bool) -> ::clap::Command {
    if update {
        T::augment_args_for_update(command)
    } else {
        T::augment_args(command)
    }
}
