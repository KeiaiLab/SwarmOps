//! `unit`: the schema of one fixed string, with its description.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// A schema for the string `name` and nothing else, described by `description` unless that
/// is empty.
pub(super) fn unit(name: &str, description: &str) -> Schema {
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::from("string"));
    map.insert("const".to_owned(), Value::from(name));
    let mut schema = Schema::from(map);
    describe(&mut schema, description);
    schema
}
