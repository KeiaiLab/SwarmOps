//! `pattern`: sets the pattern a string must match.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// Sets the pattern that a string must match to the text `pattern` displays as.
pub(super) fn pattern(schema: &mut Schema, pattern: &impl ::core::fmt::Display) {
    validate(schema, "string", "pattern", pattern.to_string());
}
