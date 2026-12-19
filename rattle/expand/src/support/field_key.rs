//! Reads the name of a struct field as its index.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.

/// Reads the name of a struct's field as its index among the names given. An unknown
/// name is an error if the flag is set, and reads as `None` if it is not.
pub(super) struct FieldKey(pub(super) &'static [Name], pub(super) bool);

#[automatically_derived]
impl<'de> de::DeserializeSeed<'de> for FieldKey {
    type Value = Option<usize>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_identifier(self)
    }
}

#[automatically_derived]
impl de::Visitor<'_> for FieldKey {
    type Value = Option<usize>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("field identifier")
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        match usize::try_from(value) {
            Ok(index) if index < self.0.len() => Ok(Some(index)),
            _ if self.1 => {
                let expected = format!("field index 0 <= i < {}", self.0.len());
                let unexpected = de::Unexpected::Unsigned(value);
                Err(E::invalid_value(unexpected, &expected.as_str()))
            }
            _ => Ok(None),
        }
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        match self.0.iter().position(|name| *name == value) {
            None if self.1 => Err(E::unknown_field(value, self.0)),
            index => Ok(index),
        }
    }

    fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Self::Value, E> {
        match self.0.iter().position(|name| name.as_bytes() == value) {
            None if self.1 => {
                let value = String::from_utf8_lossy(value);
                Err(E::unknown_field(&value, self.0))
            }
            index => Ok(index),
        }
    }
}
