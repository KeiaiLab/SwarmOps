//! `one_of`: the schema of a value that matches exactly one of several.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// A schema for a value that matches exactly one of `variants`.
pub(super) fn one_of(variants: Vec<Schema>) -> Schema {
    let variants = variants.into_iter().map(Value::from).collect();
    let mut map = Map::new();
    map.insert("oneOf".to_owned(), Value::Array(variants));
    Schema::from(map)
}
