//! Reads a flattened field from the entries the named fields left.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.
//! This file follows serde's own helpers (MIT OR Apache-2.0); see `NOTICE.md`.

/// An entry of a struct's input that none of its named fields took.
pub(super) type Entry<'de> = Option<(Content<'de>, Content<'de>)>;

/// Reads a flattened field from the entries the named fields left.
pub(super) fn flattened<'de, T, E>(entries: &mut [Entry<'de>]) -> Result<T, E>
where
    T: de::Deserialize<'de>,
    E: de::Error,
{
    T::deserialize(FlatMap(entries, PhantomData))
}

/// The deserializer of a flattened field.
struct FlatMap<'a, 'de, E>(&'a mut [Entry<'de>], PhantomData<E>);

/// Takes `entry` if its key is one of `names`.
fn take_entry<'de>(entry: &mut Entry<'de>, names: &[&str]) -> Entry<'de> {
    let (key, _) = entry.as_ref()?;
    if names.contains(&key.as_str()?) {
        entry.take()
    } else {
        None
    }
}

/// The methods of [`FlatMap`] for the types that cannot be flattened.
macro_rules! refuse_flat {
    ($($method:ident($($arg:ty),*);)*) => {
        $(
            fn $method<V>(self, $(_: $arg,)* _: V) -> Result<V::Value, E>
            where
                V: de::Visitor<'de>,
            {
                Err(E::custom("can only flatten structs and maps"))
            }
        )*
    };
}

#[automatically_derived]
impl<'de, E: de::Error> de::Deserializer<'de> for FlatMap<'_, 'de, E> {
    type Error = E;

    fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        for entry in self.0 {
            if let Some((variant, value)) = take_entry(entry, variants) {
                return visitor.visit_enum(ContentEnum {
                    variant: &variant,
                    value: Some(&value),
                    owned: true,
                    error: PhantomData,
                });
            }
        }
        let what = "found in flattened data";
        Err(E::custom(format_args!("no variant of enum {name} {what}")))
    }

    fn deserialize_map<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_map(FlatMapAccess {
            iter: self.0.iter(),
            value: None,
            error: PhantomData,
        })
    }

    fn deserialize_struct<V>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_map(FlatStructAccess {
            iter: self.0.iter_mut(),
            value: None,
            fields,
            error: PhantomData,
        })
    }

    fn deserialize_newtype_struct<V>(self, _: Name, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_unit<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V>(self, _: Name, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_unit()
    }

    fn deserialize_ignored_any<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_unit()
    }

    refuse_flat! {
        deserialize_bool();
        deserialize_i8();
        deserialize_i16();
        deserialize_i32();
        deserialize_i64();
        deserialize_u8();
        deserialize_u16();
        deserialize_u32();
        deserialize_u64();
        deserialize_f32();
        deserialize_f64();
        deserialize_char();
        deserialize_str();
        deserialize_string();
        deserialize_bytes();
        deserialize_byte_buf();
        deserialize_option();
        deserialize_seq();
        deserialize_tuple(usize);
        deserialize_tuple_struct(Name, usize);
        deserialize_identifier();
    }
}

/// The entries a flattened map reads: all that are left, none taken.
struct FlatMapAccess<'a, 'de, E> {
    iter: ::core::slice::Iter<'a, Entry<'de>>,
    value: Option<&'a Content<'de>>,
    error: PhantomData<E>,
}

#[automatically_derived]
impl<'de, E: de::Error> de::MapAccess<'de> for FlatMapAccess<'_, 'de, E> {
    type Error = E;

    fn next_key_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        let Some((key, value)) = self.iter.by_ref().flatten().next() else {
            return Ok(None);
        };
        self.value = Some(value);
        seed.deserialize(Reader::new(key, false)).map(Some)
    }

    fn next_value_seed<T>(&mut self, seed: T) -> Result<T::Value, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        match self.value.take() {
            Some(value) => seed.deserialize(Reader::new(value, false)),
            None => Err(E::custom("value is missing")),
        }
    }
}

/// The entries a flattened struct reads: those its fields name, each taken.
struct FlatStructAccess<'a, 'de, E> {
    iter: ::core::slice::IterMut<'a, Entry<'de>>,
    value: Option<Content<'de>>,
    fields: &'static [&'static str],
    error: PhantomData<E>,
}

#[automatically_derived]
impl<'de, E: de::Error> de::MapAccess<'de> for FlatStructAccess<'_, 'de, E> {
    type Error = E;

    fn next_key_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        for entry in self.iter.by_ref() {
            if let Some((key, value)) = take_entry(entry, self.fields) {
                self.value = Some(value);
                let key = Reader::new(&key, true);
                return seed.deserialize(key).map(Some);
            }
        }
        Ok(None)
    }

    fn next_value_seed<T>(&mut self, seed: T) -> Result<T::Value, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        match self.value.take() {
            Some(value) => seed.deserialize(Reader::new(&value, true)),
            None => Err(E::custom("value is missing")),
        }
    }
}

/// Reads the key of an entry of a struct that has a flattened field: the index of the
/// named field among the names given, or the key itself, kept for the flattened field.
pub(super) struct FlatFieldKey(pub(super) &'static [Name]);

impl FlatFieldKey {
    /// The index of the field called `name`.
    fn find(&self, name: &[u8]) -> Option<usize> {
        self.0.iter().position(|known| known.as_bytes() == name)
    }
}

#[automatically_derived]
impl<'de> de::DeserializeSeed<'de> for FlatFieldKey {
    type Value = Result<usize, Content<'de>>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_identifier(self)
    }
}

/// The visitor methods that keep a key that is not a string.
macro_rules! keep_keys {
    ($($method:ident($ty:ty) => $variant:ident;)*) => {
        $(
            fn $method<E: de::Error>(self, value: $ty) -> Result<Self::Value, E> {
                Ok(Err(Content::$variant(value)))
            }
        )*
    };
}

#[automatically_derived]
impl<'de> de::Visitor<'de> for FlatFieldKey {
    type Value = Result<usize, Content<'de>>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("field identifier")
    }

    keep_keys! {
        visit_bool(bool) => Bool;
        visit_i8(i8) => I8;
        visit_i16(i16) => I16;
        visit_i32(i32) => I32;
        visit_i64(i64) => I64;
        visit_u8(u8) => U8;
        visit_u16(u16) => U16;
        visit_u32(u32) => U32;
        visit_u64(u64) => U64;
        visit_f32(f32) => F32;
        visit_f64(f64) => F64;
        visit_char(char) => Char;
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(Err(Content::Unit))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(match self.find(value.as_bytes()) {
            Some(index) => Ok(index),
            None => Err(Content::String(value.to_owned())),
        })
    }

    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(self.find(value.as_bytes()).ok_or(Content::Str(value)))
    }

    fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Self::Value, E> {
        Ok(match self.find(value) {
            Some(index) => Ok(index),
            None => Err(Content::ByteBuf(value.to_vec())),
        })
    }

    fn visit_borrowed_bytes<E>(self, value: &'de [u8]) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(self.find(value).ok_or(Content::Bytes(value)))
    }
}
