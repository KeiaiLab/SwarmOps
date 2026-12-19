//! `arg`: adds an argument to a command.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// Adds `arg` to `command`. A command that updates a value it already has asks for nothing.
pub(super) fn arg(command: ::clap::Command, arg: ::clap::Arg, update: bool) -> ::clap::Command {
    command.arg(if update { arg.required(false) } else { arg })
}
