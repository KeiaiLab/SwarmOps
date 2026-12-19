//! `is_option`: whether a type takes its schema from an `Option`.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.

/// Whether `T` is an `Option`, or a wrapper that takes its schema from one. schemars gives
/// those, and no other type of its own, an id that starts with `Option<`.
fn is_option<T: JsonSchema>() -> bool {
    T::schema_id().starts_with("Option<")
}
