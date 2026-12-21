//! The definitions under test, with serde's derives.
//!
//! Each shape and serde attribute the workspace uses is here at least once. `mine.rs` is this
//! file after the expander has run over it.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

/// Defaults, renames, a skipped field and a raw identifier.
#[derive(Debug, Clone, PartialEq)]
pub struct Plain {
    /// A required field.
    pub name: String,
    /// An optional field that is left out when empty.
    pub note: Option<String>,
    /// A field with a default from a function.
    pub count: u32,
    /// A renamed field with a raw name.
    pub r#type: u8,
    /// An optional field without a default.
    pub tail: Option<bool>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Plain {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 4;
            len += usize::from(!Option::is_none(&self.note));
            let mut state = serializer.serialize_struct("Plain", len)?;
            state.serialize_field("name", &self.name)?;
            state.field("note", &self.note, Option::is_none)?;
            state.serialize_field("count", &self.count)?;
            state.serialize_field("type", &self.r#type)?;
            state.serialize_field("tail", &self.tail)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Plain";
    const ELEMENTS: &str = "struct Plain with 5 elements";
    const FIELDS: &[&str] = &["name", "note", "count", "type", "tail"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Plain;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Plain, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Plain {
                name: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                note: seq.next_element()?.unwrap_or_default(),
                count: seq.next_element()?.unwrap_or_else(seven),
                r#type: __serde_support::element(&mut seq, 3, ELEMENTS)?,
                tail: __serde_support::element(&mut seq, 4, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Plain, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "name", &mut map)?,
                    Some(1) => read(&mut slots.1, "note", &mut map)?,
                    Some(2) => read(&mut slots.2, "count", &mut map)?,
                    Some(3) => read(&mut slots.3, "type", &mut map)?,
                    Some(4) => read(&mut slots.4, "tail", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Plain {
                name: required(slots.0, "name")?,
                note: slots.1.unwrap_or_default(),
                count: slots.2.unwrap_or_else(seven),
                r#type: required(slots.3, "type")?,
                tail: required(slots.4, "tail")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Plain {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Plain", FIELDS, __Visitor)
        }
    }
};

fn seven() -> u32 {
    7
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Camel case names and every skip test the workspace uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Camel {
    /// Renamed by the rule.
    pub protocol_version: String,
    /// Skipped when empty.
    pub item_list: Vec<u32>,
    /// Skipped when false.
    pub is_error: bool,
    /// Skipped when zero.
    pub retry_count: u64,
    /// Skipped when zero, by a longer path.
    pub other_count: u64,
    /// Skipped when empty.
    pub extra_map: BTreeMap<String, u32>,
    /// Skipped without a default.
    pub last_seen_at: Option<u64>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Camel {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 1;
            len += usize::from(!Vec::is_empty(&self.item_list));
            len += usize::from(!std::ops::Not::not(&self.is_error));
            len += usize::from(!is_zero(&self.retry_count));
            len += usize::from(!crate::helpers::is_zero(&self.other_count));
            len += usize::from(!BTreeMap::is_empty(&self.extra_map));
            len += usize::from(!Option::is_none(&self.last_seen_at));
            let mut state = serializer.serialize_struct("Camel", len)?;
            state.serialize_field("protocolVersion", &self.protocol_version)?;
            state.field("itemList", &self.item_list, Vec::is_empty)?;
            state.field("isError", &self.is_error, std::ops::Not::not)?;
            state.field("retryCount", &self.retry_count, is_zero)?;
            state.field("otherCount", &self.other_count, crate::helpers::is_zero)?;
            state.field("extraMap", &self.extra_map, BTreeMap::is_empty)?;
            state.field("lastSeenAt", &self.last_seen_at, Option::is_none)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Camel";
    const ELEMENTS: &str = "struct Camel with 7 elements";
    const FIELDS: &[&str] = &[
        "protocolVersion",
        "itemList",
        "isError",
        "retryCount",
        "otherCount",
        "extraMap",
        "lastSeenAt",
    ];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Camel;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Camel, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Camel {
                protocol_version: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                item_list: seq.next_element()?.unwrap_or_default(),
                is_error: seq.next_element()?.unwrap_or_default(),
                retry_count: seq.next_element()?.unwrap_or_default(),
                other_count: seq.next_element()?.unwrap_or_default(),
                extra_map: seq.next_element()?.unwrap_or_default(),
                last_seen_at: __serde_support::element(&mut seq, 6, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Camel, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None, None, None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "protocolVersion", &mut map)?,
                    Some(1) => read(&mut slots.1, "itemList", &mut map)?,
                    Some(2) => read(&mut slots.2, "isError", &mut map)?,
                    Some(3) => read(&mut slots.3, "retryCount", &mut map)?,
                    Some(4) => read(&mut slots.4, "otherCount", &mut map)?,
                    Some(5) => read(&mut slots.5, "extraMap", &mut map)?,
                    Some(6) => read(&mut slots.6, "lastSeenAt", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Camel {
                protocol_version: required(slots.0, "protocolVersion")?,
                item_list: slots.1.unwrap_or_default(),
                is_error: slots.2.unwrap_or_default(),
                retry_count: slots.3.unwrap_or_default(),
                other_count: slots.4.unwrap_or_default(),
                extra_map: slots.5.unwrap_or_default(),
                last_seen_at: required(slots.6, "lastSeenAt")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Camel {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Camel", FIELDS, __Visitor)
        }
    }
};

/// Kebab case names.
#[derive(Debug, Clone, PartialEq)]
pub struct Kebab {
    /// Renamed by the rule.
    pub first_name: String,
    /// Renamed by the rule.
    pub retry_after_ms: Option<u64>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Kebab {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Kebab", 2)?;
            state.serialize_field("first-name", &self.first_name)?;
            state.serialize_field("retry-after-ms", &self.retry_after_ms)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Kebab";
    const ELEMENTS: &str = "struct Kebab with 2 elements";
    const FIELDS: &[&str] = &["first-name", "retry-after-ms"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Kebab;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Kebab, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Kebab {
                first_name: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                retry_after_ms: seq.next_element()?.unwrap_or_default(),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Kebab, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "first-name", &mut map)?,
                    Some(1) => read(&mut slots.1, "retry-after-ms", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Kebab {
                first_name: required(slots.0, "first-name")?,
                retry_after_ms: slots.1.unwrap_or_default(),
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Kebab {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Kebab", FIELDS, __Visitor)
        }
    }
};

/// Bytes as a string of hexadecimal digits.
mod hex_bytes {
    use std::fmt::Write as _;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn text(bytes: &[u8]) -> String {
        let mut text = String::new();
        for byte in bytes {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&text(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        if !text.is_ascii() || text.len() % 2 != 0 {
            return Err(serde::de::Error::custom("not hexadecimal"));
        }
        (0..text.len() / 2)
            .map(|at| u8::from_str_radix(&text[at * 2..at * 2 + 2], 16))
            .collect::<Result<_, _>>()
            .map_err(serde::de::Error::custom)
    }
}

/// A map of bytes as a map of strings of hexadecimal digits.
mod hex_values {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<String, Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let texts: BTreeMap<&String, String> = map
            .iter()
            .map(|(key, bytes)| (key, super::hex_bytes::text(bytes)))
            .collect();
        texts.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, Vec<u8>>, D::Error> {
        let texts = BTreeMap::<String, String>::deserialize(deserializer)?;
        Ok(texts
            .into_iter()
            .map(|(key, text)| (key, text.into_bytes()))
            .collect())
    }
}

/// Unknown fields refused, and fields read and written by a module.
#[derive(Debug, Clone, PartialEq)]
pub struct Strict {
    /// A required field.
    pub oid: u32,
    /// A defaulted field.
    pub parents: Vec<String>,
    /// Bytes through a module.
    pub raw: Vec<u8>,
    /// A map through a module.
    pub trees: BTreeMap<String, Vec<u8>>,
}

const _: () = {
    struct __SerializeWith2<'a>(&'a Vec<u8>);

    #[automatically_derived]
    impl ::serde::Serialize for __SerializeWith2<'_> {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            hex_bytes::serialize(self.0, serializer)
        }
    }

    struct __SerializeWith3<'a>(&'a BTreeMap<String, Vec<u8>>);

    #[automatically_derived]
    impl ::serde::Serialize for __SerializeWith3<'_> {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            hex_values::serialize(self.0, serializer)
        }
    }

    #[automatically_derived]
    impl ::serde::Serialize for Strict {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Strict", 4)?;
            state.serialize_field("oid", &self.oid)?;
            state.serialize_field("parents", &self.parents)?;
            state.serialize_field("raw", &__SerializeWith2(&self.raw))?;
            state.serialize_field("trees", &__SerializeWith3(&self.trees))?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Strict";
    const ELEMENTS: &str = "struct Strict with 4 elements";
    const FIELDS: &[&str] = &["oid", "parents", "raw", "trees"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, true);

    struct __DeserializeWith2;

    #[automatically_derived]
    impl<'de> ::serde::de::DeserializeSeed<'de> for __DeserializeWith2 {
        type Value = Vec<u8>;

        fn deserialize<__D>(self, deserializer: __D) -> ::core::result::Result<Vec<u8>, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            hex_bytes::deserialize(deserializer)
        }
    }

    struct __DeserializeWith3;

    #[automatically_derived]
    impl<'de> ::serde::de::DeserializeSeed<'de> for __DeserializeWith3 {
        type Value = BTreeMap<String, Vec<u8>>;

        fn deserialize<__D>(
            self,
            deserializer: __D,
        ) -> ::core::result::Result<BTreeMap<String, Vec<u8>>, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            hex_values::deserialize(deserializer)
        }
    }

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Strict;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Strict, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Strict {
                oid: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                parents: seq.next_element()?.unwrap_or_default(),
                raw: match seq.next_element_seed(__DeserializeWith2)? {
                    Some(value) => value,
                    None => return Err(::serde::de::Error::invalid_length(2, &ELEMENTS)),
                },
                trees: match seq.next_element_seed(__DeserializeWith3)? {
                    Some(value) => value,
                    None => return Err(::serde::de::Error::invalid_length(3, &ELEMENTS)),
                },
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Strict, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "oid", &mut map)?,
                    Some(1) => read(&mut slots.1, "parents", &mut map)?,
                    Some(2) => {
                        if slots.2.is_some() {
                            return Err(::serde::de::Error::duplicate_field("raw"));
                        }
                        slots.2 = Some(map.next_value_seed(__DeserializeWith2)?);
                    }
                    Some(3) => {
                        if slots.3.is_some() {
                            return Err(::serde::de::Error::duplicate_field("trees"));
                        }
                        slots.3 = Some(map.next_value_seed(__DeserializeWith3)?);
                    }
                    _ => unreachable!("the seed reads no other key"),
                }
            }
            Ok(Strict {
                oid: required(slots.0, "oid")?,
                parents: slots.1.unwrap_or_default(),
                raw: match slots.2 {
                    Some(value) => value,
                    None => return Err(::serde::de::Error::missing_field("raw")),
                },
                trees: match slots.3 {
                    Some(value) => value,
                    None => return Err(::serde::de::Error::missing_field("trees")),
                },
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Strict {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Strict", FIELDS, __Visitor)
        }
    }
};

fn null_as_empty<'de, D>(deserializer: D) -> Result<serde_json::Map<String, Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// A field with a default and a function that reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpError {
    /// A required field.
    pub code: String,
    /// Read by a function, empty when absent.
    pub details: serde_json::Map<String, Value>,
    /// An optional field.
    pub hint: Option<String>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for OpError {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 2;
            len += usize::from(!Option::is_none(&self.hint));
            let mut state = serializer.serialize_struct("OpError", len)?;
            state.serialize_field("code", &self.code)?;
            state.serialize_field("details", &self.details)?;
            state.field("hint", &self.hint, Option::is_none)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct OpError";
    const ELEMENTS: &str = "struct OpError with 3 elements";
    const FIELDS: &[&str] = &["code", "details", "hint"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __DeserializeWith1;

    #[automatically_derived]
    impl<'de> ::serde::de::DeserializeSeed<'de> for __DeserializeWith1 {
        type Value = serde_json::Map<String, Value>;

        fn deserialize<__D>(
            self,
            deserializer: __D,
        ) -> ::core::result::Result<serde_json::Map<String, Value>, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            null_as_empty(deserializer)
        }
    }

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = OpError;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<OpError, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(OpError {
                code: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                details: seq
                    .next_element_seed(__DeserializeWith1)?
                    .unwrap_or_default(),
                hint: seq.next_element()?.unwrap_or_default(),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<OpError, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "code", &mut map)?,
                    Some(1) => {
                        if slots.1.is_some() {
                            return Err(::serde::de::Error::duplicate_field("details"));
                        }
                        slots.1 = Some(map.next_value_seed(__DeserializeWith1)?);
                    }
                    Some(2) => read(&mut slots.2, "hint", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(OpError {
                code: required(slots.0, "code")?,
                details: slots.1.unwrap_or_default(),
                hint: slots.2.unwrap_or_default(),
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for OpError {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("OpError", FIELDS, __Visitor)
        }
    }
};

/// An internally tagged enum.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// A unit variant.
    Clean,
    /// A variant with fields.
    Rebasing {
        /// A field.
        onto: String,
        /// A field.
        against: String,
    },
    /// A variant with one long field.
    InTheMiddleOfSomething {
        /// A field.
        description_of_the_thing: Option<String>,
    },
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for State {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            match self {
                State::Clean => {
                    let mut state = serializer.serialize_struct("State", 1)?;
                    state.serialize_field("kind", &"clean")?;
                    state.end()
                }
                State::Rebasing { onto, against } => {
                    let mut state = serializer.serialize_struct("State", 3)?;
                    state.serialize_field("kind", &"rebasing")?;
                    state.serialize_field("onto", onto)?;
                    state.serialize_field("against", against)?;
                    state.end()
                }
                State::InTheMiddleOfSomething {
                    description_of_the_thing,
                } => {
                    let mut state = serializer.serialize_struct("State", 2)?;
                    state.serialize_field("kind", &"in_the_middle_of_something")?;
                    state.serialize_field("description_of_the_thing", description_of_the_thing)?;
                    state.end()
                }
            }
        }
    }

    const EXPECTING: &str = "internally tagged enum State";
    const VARIANTS: &[&str] = &["clean", "rebasing", "in_the_middle_of_something"];
    const EXPECTING0: &str = "unit variant State::Clean";

    const EXPECTING1: &str = "struct variant State::Rebasing";
    const ELEMENTS1: &str = "struct variant State::Rebasing with 2 elements";
    const FIELDS1: &[&str] = &["onto", "against"];
    const FIELD1: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS1, false);

    struct __Visitor1;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor1 {
        type Value = State;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING1)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<State, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(State::Rebasing {
                onto: __serde_support::element(&mut seq, 0, ELEMENTS1)?,
                against: __serde_support::element(&mut seq, 1, ELEMENTS1)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<State, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None);
            while let Some(key) = map.next_key_seed(FIELD1)? {
                match key {
                    Some(0) => read(&mut slots.0, "onto", &mut map)?,
                    Some(1) => read(&mut slots.1, "against", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(State::Rebasing {
                onto: required(slots.0, "onto")?,
                against: required(slots.1, "against")?,
            })
        }
    }

    const EXPECTING2: &str = "struct variant State::InTheMiddleOfSomething";
    const ELEMENTS2: &str = "struct variant State::InTheMiddleOfSomething with 1 element";
    const FIELDS2: &[&str] = &["description_of_the_thing"];
    const FIELD2: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS2, false);

    struct __Visitor2;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor2 {
        type Value = State;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING2)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<State, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(State::InTheMiddleOfSomething {
                description_of_the_thing: __serde_support::element(&mut seq, 0, ELEMENTS2)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<State, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None,);
            while let Some(key) = map.next_key_seed(FIELD2)? {
                match key {
                    Some(0) => read(&mut slots.0, "description_of_the_thing", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(State::InTheMiddleOfSomething {
                description_of_the_thing: required(slots.0, "description_of_the_thing")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for State {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            let (index, content) =
                __serde_support::tagged(deserializer, "kind", VARIANTS, EXPECTING)?;
            match index {
                0 => __serde_support::tagged_unit(&content, EXPECTING0, State::Clean),
                1 => __serde_support::tagged_struct(&content, __Visitor1),
                2 => __serde_support::tagged_struct(&content, __Visitor2),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }
};

/// An externally tagged enum with every supported kind of variant.
#[derive(Debug, Clone, PartialEq)]
pub enum Mixed {
    /// A unit variant.
    Unit,
    /// A newtype variant of a number.
    New(u32),
    /// A newtype variant of a string.
    SomeText(String),
    /// A variant with fields.
    Rec {
        /// A field.
        a: u8,
        /// A field.
        b: Option<String>,
    },
    /// A newtype variant of a struct.
    Nested(Kebab),
    /// A variant with fields named like the impl's own locals.
    Clash {
        /// A field.
        state: u8,
        /// A field.
        serializer: u8,
        /// A field.
        map: u8,
    },
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Mixed {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStructVariant as _;
            match self {
                Mixed::Unit => serializer.serialize_unit_variant("Mixed", 0, "unit"),
                Mixed::New(value) => serializer.serialize_newtype_variant("Mixed", 1, "new", value),
                Mixed::SomeText(value) => {
                    serializer.serialize_newtype_variant("Mixed", 2, "some_text", value)
                }
                Mixed::Rec { a, b } => {
                    let mut state = serializer.serialize_struct_variant("Mixed", 3, "rec", 2)?;
                    state.serialize_field("a", a)?;
                    state.serialize_field("b", b)?;
                    state.end()
                }
                Mixed::Nested(value) => {
                    serializer.serialize_newtype_variant("Mixed", 4, "nested", value)
                }
                Mixed::Clash {
                    state: state_field,
                    serializer: serializer_field,
                    map: map_field,
                } => {
                    let mut state = serializer.serialize_struct_variant("Mixed", 5, "clash", 3)?;
                    state.serialize_field("state", state_field)?;
                    state.serialize_field("serializer", serializer_field)?;
                    state.serialize_field("map", map_field)?;
                    state.end()
                }
            }
        }
    }

    const EXPECTING: &str = "enum Mixed";
    const VARIANTS: &[&str] = &["unit", "new", "some_text", "rec", "nested", "clash"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    const EXPECTING3: &str = "struct variant Mixed::Rec";
    const ELEMENTS3: &str = "struct variant Mixed::Rec with 2 elements";
    const FIELDS3: &[&str] = &["a", "b"];
    const FIELD3: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS3, false);

    struct __Visitor3;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor3 {
        type Value = Mixed;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING3)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Mixed, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Mixed::Rec {
                a: __serde_support::element(&mut seq, 0, ELEMENTS3)?,
                b: __serde_support::element(&mut seq, 1, ELEMENTS3)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Mixed, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None);
            while let Some(key) = map.next_key_seed(FIELD3)? {
                match key {
                    Some(0) => read(&mut slots.0, "a", &mut map)?,
                    Some(1) => read(&mut slots.1, "b", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Mixed::Rec {
                a: required(slots.0, "a")?,
                b: required(slots.1, "b")?,
            })
        }
    }

    const EXPECTING5: &str = "struct variant Mixed::Clash";
    const ELEMENTS5: &str = "struct variant Mixed::Clash with 3 elements";
    const FIELDS5: &[&str] = &["state", "serializer", "map"];
    const FIELD5: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS5, false);

    struct __Visitor5;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor5 {
        type Value = Mixed;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING5)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Mixed, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Mixed::Clash {
                state: __serde_support::element(&mut seq, 0, ELEMENTS5)?,
                serializer: __serde_support::element(&mut seq, 1, ELEMENTS5)?,
                map: __serde_support::element(&mut seq, 2, ELEMENTS5)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Mixed, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD5)? {
                match key {
                    Some(0) => read(&mut slots.0, "state", &mut map)?,
                    Some(1) => read(&mut slots.1, "serializer", &mut map)?,
                    Some(2) => read(&mut slots.2, "map", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Mixed::Clash {
                state: required(slots.0, "state")?,
                serializer: required(slots.1, "serializer")?,
                map: required(slots.2, "map")?,
            })
        }
    }

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Mixed;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Mixed, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            match index {
                0 => {
                    variant.unit_variant()?;
                    Ok(Mixed::Unit)
                }
                1 => variant.newtype_variant().map(Mixed::New),
                2 => variant.newtype_variant().map(Mixed::SomeText),
                3 => variant.struct_variant(FIELDS3, __Visitor3),
                4 => variant.newtype_variant().map(Mixed::Nested),
                5 => variant.struct_variant(FIELDS5, __Visitor5),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Mixed {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("Mixed", VARIANTS, __Visitor)
        }
    }
};

/// An enum of unit variants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Units {
    /// A variant.
    AlphaBeta,
    /// A variant.
    Gamma,
    /// A variant with an acronym.
    HTTPServer,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Units {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            let (index, name) = match self {
                Units::AlphaBeta => (0, "alpha_beta"),
                Units::Gamma => (1, "gamma"),
                Units::HTTPServer => (2, "h_t_t_p_server"),
            };
            serializer.serialize_unit_variant("Units", index, name)
        }
    }

    const EXPECTING: &str = "enum Units";
    const VARIANTS: &[&str] = &["alpha_beta", "gamma", "h_t_t_p_server"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Units;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Units, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            variant.unit_variant()?;
            match index {
                0 => Ok(Units::AlphaBeta),
                1 => Ok(Units::Gamma),
                2 => Ok(Units::HTTPServer),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Units {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("Units", VARIANTS, __Visitor)
        }
    }
};

/// An enum of one variant, without a rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum One {
    /// The variant.
    Only,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for One {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            let (index, name) = match self {
                One::Only => (0, "Only"),
            };
            serializer.serialize_unit_variant("One", index, name)
        }
    }

    const EXPECTING: &str = "enum One";
    const VARIANTS: &[&str] = &["Only"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = One;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<One, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            variant.unit_variant()?;
            match index {
                0 => Ok(One::Only),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for One {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("One", VARIANTS, __Visitor)
        }
    }
};

/// A transparent newtype.
#[derive(Debug, Clone, PartialEq)]
pub struct Rev(pub String);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Rev {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            ::serde::Serialize::serialize(&self.0, serializer)
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Rev {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            ::serde::Deserialize::deserialize(deserializer).map(Rev)
        }
    }
};

/// A tuple struct: its fields in order, as a sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair(pub u8, pub String);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Pair {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeTupleStruct as _;
            let mut state = serializer.serialize_tuple_struct("Pair", 2)?;
            state.serialize_field(&self.0)?;
            state.serialize_field(&self.1)?;
            state.end()
        }
    }

    const EXPECTING: &str = "tuple struct Pair";
    const ELEMENTS: &str = "tuple struct Pair with 2 elements";

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Pair;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Pair, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            let field1 = __serde_support::element(&mut seq, 1, ELEMENTS)?;
            Ok(Pair(field0, field1))
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Pair {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_tuple_struct("Pair", 2, __Visitor)
        }
    }
};

/// A tuple struct with a name of its own and an optional last field.
#[derive(Debug, Clone, PartialEq)]
pub struct Renamed(pub u32, pub Option<String>);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Renamed {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeTupleStruct as _;
            let mut state = serializer.serialize_tuple_struct("Couple", 2)?;
            state.serialize_field(&self.0)?;
            state.serialize_field(&self.1)?;
            state.end()
        }
    }

    const EXPECTING: &str = "a count and maybe a word";
    const ELEMENTS: &str = "a count and maybe a word";

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Renamed;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Renamed, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            let field1 = __serde_support::element(&mut seq, 1, ELEMENTS)?;
            Ok(Renamed(field0, field1))
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Renamed {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_tuple_struct("Couple", 2, __Visitor)
        }
    }
};

/// A newtype struct that is not transparent: written as a newtype struct.
#[derive(Debug, Clone, PartialEq)]
pub struct Meters(pub u64);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Meters {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            serializer.serialize_newtype_struct("Meters", &self.0)
        }
    }

