//! `name_of`: the name a value of an enum has on the command line.
//!
//! A piece of the generated `__clap_support` module; the expander leaves this header out.
//! This file follows clap's derive (MIT OR Apache-2.0); see `NOTICE.md`.

/// The name `value` has on the command line. A default has one.
pub(super) fn name_of<T: ::clap::ValueEnum>(value: &T) -> String {
    let possible = value.to_possible_value();
    let possible = possible.expect("a default value is one the command line can name");
    possible.get_name().to_owned()
}
