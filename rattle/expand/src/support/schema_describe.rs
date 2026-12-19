//! `describe`: sets the description of a schema.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// Sets the description of `schema`, unless the text is empty.
pub(super) fn describe(schema: &mut Schema, description: &str) {
    if !description.is_empty() {
        schema.insert("description".to_owned(), Value::from(description));
    }
}