    const EXPECTING: &str = "tuple struct Meters";
    const ELEMENTS: &str = "tuple struct Meters with 1 element";

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Meters;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_newtype_struct<__E>(
            self,
            deserializer: __E,
        ) -> ::core::result::Result<Meters, __E::Error>
        where
            __E: ::serde::Deserializer<'de>,
        {
            ::serde::Deserialize::deserialize(deserializer).map(Meters)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Meters, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            Ok(Meters(field0))
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Meters {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_newtype_struct("Meters", __Visitor)
        }
    }
};

/// A generic tuple struct around another of the definitions.
#[derive(Debug, Clone, PartialEq)]
pub struct Labelled<T>(pub T, pub Units, pub bool);

const _: () = {
    #[automatically_derived]
    impl<T> ::serde::Serialize for Labelled<T>
    where
        T: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeTupleStruct as _;
            let mut state = serializer.serialize_tuple_struct("Labelled", 3)?;
            state.serialize_field(&self.0)?;
            state.serialize_field(&self.1)?;
            state.serialize_field(&self.2)?;
            state.end()
        }
    }

    const EXPECTING: &str = "tuple struct Labelled";
    const ELEMENTS: &str = "tuple struct Labelled with 3 elements";

    struct __Visitor<T>(::core::marker::PhantomData<Labelled<T>>);

    #[automatically_derived]
    impl<'de, T> ::serde::de::Visitor<'de> for __Visitor<T>
    where
        T: ::serde::Deserialize<'de>,
    {
        type Value = Labelled<T>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Labelled<T>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            let field1 = __serde_support::element(&mut seq, 1, ELEMENTS)?;
            let field2 = __serde_support::element(&mut seq, 2, ELEMENTS)?;
            Ok(Labelled(field0, field1, field2))
        }
    }

    #[automatically_derived]
    impl<'de, T> ::serde::Deserialize<'de> for Labelled<T>
    where
        T: ::serde::Deserialize<'de>,
    {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_tuple_struct(
                "Labelled",
                3,
                __Visitor(::core::marker::PhantomData),
            )
        }
    }
};

