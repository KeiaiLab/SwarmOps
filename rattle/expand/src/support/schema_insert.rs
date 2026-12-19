//! `insert`: adds a property to an object schema.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// Adds the property `key` to the object schema `schema`, and lists it as required unless it
/// is `optional`.
pub(super) fn insert(schema: &mut Schema, key: &str, optional: bool, property: Schema) {
    let object = schema.ensure_object();
    let properties = object
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(properties) = properties.as_object_mut() {
        properties.insert(key.to_owned(), Value::from(property));
    }
    if optional {
        return;
    }
    let required = object
        .entry("required")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(required) = required.as_array_mut() {
        required.push(Value::from(key));
    }
}
