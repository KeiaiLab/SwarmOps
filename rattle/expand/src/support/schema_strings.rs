//! `strings`: the schema of a string that is one of a few.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// A schema for a string that is one of `names`.
pub(super) fn strings(names: &[&str]) -> Schema {
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::from("string"));
    let names = names.iter().map(|name| Value::from(*name)).collect();
    map.insert("enum".to_owned(), Value::Array(names));
    Schema::from(map)
}