/// A struct that keeps unknown fields in a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// A required field.
    pub url: String,
    /// A renamed optional field.
    pub push: Option<String>,
    /// Everything else.
    pub unknown: toml::Table,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Entry {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeMap as _;
            let mut state = serializer.serialize_map(None)?;
            state.serialize_entry(&"url", &self.url)?;
            if !Option::is_none(&self.push) {
                state.serialize_entry(&"push-url", &self.push)?;
            }
            __serde_support::flatten(&self.unknown, &mut state)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Entry";
    const FIELDS: &[&str] = &["url", "push-url"];
    const FIELD: __serde_support::FlatFieldKey = __serde_support::FlatFieldKey(FIELDS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Entry;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Entry, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{flattened, read, required};
            let mut slots = (None, None);
            let mut rest = Vec::new();
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Ok(0) => read(&mut slots.0, "url", &mut map)?,
                    Ok(1) => read(&mut slots.1, "push-url", &mut map)?,
                    Ok(_) => unreachable!("the seed reads no other key"),
                    Err(key) => rest.push(Some((key, map.next_value()?))),
                }
            }
            Ok(Entry {
                url: required(slots.0, "url")?,
                push: slots.1.unwrap_or_default(),
                unknown: flattened(&mut rest)?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Entry {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_map(__Visitor)
        }
    }
};

