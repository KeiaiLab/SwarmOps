//! Reads the name of an enum variant as its index.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.

/// Reads the name of an enum's variant as its index among the names given.
pub(super) struct VariantKey(pub(super) &'static [Name]);

#[automatically_derived]
impl<'de> de::DeserializeSeed<'de> for VariantKey {
    type Value = usize;

    fn deserialize<D>(self, deserializer: D) -> Result<usize, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_identifier(self)
    }
}

#[automatically_derived]
impl de::Visitor<'_> for VariantKey {
    type Value = usize;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("variant identifier")
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<usize, E> {
        match usize::try_from(value) {
            Ok(index) if index < self.0.len() => Ok(index),
            _ => {
                let expected = format!("variant index 0 <= i < {}", self.0.len());
                let unexpected = de::Unexpected::Unsigned(value);
                Err(E::invalid_value(unexpected, &expected.as_str()))
            }
        }
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<usize, E> {
        match self.0.iter().position(|name| *name == value) {
            Some(index) => Ok(index),
            None => Err(E::unknown_variant(value, self.0)),
        }
    }

    fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<usize, E> {
        if let Some(index) = self.0.iter().position(|name| name.as_bytes() == value) {
            return Ok(index);
        }
        let value = String::from_utf8_lossy(value);
        Err(E::unknown_variant(&value, self.0))
    }
}
