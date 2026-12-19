//! `object`: the schema of an object, before its properties.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.

/// A schema for an object, to which the properties are then added.
pub(super) fn object() -> Schema {
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::from("object"));
    Schema::from(map)
}
