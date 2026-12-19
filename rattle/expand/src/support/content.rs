//! A value kept until its type is known, and the deserializer that replays it.
//!
//! A piece of the generated `__serde_support` module; the expander leaves this header out.
//! This file follows serde's own helpers (MIT OR Apache-2.0); see `NOTICE.md`.

/// A value read from the input and kept until its type is known.
pub(super) enum Content<'de> {
    Bool(bool),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Char(char),
    String(String),
    Str(&'de str),
    ByteBuf(Vec<u8>),
    Bytes(&'de [u8]),
    None,
    Some(Box<Content<'de>>),
    Unit,
    Newtype(Box<Content<'de>>),
    Seq(Vec<Content<'de>>),
    Map(Vec<(Content<'de>, Content<'de>)>),
}

impl Content<'_> {
    /// The value as a string, if it is one.
    fn as_str(&self) -> Option<&str> {
        match self {
            Content::Str(value) => Some(value),
            Content::String(value) => Some(value),
            Content::Bytes(value) => ::core::str::from_utf8(value).ok(),
            Content::ByteBuf(value) => ::core::str::from_utf8(value).ok(),
            _ => None,
        }
    }

    /// What an error says was found where another type was expected.
    fn unexpected(&self) -> de::Unexpected<'_> {
        match self {
            Content::Bool(value) => de::Unexpected::Bool(*value),
            Content::U8(value) => de::Unexpected::Unsigned(u64::from(*value)),
            Content::U16(value) => de::Unexpected::Unsigned(u64::from(*value)),
            Content::U32(value) => de::Unexpected::Unsigned(u64::from(*value)),
            Content::U64(value) => de::Unexpected::Unsigned(*value),
            Content::I8(value) => de::Unexpected::Signed(i64::from(*value)),
            Content::I16(value) => de::Unexpected::Signed(i64::from(*value)),
            Content::I32(value) => de::Unexpected::Signed(i64::from(*value)),
            Content::I64(value) => de::Unexpected::Signed(*value),
            Content::F32(value) => de::Unexpected::Float(f64::from(*value)),
            Content::F64(value) => de::Unexpected::Float(*value),
            Content::Char(value) => de::Unexpected::Char(*value),
            Content::String(value) => de::Unexpected::Str(value),
            Content::Str(value) => de::Unexpected::Str(value),
            Content::ByteBuf(value) => de::Unexpected::Bytes(value),
            Content::Bytes(value) => de::Unexpected::Bytes(value),
            Content::None | Content::Some(_) => de::Unexpected::Option,
            Content::Unit => de::Unexpected::Unit,
            Content::Newtype(_) => de::Unexpected::NewtypeStruct,
            Content::Seq(_) => de::Unexpected::Seq,
            Content::Map(_) => de::Unexpected::Map,
        }
    }
}

#[automatically_derived]
impl<'de> de::Deserialize<'de> for Content<'de> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(ContentVisitor)
    }
}

/// Keeps whatever the input holds.
struct ContentVisitor;

/// The visitor methods that keep a scalar as it comes.
macro_rules! keep_scalars {
    ($($method:ident($ty:ty) => $variant:ident;)*) => {
        $(
            fn $method<E: de::Error>(self, value: $ty) -> Result<Self::Value, E> {
                Ok(Content::$variant(value))
            }
        )*
    };
}

