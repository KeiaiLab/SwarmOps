//! Writes a flattened field into the map of the struct around it.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.
//! This file follows serde's own helpers (MIT OR Apache-2.0); see `NOTICE.md`.

/// Writes the entries of a flattened field into the map of the struct that holds
/// it.
pub(super) fn flatten<T, M>(value: &T, map: &mut M) -> Result<(), M::Error>
where
    T: ?Sized + ser::Serialize,
    M: ser::SerializeMap,
{
    value.serialize(FlatMapSerializer(map))
}

/// What stands for the parts of a serializer that a flattened field cannot use.
type Refused<M> = ser::Impossible<(), <M as ser::SerializeMap>::Error>;

/// The serializer of a flattened field.
struct FlatMapSerializer<'a, M>(&'a mut M);

/// The error for a value that is neither a struct nor a map.
fn cannot_flatten<E: ser::Error>(what: &str) -> E {
    E::custom(format_args!(
        "can only flatten structs and maps (got {what})"
    ))
}

/// The methods of [`FlatMapSerializer`] for the scalars, none of which can be
/// flattened.
macro_rules! refuse_scalars {
    ($($method:ident($ty:ty) => $what:literal;)*) => {
        $(
            fn $method(self, _: $ty) -> Result<(), M::Error> {
                Err(cannot_flatten($what))
            }
        )*
    };
}

#[automatically_derived]
impl<'a, M: ser::SerializeMap> ser::Serializer for FlatMapSerializer<'a, M> {
    type Ok = ();
    type Error = M::Error;
    type SerializeSeq = Refused<M>;
    type SerializeTuple = Refused<M>;
    type SerializeTupleStruct = Refused<M>;
    type SerializeTupleVariant = Refused<M>;
    type SerializeMap = Entries<'a, M>;
    type SerializeStruct = Entries<'a, M>;
    type SerializeStructVariant = Refused<M>;

    refuse_scalars! {
        serialize_bool(bool) => "a boolean";
        serialize_i8(i8) => "an integer";
        serialize_i16(i16) => "an integer";
        serialize_i32(i32) => "an integer";
        serialize_i64(i64) => "an integer";
        serialize_u8(u8) => "an integer";
        serialize_u16(u16) => "an integer";
        serialize_u32(u32) => "an integer";
        serialize_u64(u64) => "an integer";
        serialize_f32(f32) => "a float";
        serialize_f64(f64) => "a float";
        serialize_char(char) => "a char";
        serialize_str(&str) => "a string";
        serialize_bytes(&[u8]) => "a byte array";
    }

    fn serialize_none(self) -> Result<(), M::Error> {
        Ok(())
    }

    fn serialize_some<T>(self, value: &T) -> Result<(), M::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), M::Error> {
        Ok(())
    }

    fn serialize_unit_struct(self, _: Name) -> Result<(), M::Error> {
        Ok(())
    }

    fn serialize_unit_variant(
        self,
        _: Name,
        _: u32,
        variant: &'static str,
    ) -> Result<(), M::Error> {
        self.0.serialize_entry(&variant, &())
    }

    fn serialize_newtype_struct<T>(self, _: Name, value: &T) -> Result<(), M::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T>(
        self,
        _: Name,
        _: u32,
        variant: Name,
        value: &T,
    ) -> Result<(), M::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        self.0.serialize_entry(&variant, value)
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Refused<M>, M::Error> {
        Err(cannot_flatten("a sequence"))
    }

    fn serialize_tuple(self, _: usize) -> Result<Refused<M>, M::Error> {
        Err(cannot_flatten("a tuple"))
    }

    fn serialize_tuple_struct(
        self,
        _: Name,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, M::Error> {
        Err(cannot_flatten("a tuple struct"))
    }

    fn serialize_tuple_variant(
        self,
        _: Name,
        _: u32,
        _: Name,
        _: usize,
    ) -> Result<Refused<M>, M::Error> {
        Err(cannot_flatten("an enum"))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Entries<'a, M>, M::Error> {
        Ok(Entries(self.0))
    }

    fn serialize_struct(self, _: Name, _: usize) -> Result<Entries<'a, M>, M::Error> {
        Ok(Entries(self.0))
    }

    fn serialize_struct_variant(
        self,
        _: Name,
        _: u32,
        _: Name,
        _: usize,
    ) -> Result<Refused<M>, M::Error> {
        Err(cannot_flatten("an enum"))
    }
}

/// Passes the entries of a flattened map or struct on to the map around it.
struct Entries<'a, M>(&'a mut M);

#[automatically_derived]
impl<M: ser::SerializeMap> ser::SerializeMap for Entries<'_, M> {
    type Ok = ();
    type Error = M::Error;

    fn serialize_key<T>(&mut self, key: &T) -> Result<(), M::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        self.0.serialize_key(key)
    }

    fn serialize_value<T>(&mut self, value: &T) -> Result<(), M::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        self.0.serialize_value(value)
    }

    fn serialize_entry<K, V>(&mut self, key: &K, value: &V) -> Result<(), M::Error>
    where
        K: ?Sized + ser::Serialize,
        V: ?Sized + ser::Serialize,
    {
        self.0.serialize_entry(key, value)
    }

    fn end(self) -> Result<(), M::Error> {
        Ok(())
    }
}

#[automatically_derived]
impl<M: ser::SerializeMap> ser::SerializeStruct for Entries<'_, M> {
    type Ok = ();
    type Error = M::Error;

    fn serialize_field<T>(&mut self, key: Name, value: &T) -> Result<(), M::Error>
    where
        T: ?Sized + ser::Serialize,
    {
        self.0.serialize_entry(&key, value)
    }

    fn end(self) -> Result<(), M::Error> {
        Ok(())
    }
}
