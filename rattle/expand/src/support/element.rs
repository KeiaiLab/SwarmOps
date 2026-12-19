//! Reads a struct field from a sequence.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.

/// Reads the next field of a struct from a sequence; an error if the sequence has
/// ended.
pub(super) fn element<'de, T, A>(
    seq: &mut A,
    index: usize,
    expecting: &str,
) -> Result<T, A::Error>
where
    T: de::Deserialize<'de>,
    A: de::SeqAccess<'de>,
{
    match seq.next_element()? {
        Some(value) => Ok(value),
        None => Err(de::Error::invalid_length(index, &expecting)),
    }
}