#[automatically_derived]
impl<'de> de::Visitor<'de> for ContentVisitor {
    type Value = Content<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any value")
    }

    keep_scalars! {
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
        visit_borrowed_str(&'de str) => Str;
        visit_string(String) => String;
        visit_borrowed_bytes(&'de [u8]) => Bytes;
        visit_byte_buf(Vec<u8>) => ByteBuf;
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Content::String(value.to_owned()))
    }

    fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Self::Value, E> {
        Ok(Content::ByteBuf(value.to_vec()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(Content::Unit)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(Content::None)
    }

    fn visit_some<D>(self, inner: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        let value = de::Deserialize::deserialize(inner)?;
        Ok(Content::Some(Box::new(value)))
    }

    fn visit_newtype_struct<D>(self, inner: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        let value = de::Deserialize::deserialize(inner)?;
        Ok(Content::Newtype(Box::new(value)))
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: de::SeqAccess<'de>,
    {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Content::Seq(items))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: de::MapAccess<'de>,
    {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(Content::Map(entries))
    }

    fn visit_enum<A>(self, _: A) -> Result<Self::Value, A::Error>
    where
        A: de::EnumAccess<'de>,
    {
        let what = "untagged and internally tagged enums";
        Err(de::Error::custom(format_args!(
            "{what} do not support enum input"
        )))
    }
}

/// Reads a kept value. Where serde's deserializer of an owned value and its
/// deserializer of a borrowed one differ, `owned` says which of the two this is.
struct Reader<'a, 'de, E> {
    content: &'a Content<'de>,
    owned: bool,
    error: PhantomData<E>,
}

impl<'a, 'de, E: de::Error> Reader<'a, 'de, E> {
    fn new(content: &'a Content<'de>, owned: bool) -> Self {
        Self {
            content,
            owned,
            error: PhantomData,
        }
    }

    fn invalid_type(&self, expected: &dyn de::Expected) -> E {
        E::invalid_type(self.content.unexpected(), expected)
    }

    fn string<V>(&self, value: &str, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        if self.owned {
            visitor.visit_string(value.to_owned())
        } else {
            visitor.visit_str(value)
        }
    }

    fn byte_buf<V>(&self, value: &[u8], visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        if self.owned {
            visitor.visit_byte_buf(value.to_vec())
        } else {
            visitor.visit_bytes(value)
        }
    }

    fn seq<V>(&self, items: &'a [Content<'de>], visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        let mut access = ContentSeq {
            iter: items.iter(),
            count: 0,
            owned: self.owned,
            error: PhantomData,
        };
        let value = visitor.visit_seq(&mut access)?;
        let remaining = access.iter.count();
        if remaining == 0 {
            Ok(value)
        } else {
            let expected = ExpectedLength(access.count, "sequence");
            Err(E::invalid_length(access.count + remaining, &expected))
        }
    }

    fn map<V>(
        &self,
        entries: &'a [(Content<'de>, Content<'de>)],
        visitor: V,
    ) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        let mut access = ContentMap {
            iter: entries.iter(),
            value: None,
            count: 0,
            owned: self.owned,
            error: PhantomData,
        };
        let value = visitor.visit_map(&mut access)?;
        let remaining = access.iter.count();
        if remaining == 0 {
            Ok(value)
        } else {
            let expected = ExpectedLength(access.count, "map");
            Err(E::invalid_length(access.count + remaining, &expected))
        }
    }

    fn integer<V: de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        match *self.content {
            Content::U8(value) => visitor.visit_u8(value),
            Content::U16(value) => visitor.visit_u16(value),
            Content::U32(value) => visitor.visit_u32(value),
            Content::U64(value) => visitor.visit_u64(value),
            Content::I8(value) => visitor.visit_i8(value),
            Content::I16(value) => visitor.visit_i16(value),
            Content::I32(value) => visitor.visit_i32(value),
            Content::I64(value) => visitor.visit_i64(value),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn float<V: de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        match *self.content {
            Content::F32(value) => visitor.visit_f32(value),
            Content::F64(value) => visitor.visit_f64(value),
            _ => self.integer(visitor),
        }
    }

    fn text<V>(self, visitor: V, seq: bool) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::String(value) => self.string(value, visitor),
            Content::Str(value) => visitor.visit_borrowed_str(value),
            Content::ByteBuf(value) => self.byte_buf(value, visitor),
            Content::Bytes(value) => visitor.visit_borrowed_bytes(value),
            Content::Seq(items) if seq => self.seq(items, visitor),
            _ => Err(self.invalid_type(&visitor)),
        }
    }
}

/// The methods that read an integer or a float of any width.
macro_rules! read_numbers {
    ($($method:ident => $read:ident;)*) => {
        $(
            fn $method<V: de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
                self.$read(visitor)
            }
        )*
    };
}

#[automatically_derived]
impl<'de, E: de::Error> de::Deserializer<'de> for Reader<'_, 'de, E> {
    type Error = E;

    fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::Bool(value) => visitor.visit_bool(*value),
            Content::U8(value) => visitor.visit_u8(*value),
            Content::U16(value) => visitor.visit_u16(*value),
            Content::U32(value) => visitor.visit_u32(*value),
            Content::U64(value) => visitor.visit_u64(*value),
            Content::I8(value) => visitor.visit_i8(*value),
            Content::I16(value) => visitor.visit_i16(*value),
            Content::I32(value) => visitor.visit_i32(*value),
            Content::I64(value) => visitor.visit_i64(*value),
            Content::F32(value) => visitor.visit_f32(*value),
            Content::F64(value) => visitor.visit_f64(*value),
            Content::Char(value) => visitor.visit_char(*value),
            Content::String(value) => self.string(value, visitor),
            Content::Str(value) => visitor.visit_borrowed_str(value),
            Content::ByteBuf(value) => self.byte_buf(value, visitor),
            Content::Bytes(value) => visitor.visit_borrowed_bytes(value),
            Content::Unit => visitor.visit_unit(),
            Content::None => visitor.visit_none(),
            Content::Some(value) => {
                let inner = Self::new(value, self.owned);
                visitor.visit_some(inner)
            }
            Content::Newtype(value) => {
                let inner = Self::new(value, self.owned);
                visitor.visit_newtype_struct(inner)
            }
            Content::Seq(items) => self.seq(items, visitor),
            Content::Map(entries) => self.map(entries, visitor),
        }
    }

    fn deserialize_bool<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match *self.content {
            Content::Bool(value) => visitor.visit_bool(value),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    read_numbers! {
        deserialize_i8 => integer;
        deserialize_i16 => integer;
        deserialize_i32 => integer;
        deserialize_i64 => integer;
        deserialize_u8 => integer;
        deserialize_u16 => integer;
        deserialize_u32 => integer;
        deserialize_u64 => integer;
        deserialize_f32 => float;
        deserialize_f64 => float;
    }

    fn deserialize_char<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::Char(value) => visitor.visit_char(*value),
            Content::String(value) => self.string(value, visitor),
            Content::Str(value) => visitor.visit_borrowed_str(value),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn deserialize_str<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        self.text(visitor, false)
    }

    fn deserialize_string<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        self.text(visitor, false)
    }

    fn deserialize_bytes<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        self.text(visitor, true)
    }

    fn deserialize_byte_buf<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        self.text(visitor, true)
    }

    fn deserialize_option<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::None => visitor.visit_none(),
            Content::Some(value) => {
                let inner = Self::new(value, self.owned);
                visitor.visit_some(inner)
            }
            Content::Unit => visitor.visit_unit(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_unit<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        let empty = matches!(self.content, Content::Map(map) if map.is_empty());
        match self.content {
            Content::Unit => visitor.visit_unit(),
            _ if self.owned && empty => visitor.visit_unit(),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn deserialize_unit_struct<V>(self, _: Name, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        if !self.owned {
            return self.deserialize_unit(visitor);
        }
        match self.content {
            Content::Map(entries) if entries.is_empty() => visitor.visit_unit(),
            Content::Seq(items) if items.is_empty() => visitor.visit_unit(),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_newtype_struct<V>(self, _: Name, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::Newtype(value) => {
                let inner = Self::new(value, self.owned);
                visitor.visit_newtype_struct(inner)
            }
            _ => visitor.visit_newtype_struct(self),
        }
    }

    fn deserialize_seq<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::Seq(items) => self.seq(items, visitor),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn deserialize_tuple<V>(self, _: usize, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: de::Visitor<'de>>(
        self,
        _: Name,
        _: usize,
        visitor: V,
    ) -> Result<V::Value, E> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::Map(entries) => self.map(entries, visitor),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn deserialize_struct<V>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::Seq(items) => self.seq(items, visitor),
            Content::Map(entries) => self.map(entries, visitor),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn deserialize_enum<V>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        let (variant, value) = match self.content {
            Content::Map(entries) => {
                let [(variant, value)] = entries.as_slice() else {
                    let expected = "map with a single key";
                    return Err(E::invalid_value(de::Unexpected::Map, &expected));
                };
                (variant, Some(value))
            }
            Content::String(_) | Content::Str(_) => (self.content, None),
            other => {
                let expected = "string or map";
                return Err(E::invalid_type(other.unexpected(), &expected));
            }
        };
        visitor.visit_enum(ContentEnum {
            variant,
            value,
            owned: self.owned,
            error: PhantomData,
        })
    }

    fn deserialize_identifier<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        match self.content {
            Content::String(value) => self.string(value, visitor),
            Content::Str(value) => visitor.visit_borrowed_str(value),
            Content::ByteBuf(value) => self.byte_buf(value, visitor),
            Content::Bytes(value) => visitor.visit_borrowed_bytes(value),
            Content::U8(value) => visitor.visit_u8(*value),
            Content::U64(value) => visitor.visit_u64(*value),
            _ => Err(self.invalid_type(&visitor)),
        }
    }

    fn deserialize_ignored_any<V>(self, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        visitor.visit_unit()
    }
}

