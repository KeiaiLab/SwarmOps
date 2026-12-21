//! `tuple`: the schema of a tuple struct.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own derive (MIT); see `NOTICE.md`.

/// A schema for an array of exactly the items `items` describe, in order.
pub(super) fn tuple(items: Vec<Schema>) -> Schema {
    let len = items.len();
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::from("array"));
    if len > 0 {
        let items = items.into_iter().map(Value::from).collect();
        map.insert("prefixItems".to_owned(), Value::Array(items));
        map.insert("minItems".to_owned(), Value::from(len));
    }
    map.insert("maxItems".to_owned(), Value::from(len));
    Schema::from(map)
}
