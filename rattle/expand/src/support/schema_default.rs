//! `default`: sets the default of a schema.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.

/// Sets the default of `schema` to `value`, if that can be written as JSON.
pub(super) fn default(schema: &mut Schema, value: impl ::serde::Serialize) {
    if let Ok(value) = ::serde_json::to_value(value) {
        schema.insert("default".to_owned(), value);
    }
}