/// A struct that flattens a struct, an enum and a map.
#[derive(Debug, Clone, PartialEq)]
pub struct Outer {
    /// A required field.
    pub id: u32,
    /// A flattened struct.
    pub inner: Kebab,
    /// A flattened enum.
    pub mode: Mixed,
    /// Everything else.
    pub rest: BTreeMap<String, Value>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Outer {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeMap as _;
            let mut state = serializer.serialize_map(None)?;
            state.serialize_entry(&"id", &self.id)?;
            __serde_support::flatten(&self.inner, &mut state)?;
            __serde_support::flatten(&self.mode, &mut state)?;
            __serde_support::flatten(&self.rest, &mut state)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Outer";
    const FIELDS: &[&str] = &["id"];
    const FIELD: __serde_support::FlatFieldKey = __serde_support::FlatFieldKey(FIELDS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Outer;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Outer, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{flattened, read, required};
            let mut slots = (None,);
            let mut rest = Vec::new();
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Ok(0) => read(&mut slots.0, "id", &mut map)?,
                    Ok(_) => unreachable!("the seed reads no other key"),
                    Err(key) => rest.push(Some((key, map.next_value()?))),
                }
            }
            Ok(Outer {
                id: required(slots.0, "id")?,
                inner: flattened(&mut rest)?,
                mode: flattened(&mut rest)?,
                rest: flattened(&mut rest)?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Outer {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_map(__Visitor)
        }
    }
};

/// A generic struct that flattens its parameter; written only.
pub struct LatestResult<R> {
    /// A renamed field.
    pub result_type: &'static str,
    /// The flattened parameter.
    pub result: R,
    /// A renamed field.
    pub meta: Empty,
}

const _: () = {
    #[automatically_derived]
    impl<R> ::serde::Serialize for LatestResult<R>
    where
        R: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeMap as _;
            let mut state = serializer.serialize_map(None)?;
            state.serialize_entry(&"resultType", &self.result_type)?;
            __serde_support::flatten(&self.result, &mut state)?;
            state.serialize_entry(&"_meta", &self.meta)?;
            state.end()
        }
    }
};

/// A struct without fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Empty {}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Empty {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let state = serializer.serialize_struct("Empty", 0)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Empty";
    const FIELDS: &[&str] = &[];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Empty;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, _: __A) -> ::core::result::Result<Empty, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Empty {})
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Empty, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            while map.next_key_seed(FIELD)?.is_some() {
                map.next_value::<::serde::de::IgnoredAny>()?;
            }
            Ok(Empty {})
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Empty {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Empty", FIELDS, __Visitor)
        }
    }
};

/// A generic struct.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope<T> {
    /// A required field.
    pub ok: bool,
    /// An optional field of the parameter.
    pub result: Option<T>,
    /// An optional field.
    pub error: Option<OpError>,
}

