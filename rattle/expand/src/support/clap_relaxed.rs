//! `relaxed`: lets a command that updates a value go without a subcommand.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// `command`, asking for no subcommand when it updates a value it already has.
pub(super) fn relaxed(command: ::clap::Command, update: bool) -> ::clap::Command {
    if update {
        command
            .subcommand_required(false)
            .arg_required_else_help(false)
    } else {
        command
    }
}
