//! `validate`: sets a validation keyword on a schema of the right type.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// Sets the validation keyword `key` on `schema` if its type is `ty`; a keyword for numbers
/// goes on integers too.
pub(super) fn validate(schema: &mut Schema, ty: &str, key: &str, value: impl Into<Value>) {
    let has = |name: &str| match schema.get("type") {
        Some(Value::Array(types)) => types.iter().any(|one| one.as_str() == Some(name)),
        Some(Value::String(one)) => one == name,
        _ => false,
    };
    if has(ty) || (ty == "number" && has("integer")) {
        schema.insert(key.to_owned(), value.into());
    }
}
