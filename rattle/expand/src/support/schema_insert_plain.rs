//! `insert_plain`: adds a property that has no default and no rule to skip it.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// Adds the property `key`, of type `T`, which has no default and is always written. It is
/// required, except that a reader takes an absent `Option` as `None`; `reading` says that the
/// schema is for input.
pub(super) fn insert_plain<T: JsonSchema>(
    schema: &mut Schema,
    key: &str,
    reading: bool,
    property: Schema,
) {
    insert(schema, key, reading && is_option::<T>(), property);
}
