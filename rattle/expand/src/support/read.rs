//! Reads the value of a struct field from a map, once.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.

/// Reads the value of a struct's field from a map; an error if the field has one
/// already.
pub(super) fn read<'de, T, A>(
    slot: &mut Option<T>,
    key: Name,
    map: &mut A,
) -> Result<(), A::Error>
where
    T: de::Deserialize<'de>,
    A: de::MapAccess<'de>,
{
    if slot.is_some() {
        return Err(de::Error::duplicate_field(key));
    }
    *slot = Some(map.next_value()?);
    Ok(())
}
