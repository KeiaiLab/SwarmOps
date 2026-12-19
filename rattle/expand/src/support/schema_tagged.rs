//! `tagged`: the schema of an object with one fixed key.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// A schema for an object whose one property is `name`, with the schema `content`. The
/// content is written out as schemars serializes a schema, which puts its keywords in
/// schemars' order, as the derive's own template does.
pub(super) fn tagged(name: &str, content: Schema) -> Schema {
    let content = ::serde_json::to_value(&content).unwrap_or_else(|_| Value::from(content));
    let mut properties = Map::new();
    properties.insert(name.to_owned(), content);
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::from("object"));
    map.insert("properties".to_owned(), Value::Object(properties));
    map.insert("required".to_owned(), Value::Array(vec![Value::from(name)]));
    map.insert("additionalProperties".to_owned(), Value::Bool(false));
    Schema::from(map)
}
