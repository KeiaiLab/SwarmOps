//! `insert_skipped`: adds a property that has a rule to skip it and no default.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// Adds the property `key`, of type `T`, which has no default and is left out of the output
/// for some values. It is required only of a reader, and not even there if it is an `Option`;
/// `reading` says that the schema is for input.
pub(super) fn insert_skipped<T: JsonSchema>(
    schema: &mut Schema,
    key: &str,
    reading: bool,
    property: Schema,
) {
    insert(schema, key, !reading || is_option::<T>(), property);
}
