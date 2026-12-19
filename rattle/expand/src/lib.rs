//! Replaces derive macros in Rust sources with equivalent written-out impls.
//!
//! [`expand`] takes the text of one source file and returns it with every derive of serde
//! (`Serialize`, `Deserialize`), schemars (`JsonSchema`) and clap (`Parser`, `Args`,
//! `Subcommand`, `ValueEnum`) taken out and impls put after the item in its place. Everything
//! else in the file is returned byte for byte.
//!
//! The impls use the public API of serde, schemars and clap only. What the derives take from
//! `serde::__private` and `schemars::_private`, and what clap's derive writes out again for
//! every item, the expander writes into private modules, `__serde_support`,
//! `__schemars_support` and `__clap_support`, of each module that needs them.
//!
//! The expander supports the item shapes and attributes of the workspace it was written for,
//! and refuses everything else with an error that names the line.

mod clap;
mod de;
mod emit;
mod error;
mod expand;
mod generate;
mod imports;
mod inventory;
mod lex;
mod model;
mod parse;
mod schema;
mod support;
mod syntax;

use std::collections::BTreeMap;

pub use error::Error;

/// Expands the derives of the source text `src` that the expander writes out.
///
/// A source without such a derive is returned unchanged.
///
/// # Errors
///
/// Fails when the source does not lex, or when an item with such a derive has a shape or an
/// attribute the expander does not support.
pub fn expand(src: &str) -> Result<String, Error> {
    expand::expand(src)
}

/// Counts the shapes and attributes of the deriving items of `src` into `counts`.
///
/// # Errors
///
/// Fails when the source does not lex or a deriving item does not parse.
pub fn inventory(src: &str, counts: &mut BTreeMap<String, usize>) -> Result<(), Error> {
    inventory::count(src, counts)
}