/// How many elements a kept sequence or map was expected to hold.
struct ExpectedLength(usize, &'static str);

#[automatically_derived]
impl de::Expected for ExpectedLength {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 1 {
            write!(formatter, "1 element in {}", self.1)
        } else {
            write!(formatter, "{} elements in {}", self.0, self.1)
        }
    }
}

/// The elements of a kept sequence.
struct ContentSeq<'a, 'de, E> {
    iter: ::core::slice::Iter<'a, Content<'de>>,
    count: usize,
    owned: bool,
    error: PhantomData<E>,
}

#[automatically_derived]
impl<'de, E: de::Error> de::SeqAccess<'de> for ContentSeq<'_, 'de, E> {
    type Error = E;

    fn next_element_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        let Some(item) = self.iter.next() else {
            return Ok(None);
        };
        self.count += 1;
        seed.deserialize(Reader::new(item, self.owned)).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

/// The entries of a kept map.
struct ContentMap<'a, 'de, E> {
    iter: ::core::slice::Iter<'a, (Content<'de>, Content<'de>)>,
    value: Option<&'a Content<'de>>,
    count: usize,
    owned: bool,
    error: PhantomData<E>,
}

#[automatically_derived]
impl<'de, E: de::Error> de::MapAccess<'de> for ContentMap<'_, 'de, E> {
    type Error = E;

    fn next_key_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        let Some((key, value)) = self.iter.next() else {
            return Ok(None);
        };
        self.count += 1;
        self.value = Some(value);
        seed.deserialize(Reader::new(key, self.owned)).map(Some)
    }

    fn next_value_seed<T>(&mut self, seed: T) -> Result<T::Value, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        let value = self.value.take();
        let value = value.expect("MapAccess::next_value called before next_key");
        seed.deserialize(Reader::new(value, self.owned))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

/// A kept value read as an enum: the variant's name, and its content if it has
/// any.
struct ContentEnum<'a, 'de, E> {
    variant: &'a Content<'de>,
    value: Option<&'a Content<'de>>,
    owned: bool,
    error: PhantomData<E>,
}

#[automatically_derived]
impl<'de, E: de::Error> de::EnumAccess<'de> for ContentEnum<'_, 'de, E> {
    type Error = E;
    type Variant = Self;

    fn variant_seed<V>(self, seed: V) -> Result<(V::Value, Self), E>
    where
        V: de::DeserializeSeed<'de>,
    {
        let name = Reader::new(self.variant, self.owned);
        let name = seed.deserialize(name)?;
        Ok((name, self))
    }
}

#[automatically_derived]
impl<'de, E: de::Error> de::VariantAccess<'de> for ContentEnum<'_, 'de, E> {
    type Error = E;

    fn unit_variant(self) -> Result<(), E> {
        let Some(value) = self.value else {
            return Ok(());
        };
        de::Deserialize::deserialize(Reader::new(value, self.owned))
    }

    fn newtype_variant_seed<T>(self, seed: T) -> Result<T::Value, E>
    where
        T: de::DeserializeSeed<'de>,
    {
        let Some(value) = self.value else {
            let unit = de::Unexpected::UnitVariant;
            return Err(E::invalid_type(unit, &"newtype variant"));
        };
        seed.deserialize(Reader::new(value, self.owned))
    }

    fn tuple_variant<V>(self, _: usize, visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        let expected = "tuple variant";
        let Some(content) = self.value else {
            let unit = de::Unexpected::UnitVariant;
            return Err(E::invalid_type(unit, &expected));
        };
        let reader = Reader::new(content, self.owned);
        match content {
            Content::Seq(items) => reader.seq(items, visitor),
            other => Err(E::invalid_type(other.unexpected(), &expected)),
        }
    }

    fn struct_variant<V>(self, _: &'static [Name], visitor: V) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
    {
        let expected = "struct variant";
        let Some(content) = self.value else {
            let unit = de::Unexpected::UnitVariant;
            return Err(E::invalid_type(unit, &expected));
        };
        let reader = Reader::new(content, self.owned);
        match content {
            Content::Map(entries) => reader.map(entries, visitor),
            Content::Seq(items) => reader.seq(items, visitor),
            other => Err(E::invalid_type(other.unexpected(), &expected)),
        }
    }
}