const _: () = {
    #[automatically_derived]
    impl<T> ::serde::Serialize for Envelope<T>
    where
        T: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 1;
            len += usize::from(!Option::is_none(&self.result));
            len += usize::from(!Option::is_none(&self.error));
            let mut state = serializer.serialize_struct("Envelope", len)?;
            state.serialize_field("ok", &self.ok)?;
            state.field("result", &self.result, Option::is_none)?;
            state.field("error", &self.error, Option::is_none)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Envelope";
    const ELEMENTS: &str = "struct Envelope with 3 elements";
    const FIELDS: &[&str] = &["ok", "result", "error"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor<T>(::core::marker::PhantomData<Envelope<T>>);

    #[automatically_derived]
    impl<'de, T> ::serde::de::Visitor<'de> for __Visitor<T>
    where
        T: ::serde::Deserialize<'de>,
    {
        type Value = Envelope<T>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Envelope<T>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Envelope {
                ok: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                result: __serde_support::element(&mut seq, 1, ELEMENTS)?,
                error: __serde_support::element(&mut seq, 2, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Envelope<T>, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "ok", &mut map)?,
                    Some(1) => read(&mut slots.1, "result", &mut map)?,
                    Some(2) => read(&mut slots.2, "error", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Envelope {
                ok: required(slots.0, "ok")?,
                result: required(slots.1, "result")?,
                error: required(slots.2, "error")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de, T> ::serde::Deserialize<'de> for Envelope<T>
    where
        T: ::serde::Deserialize<'de>,
    {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct(
                "Envelope",
                FIELDS,
                __Visitor(::core::marker::PhantomData),
            )
        }
    }
};

/// A generic struct whose parameter is required.
#[derive(Debug, Clone, PartialEq)]
pub struct WireRequest<T> {
    /// A required field.
    pub op: String,
    /// The parameter.
    pub req: T,
    /// The parameter, defaulted.
    pub spare: T,
}

const _: () = {
    #[automatically_derived]
    impl<T> ::serde::Serialize for WireRequest<T>
    where
        T: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("WireRequest", 3)?;
            state.serialize_field("op", &self.op)?;
            state.serialize_field("req", &self.req)?;
            state.serialize_field("spare", &self.spare)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct WireRequest";
    const ELEMENTS: &str = "struct WireRequest with 3 elements";
    const FIELDS: &[&str] = &["op", "req", "spare"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor<T>(::core::marker::PhantomData<WireRequest<T>>);

    #[automatically_derived]
    impl<'de, T> ::serde::de::Visitor<'de> for __Visitor<T>
    where
        T: ::serde::Deserialize<'de>,
        T: ::core::default::Default,
    {
        type Value = WireRequest<T>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<WireRequest<T>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(WireRequest {
                op: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                req: __serde_support::element(&mut seq, 1, ELEMENTS)?,
                spare: seq.next_element()?.unwrap_or_default(),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<WireRequest<T>, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "op", &mut map)?,
                    Some(1) => read(&mut slots.1, "req", &mut map)?,
                    Some(2) => read(&mut slots.2, "spare", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(WireRequest {
                op: required(slots.0, "op")?,
                req: required(slots.1, "req")?,
                spare: slots.2.unwrap_or_default(),
            })
        }
    }

    #[automatically_derived]
    impl<'de, T> ::serde::Deserialize<'de> for WireRequest<T>
    where
        T: ::serde::Deserialize<'de>,
        T: ::core::default::Default,
    {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct(
                "WireRequest",
                FIELDS,
                __Visitor(::core::marker::PhantomData),
            )
        }
    }
};

/// A struct that borrows from its input by request.
#[derive(Debug)]
pub struct RawStep<'a> {
    /// An owned field.
    pub args: String,
    /// A defaulted field.
    pub env: BTreeMap<String, String>,
    /// A borrowed optional field.
    pub stdin: Option<&'a RawValue>,
    /// An owned field.
    pub exit: i64,
    /// A borrowed field.
    pub stdout: &'a RawValue,
}

const _: () = {
    const EXPECTING: &str = "struct RawStep";
    const ELEMENTS: &str = "struct RawStep with 5 elements";
    const FIELDS: &[&str] = &["args", "env", "stdin", "exit", "stdout"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor<'a>(::core::marker::PhantomData<RawStep<'a>>);

    #[automatically_derived]
    impl<'de: 'a, 'a> ::serde::de::Visitor<'de> for __Visitor<'a> {
        type Value = RawStep<'a>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<RawStep<'a>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(RawStep {
                args: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                env: seq.next_element()?.unwrap_or_default(),
                stdin: seq.next_element()?.unwrap_or_default(),
                exit: __serde_support::element(&mut seq, 3, ELEMENTS)?,
                stdout: __serde_support::element(&mut seq, 4, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<RawStep<'a>, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "args", &mut map)?,
                    Some(1) => read(&mut slots.1, "env", &mut map)?,
                    Some(2) => read(&mut slots.2, "stdin", &mut map)?,
                    Some(3) => read(&mut slots.3, "exit", &mut map)?,
                    Some(4) => read(&mut slots.4, "stdout", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(RawStep {
                args: required(slots.0, "args")?,
                env: slots.1.unwrap_or_default(),
                stdin: slots.2.unwrap_or_default(),
                exit: required(slots.3, "exit")?,
                stdout: required(slots.4, "stdout")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de: 'a, 'a> ::serde::Deserialize<'de> for RawStep<'a> {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct(
                "RawStep",
                FIELDS,
                __Visitor(::core::marker::PhantomData),
            )
        }
    }
};

/// A struct that borrows from its input without being asked.
#[derive(Debug, PartialEq)]
pub struct Borrowed<'a> {
    /// A borrowed string.
    pub id: &'a str,
    /// Borrowed bytes.
    pub bytes: &'a [u8],
    /// A borrowed optional string.
    pub maybe: Option<&'a str>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Borrowed<'_> {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Borrowed", 3)?;
            state.serialize_field("id", &self.id)?;
            state.serialize_field("bytes", &self.bytes)?;
            state.serialize_field("maybe", &self.maybe)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Borrowed";
    const ELEMENTS: &str = "struct Borrowed with 3 elements";
    const FIELDS: &[&str] = &["id", "bytes", "maybe"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor<'a>(::core::marker::PhantomData<Borrowed<'a>>);

    #[automatically_derived]
    impl<'de: 'a, 'a> ::serde::de::Visitor<'de> for __Visitor<'a> {
        type Value = Borrowed<'a>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Borrowed<'a>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Borrowed {
                id: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                bytes: __serde_support::element(&mut seq, 1, ELEMENTS)?,
                maybe: __serde_support::element(&mut seq, 2, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Borrowed<'a>, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "id", &mut map)?,
                    Some(1) => read(&mut slots.1, "bytes", &mut map)?,
                    Some(2) => read(&mut slots.2, "maybe", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Borrowed {
                id: required(slots.0, "id")?,
                bytes: required(slots.1, "bytes")?,
                maybe: required(slots.2, "maybe")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de: 'a, 'a> ::serde::Deserialize<'de> for Borrowed<'a> {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct(
                "Borrowed",
                FIELDS,
                __Visitor(::core::marker::PhantomData),
            )
        }
    }
};

/// A written-only struct with a lifetime and a type parameter.
pub struct Response<'a, R> {
    /// A static string.
    pub jsonrpc: &'static str,
    /// A borrowed value.
    pub id: &'a Value,
    /// The parameter.
    pub result: R,
}

const _: () = {
    #[automatically_derived]
    impl<R> ::serde::Serialize for Response<'_, R>
    where
        R: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Response", 3)?;
            state.serialize_field("jsonrpc", &self.jsonrpc)?;
            state.serialize_field("id", &self.id)?;
            state.serialize_field("result", &self.result)?;
            state.end()
        }
    }
};

/// A written-only struct with a lifetime.
pub struct ErrorResponse<'a> {
    /// A static string.
    pub jsonrpc: &'static str,
    /// A borrowed optional value.
    pub id: Option<&'a Value>,
    /// A nested struct.
    pub error: OpError,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for ErrorResponse<'_> {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 2;
            len += usize::from(!Option::is_none(&self.id));
            let mut state = serializer.serialize_struct("ErrorResponse", len)?;
            state.serialize_field("jsonrpc", &self.jsonrpc)?;
            state.field("id", &self.id, Option::is_none)?;
            state.serialize_field("error", &self.error)?;
            state.end()
        }
    }
};

/// A read-only struct.
#[derive(Debug, PartialEq)]
pub struct ReadOnly {
    /// A required field.
    pub path: String,
    /// A defaulted field with a long path to its default.
    pub limit_of_the_number_of_entries: usize,
    /// A nested enum.
    pub units: Units,
}

const _: () = {
    const EXPECTING: &str = "struct ReadOnly";
    const ELEMENTS: &str = "struct ReadOnly with 3 elements";
    const FIELDS: &[&str] = &["path", "limit_of_the_number_of_entries", "units"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, true);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = ReadOnly;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<ReadOnly, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(ReadOnly {
                path: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                limit_of_the_number_of_entries: seq
                    .next_element()?
                    .unwrap_or_else(crate::helpers::a_default_with_quite_a_long_name),
                units: seq
                    .next_element()?
                    .unwrap_or_else(crate::helpers::default_units),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<ReadOnly, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "path", &mut map)?,
                    Some(1) => read(&mut slots.1, "limit_of_the_number_of_entries", &mut map)?,
                    Some(2) => read(&mut slots.2, "units", &mut map)?,
                    _ => unreachable!("the seed reads no other key"),
                }
            }
            Ok(ReadOnly {
                path: required(slots.0, "path")?,
                limit_of_the_number_of_entries: slots
                    .1
                    .unwrap_or_else(crate::helpers::a_default_with_quite_a_long_name),
                units: slots.2.unwrap_or_else(crate::helpers::default_units),
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for ReadOnly {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("ReadOnly", FIELDS, __Visitor)
        }
    }
};

/// Long names, which the generated code has to break lines for.
#[derive(Debug, Clone, PartialEq)]
pub struct LongNames {
    /// A long name with a skip test.
    pub the_changeset_description_as_it_was_given: Option<String>,
    /// A long name with a long skip test.
    pub the_number_of_bytes_dropped_from_the_end: u64,
    /// A long required name.
    pub a_required_field_with_a_name_that_goes_on: String,
    /// A long name with a default from a function.
    pub a_defaulted_field_with_a_name_that_goes_on: usize,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for LongNames {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 2;
            len += usize::from(!Option::is_none(
                &self.the_changeset_description_as_it_was_given,
            ));
            len += usize::from(!crate::helpers::is_zero(
                &self.the_number_of_bytes_dropped_from_the_end,
            ));
            let mut state = serializer.serialize_struct("LongNames", len)?;
            state.field(
                "the_changeset_description_as_it_was_given",
                &self.the_changeset_description_as_it_was_given,
                Option::is_none,
            )?;
            state.field(
                "the_number_of_bytes_dropped_from_the_end",
                &self.the_number_of_bytes_dropped_from_the_end,
                crate::helpers::is_zero,
            )?;
            state.serialize_field(
                "a_required_field_with_a_name_that_goes_on",
                &self.a_required_field_with_a_name_that_goes_on,
            )?;
            state.serialize_field(
                "a_defaulted_field_with_a_name_that_goes_on",
                &self.a_defaulted_field_with_a_name_that_goes_on,
            )?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct LongNames";
    const ELEMENTS: &str = "struct LongNames with 4 elements";
    const FIELDS: &[&str] = &[
        "the_changeset_description_as_it_was_given",
        "the_number_of_bytes_dropped_from_the_end",
        "a_required_field_with_a_name_that_goes_on",
        "a_defaulted_field_with_a_name_that_goes_on",
    ];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = LongNames;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<LongNames, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(LongNames {
                the_changeset_description_as_it_was_given: seq.next_element()?.unwrap_or_default(),
                the_number_of_bytes_dropped_from_the_end: seq.next_element()?.unwrap_or_default(),
                a_required_field_with_a_name_that_goes_on: __serde_support::element(
                    &mut seq, 2, ELEMENTS,
                )?,
                a_defaulted_field_with_a_name_that_goes_on: seq
                    .next_element()?
                    .unwrap_or_else(crate::helpers::a_default_with_quite_a_long_name),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<LongNames, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(
                        &mut slots.0,
                        "the_changeset_description_as_it_was_given",
                        &mut map,
                    )?,
                    Some(1) => read(
                        &mut slots.1,
                        "the_number_of_bytes_dropped_from_the_end",
                        &mut map,
                    )?,
                    Some(2) => read(
                        &mut slots.2,
                        "a_required_field_with_a_name_that_goes_on",
                        &mut map,
                    )?,
                    Some(3) => read(
                        &mut slots.3,
                        "a_defaulted_field_with_a_name_that_goes_on",
                        &mut map,
                    )?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(LongNames {
                the_changeset_description_as_it_was_given: slots.0.unwrap_or_default(),
                the_number_of_bytes_dropped_from_the_end: slots.1.unwrap_or_default(),
                a_required_field_with_a_name_that_goes_on: required(
                    slots.2,
                    "a_required_field_with_a_name_that_goes_on",
                )?,
                a_defaulted_field_with_a_name_that_goes_on: slots
                    .3
                    .unwrap_or_else(crate::helpers::a_default_with_quite_a_long_name),
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for LongNames {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("LongNames", FIELDS, __Visitor)
        }
    }
};

/// A struct with as many fields as the largest of the workspace.
#[derive(Debug, Clone, PartialEq)]
pub struct Big {
    /// Field 0.
    pub field_number_a: Option<u32>,
    /// Field 1.
    pub plain_number_b: String,
    /// Field 2.
    pub field_number_c: Option<u32>,
    /// Field 3.
    pub plain_number_d: String,
    /// Field 4.
    pub field_number_e: Option<u32>,
    /// Field 5.
    pub plain_number_f: String,
    /// Field 6.
    pub field_number_g: Option<u32>,
    /// Field 7.
    pub plain_number_h: String,
    /// Field 8.
    pub field_number_i: Option<u32>,
    /// Field 9.
    pub plain_number_j: String,
    /// Field 10.
    pub field_number_k: Option<u32>,
    /// Field 11.
    pub plain_number_l: String,
    /// Field 12.
    pub field_number_m: Option<u32>,
    /// Field 13.
    pub plain_number_n: String,
    /// Field 14.
    pub field_number_o: Option<u32>,
    /// Field 15.
    pub plain_number_p: String,
    /// Field 16.
    pub field_number_q: Option<u32>,
    /// Field 17.
    pub plain_number_r: String,
    /// Field 18.
    pub field_number_s: Option<u32>,
    /// Field 19.
    pub plain_number_t: String,
    /// Field 20.
    pub field_number_u: Option<u32>,
    /// Field 21.
    pub plain_number_v: String,
    /// Field 22.
    pub field_number_w: Option<u32>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Big {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 11;
            len += usize::from(!Option::is_none(&self.field_number_a));
            len += usize::from(!Option::is_none(&self.field_number_c));
            len += usize::from(!Option::is_none(&self.field_number_e));
            len += usize::from(!Option::is_none(&self.field_number_g));
            len += usize::from(!Option::is_none(&self.field_number_i));
            len += usize::from(!Option::is_none(&self.field_number_k));
            len += usize::from(!Option::is_none(&self.field_number_m));
            len += usize::from(!Option::is_none(&self.field_number_o));
            len += usize::from(!Option::is_none(&self.field_number_q));
            len += usize::from(!Option::is_none(&self.field_number_s));
            len += usize::from(!Option::is_none(&self.field_number_u));
            len += usize::from(!Option::is_none(&self.field_number_w));
            let mut state = serializer.serialize_struct("Big", len)?;
            state.field("field_number_a", &self.field_number_a, Option::is_none)?;
            state.serialize_field("plain_number_b", &self.plain_number_b)?;
            state.field("field_number_c", &self.field_number_c, Option::is_none)?;
            state.serialize_field("plain_number_d", &self.plain_number_d)?;
            state.field("field_number_e", &self.field_number_e, Option::is_none)?;
            state.serialize_field("plain_number_f", &self.plain_number_f)?;
            state.field("field_number_g", &self.field_number_g, Option::is_none)?;
            state.serialize_field("plain_number_h", &self.plain_number_h)?;
            state.field("field_number_i", &self.field_number_i, Option::is_none)?;
            state.serialize_field("plain_number_j", &self.plain_number_j)?;
            state.field("field_number_k", &self.field_number_k, Option::is_none)?;
            state.serialize_field("plain_number_l", &self.plain_number_l)?;
            state.field("field_number_m", &self.field_number_m, Option::is_none)?;
            state.serialize_field("plain_number_n", &self.plain_number_n)?;
            state.field("field_number_o", &self.field_number_o, Option::is_none)?;
            state.serialize_field("plain_number_p", &self.plain_number_p)?;
            state.field("field_number_q", &self.field_number_q, Option::is_none)?;
            state.serialize_field("plain_number_r", &self.plain_number_r)?;
            state.field("field_number_s", &self.field_number_s, Option::is_none)?;
            state.serialize_field("plain_number_t", &self.plain_number_t)?;
            state.field("field_number_u", &self.field_number_u, Option::is_none)?;
            state.serialize_field("plain_number_v", &self.plain_number_v)?;
            state.field("field_number_w", &self.field_number_w, Option::is_none)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Big";
    const ELEMENTS: &str = "struct Big with 23 elements";
    const FIELDS: &[&str] = &[
        "field_number_a",
        "plain_number_b",
        "field_number_c",
        "plain_number_d",
        "field_number_e",
        "plain_number_f",
        "field_number_g",
        "plain_number_h",
        "field_number_i",
        "plain_number_j",
        "field_number_k",
        "plain_number_l",
        "field_number_m",
        "plain_number_n",
        "field_number_o",
        "plain_number_p",
        "field_number_q",
        "plain_number_r",
        "field_number_s",
        "plain_number_t",
        "field_number_u",
        "plain_number_v",
        "field_number_w",
    ];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Big;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Big, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Big {
                field_number_a: seq.next_element()?.unwrap_or_default(),
                plain_number_b: __serde_support::element(&mut seq, 1, ELEMENTS)?,
                field_number_c: seq.next_element()?.unwrap_or_default(),
                plain_number_d: __serde_support::element(&mut seq, 3, ELEMENTS)?,
                field_number_e: seq.next_element()?.unwrap_or_default(),
                plain_number_f: __serde_support::element(&mut seq, 5, ELEMENTS)?,
                field_number_g: seq.next_element()?.unwrap_or_default(),
                plain_number_h: __serde_support::element(&mut seq, 7, ELEMENTS)?,
                field_number_i: seq.next_element()?.unwrap_or_default(),
                plain_number_j: __serde_support::element(&mut seq, 9, ELEMENTS)?,
                field_number_k: seq.next_element()?.unwrap_or_default(),
                plain_number_l: __serde_support::element(&mut seq, 11, ELEMENTS)?,
                field_number_m: seq.next_element()?.unwrap_or_default(),
                plain_number_n: __serde_support::element(&mut seq, 13, ELEMENTS)?,
                field_number_o: seq.next_element()?.unwrap_or_default(),
                plain_number_p: __serde_support::element(&mut seq, 15, ELEMENTS)?,
                field_number_q: seq.next_element()?.unwrap_or_default(),
                plain_number_r: __serde_support::element(&mut seq, 17, ELEMENTS)?,
                field_number_s: seq.next_element()?.unwrap_or_default(),
                plain_number_t: __serde_support::element(&mut seq, 19, ELEMENTS)?,
                field_number_u: seq.next_element()?.unwrap_or_default(),
                plain_number_v: __serde_support::element(&mut seq, 21, ELEMENTS)?,
                field_number_w: seq.next_element()?.unwrap_or_default(),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Big, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (
                None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                None, None, None, None, None, None, None, None, None,
            );
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "field_number_a", &mut map)?,
                    Some(1) => read(&mut slots.1, "plain_number_b", &mut map)?,
                    Some(2) => read(&mut slots.2, "field_number_c", &mut map)?,
                    Some(3) => read(&mut slots.3, "plain_number_d", &mut map)?,
                    Some(4) => read(&mut slots.4, "field_number_e", &mut map)?,
                    Some(5) => read(&mut slots.5, "plain_number_f", &mut map)?,
                    Some(6) => read(&mut slots.6, "field_number_g", &mut map)?,
                    Some(7) => read(&mut slots.7, "plain_number_h", &mut map)?,
                    Some(8) => read(&mut slots.8, "field_number_i", &mut map)?,
                    Some(9) => read(&mut slots.9, "plain_number_j", &mut map)?,
                    Some(10) => read(&mut slots.10, "field_number_k", &mut map)?,
                    Some(11) => read(&mut slots.11, "plain_number_l", &mut map)?,
                    Some(12) => read(&mut slots.12, "field_number_m", &mut map)?,
                    Some(13) => read(&mut slots.13, "plain_number_n", &mut map)?,
                    Some(14) => read(&mut slots.14, "field_number_o", &mut map)?,
                    Some(15) => read(&mut slots.15, "plain_number_p", &mut map)?,
                    Some(16) => read(&mut slots.16, "field_number_q", &mut map)?,
                    Some(17) => read(&mut slots.17, "plain_number_r", &mut map)?,
                    Some(18) => read(&mut slots.18, "field_number_s", &mut map)?,
                    Some(19) => read(&mut slots.19, "plain_number_t", &mut map)?,
                    Some(20) => read(&mut slots.20, "field_number_u", &mut map)?,
                    Some(21) => read(&mut slots.21, "plain_number_v", &mut map)?,
                    Some(22) => read(&mut slots.22, "field_number_w", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Big {
                field_number_a: slots.0.unwrap_or_default(),
                plain_number_b: required(slots.1, "plain_number_b")?,
                field_number_c: slots.2.unwrap_or_default(),
                plain_number_d: required(slots.3, "plain_number_d")?,
                field_number_e: slots.4.unwrap_or_default(),
                plain_number_f: required(slots.5, "plain_number_f")?,
                field_number_g: slots.6.unwrap_or_default(),
                plain_number_h: required(slots.7, "plain_number_h")?,
                field_number_i: slots.8.unwrap_or_default(),
                plain_number_j: required(slots.9, "plain_number_j")?,
                field_number_k: slots.10.unwrap_or_default(),
                plain_number_l: required(slots.11, "plain_number_l")?,
                field_number_m: slots.12.unwrap_or_default(),
                plain_number_n: required(slots.13, "plain_number_n")?,
                field_number_o: slots.14.unwrap_or_default(),
                plain_number_p: required(slots.15, "plain_number_p")?,
                field_number_q: slots.16.unwrap_or_default(),
                plain_number_r: required(slots.17, "plain_number_r")?,
                field_number_s: slots.18.unwrap_or_default(),
                plain_number_t: required(slots.19, "plain_number_t")?,
                field_number_u: slots.20.unwrap_or_default(),
                plain_number_v: required(slots.21, "plain_number_v")?,
                field_number_w: slots.22.unwrap_or_default(),
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Big {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Big", FIELDS, __Visitor)
        }
    }
};

/// Declares an enum from a table, the way the workspace's error codes are declared.
macro_rules! codes {
    ($($(#[$doc:meta])* $variant:ident => $code:literal;)+) => {
        /// A code.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code {
            $($(#[$doc])* $variant,)+
        }

        const _: () = {
            #[automatically_derived]
            impl ::serde::Serialize for Code {
                fn serialize<__S>(
                    &self,
                    serializer: __S,
                ) -> ::core::result::Result<__S::Ok, __S::Error>
                where
                    __S: ::serde::Serializer,
                {
                    match self {
                        $(Code::$variant => {
                            let index = Code::$variant as u32;
                            serializer.serialize_unit_variant("Code", index, $code)
                        })+
                    }
                }
            }

            const EXPECTING: &str = "enum Code";
            const VARIANTS: &[&str] = &[$($code),+];
            const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

            struct __Visitor;

            #[automatically_derived]
            impl<'de> ::serde::de::Visitor<'de> for __Visitor {
                type Value = Code;

                fn expecting(
                    &self,
                    formatter: &mut ::core::fmt::Formatter<'_>,
                ) -> ::core::fmt::Result {
                    formatter.write_str(EXPECTING)
                }

                fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Code, __A::Error>
                where
                    __A: ::serde::de::EnumAccess<'de>,
                {
                    use ::serde::de::VariantAccess as _;
                    let (index, variant) = data.variant_seed(VARIANT)?;
                    variant.unit_variant()?;
                    $(
                        if index == Code::$variant as usize {
                            return Ok(Code::$variant);
                        }
                    )+
                    unreachable!("the seed reads no other variant")
                }
            }

            #[automatically_derived]
            impl<'de> ::serde::Deserialize<'de> for Code {
                fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
                where
                    __D: ::serde::Deserializer<'de>,
                {
                    deserializer.deserialize_enum("Code", VARIANTS, __Visitor)
                }
            }
        };
    };
}

codes! {
    /// A code.
    ExistsAlready => "E_EXISTS";
    /// A code.
    NotARepo => "E_NOT_A_REPO";
    /// A code.
    Internal => "E_INTERNAL";
}

/// Reads and writes a struct that is declared in a function, renamed, with its own text
/// for what it expects.
pub fn local_identity(input: &str) -> String {
    #[derive(Debug)]
    struct Raw {
        name: String,
        email: Option<String>,
    }

    const _: () = {
        #[automatically_derived]
        impl ::serde::Serialize for Raw {
            fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
            where
                __S: ::serde::Serializer,
            {
                use ::serde::ser::SerializeStruct as _;
                let mut state = serializer.serialize_struct("Identity", 2)?;
                state.serialize_field("name", &self.name)?;
                state.serialize_field("email", &self.email)?;
                state.end()
            }
        }

        const EXPECTING: &str = "struct Identity";
        const ELEMENTS: &str = "struct Identity";
        const FIELDS: &[&str] = &["name", "email"];
        const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

        struct __Visitor;

        #[automatically_derived]
        impl<'de> ::serde::de::Visitor<'de> for __Visitor {
            type Value = Raw;

            fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                formatter.write_str(EXPECTING)
            }

            fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Raw, __A::Error>
            where
                __A: ::serde::de::SeqAccess<'de>,
            {
                Ok(Raw {
                    name: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                    email: seq.next_element()?.unwrap_or_default(),
                })
            }

            fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Raw, __A::Error>
            where
                __A: ::serde::de::MapAccess<'de>,
            {
                use __serde_support::{read, required};
                let mut slots = (None, None);
                while let Some(key) = map.next_key_seed(FIELD)? {
                    match key {
                        Some(0) => read(&mut slots.0, "name", &mut map)?,
                        Some(1) => read(&mut slots.1, "email", &mut map)?,
                        _ => {
                            map.next_value::<::serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Raw {
                    name: required(slots.0, "name")?,
                    email: slots.1.unwrap_or_default(),
                })
            }
        }

        #[automatically_derived]
        impl<'de> ::serde::Deserialize<'de> for Raw {
            fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
            where
                __D: ::serde::Deserializer<'de>,
            {
                deserializer.deserialize_struct("Identity", FIELDS, __Visitor)
            }
        }
    };

    let read = serde_json::from_str::<Raw>(input).map_err(|error| error.to_string());
    let again = serde_json::from_str::<Value>(input)
        .map_err(|error| error.to_string())
        .and_then(|value| serde_json::from_value::<Raw>(value).map_err(|error| error.to_string()));
    let bytes = postcard::from_bytes::<Raw>(input.as_bytes()).map_err(|error| error.to_string());
    let written = read
        .as_ref()
        .map(|raw| serde_json::to_string(raw).map_err(|error| error.to_string()));
    format!("{read:?} {again:?} {bytes:?} {written:?}")
}

/// A module of its own, which gets its own helpers.
pub mod nested {
    /// A struct in a nested module.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Inner {
        /// A required field.
        pub depth: u8,
        /// A skipped field.
        pub children: Vec<Inner>,
    }

    const _: () = {
        #[automatically_derived]
        impl ::serde::Serialize for Inner {
            fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
            where
                __S: ::serde::Serializer,
            {
                use __serde_support::SkipField as _;
                use ::serde::ser::SerializeStruct as _;
                let mut len = 1;
                len += usize::from(!Vec::is_empty(&self.children));
                let mut state = serializer.serialize_struct("Inner", len)?;
                state.serialize_field("depth", &self.depth)?;
                state.field("children", &self.children, Vec::is_empty)?;
                state.end()
            }
        }

        const EXPECTING: &str = "struct Inner";
        const ELEMENTS: &str = "struct Inner with 2 elements";
        const FIELDS: &[&str] = &["depth", "children"];
        const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

        struct __Visitor;

        #[automatically_derived]
        impl<'de> ::serde::de::Visitor<'de> for __Visitor {
            type Value = Inner;

            fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                formatter.write_str(EXPECTING)
            }

            fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Inner, __A::Error>
            where
                __A: ::serde::de::SeqAccess<'de>,
            {
                Ok(Inner {
                    depth: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                    children: seq.next_element()?.unwrap_or_default(),
                })
            }

            fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Inner, __A::Error>
            where
                __A: ::serde::de::MapAccess<'de>,
            {
                use __serde_support::{read, required};
                let mut slots = (None, None);
                while let Some(key) = map.next_key_seed(FIELD)? {
                    match key {
                        Some(0) => read(&mut slots.0, "depth", &mut map)?,
                        Some(1) => read(&mut slots.1, "children", &mut map)?,
                        _ => {
                            map.next_value::<::serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Inner {
                    depth: required(slots.0, "depth")?,
                    children: slots.1.unwrap_or_default(),
                })
            }
        }

        #[automatically_derived]
        impl<'de> ::serde::Deserialize<'de> for Inner {
            fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
            where
                __D: ::serde::Deserializer<'de>,
            {
                deserializer.deserialize_struct("Inner", FIELDS, __Visitor)
            }
        }
    };

    /// What the serde impls of this module share. Generated by swarmops-expand.
    mod __serde_support {
        // Parts of this module follow serde's own helpers (MIT OR Apache-2.0); see swarmops-expand's NOTICE.md.

        use ::core::fmt;
        use ::core::marker::PhantomData;
        use ::serde::de;
        use ::serde::ser;

        /// The name of a type, a variant or a field.
        type Name = &'static str;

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
    }
}

/// What the serde impls of this module share. Generated by swarmops-expand.
mod __serde_support {
    // Parts of this module follow serde's own helpers (MIT OR Apache-2.0); see swarmops-expand's NOTICE.md.

    use ::core::fmt;
    use ::core::marker::PhantomData;
    use ::serde::de;
    use ::serde::ser;

    /// The name of a type, a variant or a field.
    type Name = &'static str;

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

    /// Reads an internally tagged enum: the variant its tag names, and everything
    /// else kept.
    pub(super) fn tagged<'de, D>(
        deserializer: D,
        tag: Name,
        variants: &'static [Name],
        expecting: Name,
    ) -> Result<(usize, Content<'de>), D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(TaggedVisitor {
            tag,
            variants,
            expecting,
        })
    }

    /// Splits the input of an internally tagged enum into its tag and the rest.
    struct TaggedVisitor {
        tag: Name,
        variants: &'static [Name],
        expecting: Name,
    }

    #[automatically_derived]
    impl<'de> de::Visitor<'de> for TaggedVisitor {
        type Value = (usize, Content<'de>);

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.expecting)
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: de::SeqAccess<'de>,
        {
            let Some(variant) = seq.next_element_seed(VariantKey(self.variants))? else {
                return Err(de::Error::missing_field(self.tag));
            };
            let rest = de::value::SeqAccessDeserializer::new(seq);
            Ok((variant, de::Deserialize::deserialize(rest)?))
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: de::MapAccess<'de>,
        {
            let mut variant = None;
            let mut entries = Vec::new();
            while let Some(key) = map.next_key::<Content<'de>>()? {
                if key.as_str() == Some(self.tag) {
                    if variant.is_some() {
                        return Err(de::Error::duplicate_field(self.tag));
                    }
                    variant = Some(map.next_value_seed(VariantKey(self.variants))?);
                } else {
                    entries.push((key, map.next_value()?));
                }
            }
            match variant {
                Some(variant) => Ok((variant, Content::Map(entries))),
                None => Err(de::Error::missing_field(self.tag)),
            }
        }
    }

    /// Reads what an internally tagged enum holds beside the tag of a unit variant, and
    /// returns that variant.
    pub(super) fn tagged_unit<T, E>(
        content: &Content<'_>,
        expecting: &str,
        variant: T,
    ) -> Result<T, E>
    where
        E: de::Error,
    {
        let deserializer = Reader::new(content, true);
        de::Deserializer::deserialize_any(deserializer, UnitVisitor(expecting))?;
        Ok(variant)
    }

    /// Accepts what may stand beside the tag of a unit variant: nothing that is read.
    struct UnitVisitor<'a>(&'a str);

    #[automatically_derived]
    impl<'de> de::Visitor<'de> for UnitVisitor<'_> {
        type Value = ();

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.0)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, _: A) -> Result<(), A::Error> {
            Ok(())
        }

        fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
        where
            A: de::MapAccess<'de>,
        {
            while map
                .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                .is_some()
            {}
            Ok(())
        }
    }

    /// Reads what an internally tagged enum holds beside the tag of a struct variant.
    pub(super) fn tagged_struct<'de, V, E>(
        content: &Content<'de>,
        visitor: V,
    ) -> Result<V::Value, E>
    where
        V: de::Visitor<'de>,
        E: de::Error,
    {
        let deserializer = Reader::new(content, true);
        de::Deserializer::deserialize_any(deserializer, visitor)
    }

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
}
