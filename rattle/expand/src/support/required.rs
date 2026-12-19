//! Gives the value of a struct field after the map is read.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.
//! This file follows serde's own helpers (MIT OR Apache-2.0); see `NOTICE.md`.

/// The value of a struct's field once the map is read. A field the map did not hold
/// is `None` if it is an `Option`, and an error if it is not.
pub(super) fn required<'de, T, E>(slot: Option<T>, key: Name) -> Result<T, E>
where
    T: de::Deserialize<'de>,
    E: de::Error,
{
    match slot {
        Some(value) => Ok(value),
        None => T::deserialize(MissingField(key, PhantomData)),
    }
}

/// The deserializer of a field that is not there.
struct MissingField<E>(Name, PhantomData<E>);

#[automatically_derived]
impl<'de, E: de::Error> de::Deserializer<'de> for MissingField<E> {
    type Error = E;

    fn deserialize_any<V: de::Visitor<'de>>(self, _: V) -> Result<V::Value, E> {
        Err(E::missing_field(self.0))
    }

    fn deserialize_option<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_none()
    }

    ::serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}
