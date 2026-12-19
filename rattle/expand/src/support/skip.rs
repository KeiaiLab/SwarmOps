//! Writes a struct field that a test may leave out.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.

/// Writes the fields of a struct that a test of their value may leave out.
pub(super) trait SkipField: ser::SerializeStruct {
    /// Writes `value` under `key`, or tells the serializer that it is skipped.
    fn field<'a, T>(
        &mut self,
        key: Name,
        value: &'a T,
        skip: impl FnOnce(&'a T) -> bool,
    ) -> Result<(), Self::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        if skip(value) {
            self.skip_field(key)
        } else {
            self.serialize_field(key, value)
        }
    }
}

impl<S: ser::SerializeStruct> SkipField for S {}
