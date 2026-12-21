//! Definitions that derive `JsonSchema` in every form the workspace uses.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// The most attempts.
pub const MAX_ATTEMPTS: u32 = 9;
/// The longest name.
pub const MAX_NAME_LEN: usize = 64;

fn default_limit() -> usize {
    50
}

fn default_depth() -> u32 {
    3
}

fn default_mode() -> Mode {
    Mode::ReadWrite
}

fn is_zero(value: &u128) -> bool {
    *value == 0
}

fn name_pattern() -> &'static str {
    "^[a-z]+/[a-z0-9-]+$"
}

fn null_as_empty<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Map<String, Value>, D::Error> {
    Ok(Option::<Map<String, Value>>::deserialize(deserializer)?.unwrap_or_default())
}

fn require_details(schema: &mut schemars::Schema) {
    if let Some(Value::Array(required)) = schema.get_mut("required") {
        required.push(Value::from("details"));
    }
}

fn mark(schema: &mut schemars::Schema) {
    schema.insert("x-marked".to_owned(), Value::Bool(true));
}

/// A revision: a name that resolves to one changeset.
///
/// The second paragraph says "more", with a \ backslash and a `code` span.
#[derive(Debug, Clone, PartialEq, Eq)]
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

    const DOC: &str = "A revision: a name that resolves to one changeset.\n\
        \n\
        The second paragraph says \"more\", with a \\ backslash and a `code` span.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Rev {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Rev")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Rev"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let mut schema = generator.subschema_for::<String>();
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bare(pub Vec<u32>);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Bare {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            ::serde::Serialize::serialize(&self.0, serializer)
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Bare {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            ::serde::Deserialize::deserialize(deserializer).map(Bare)
        }
    }

    #[automatically_derived]
    impl ::schemars::JsonSchema for Bare {
        fn inline_schema() -> bool {
            <Vec<u32> as ::schemars::JsonSchema>::inline_schema()
        }

        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            <Vec<u32> as ::schemars::JsonSchema>::schema_name()
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            <Vec<u32> as ::schemars::JsonSchema>::schema_id()
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            <Vec<u32> as ::schemars::JsonSchema>::json_schema(generator)
        }
    }
};

/// A tuple struct: an array of exactly its fields.
///
/// A second paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Couple(pub u32, pub Option<Rev>, pub Mode);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Couple {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeTupleStruct as _;
            let mut state = serializer.serialize_tuple_struct("Couple", 3)?;
            state.serialize_field(&self.0)?;
            state.serialize_field(&self.1)?;
            state.serialize_field(&self.2)?;
            state.end()
        }
    }

    const EXPECTING: &str = "tuple struct Couple";
    const ELEMENTS: &str = "tuple struct Couple with 3 elements";

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Couple;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Couple, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            let field1 = __serde_support::element(&mut seq, 1, ELEMENTS)?;
            let field2 = __serde_support::element(&mut seq, 2, ELEMENTS)?;
            Ok(Couple(field0, field1, field2))
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Couple {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_tuple_struct("Couple", 3, __Visitor)
        }
    }

    const DOC: &str = "A tuple struct: an array of exactly its fields.\n\nA second paragraph.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Couple {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Couple")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Couple"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let mut schema = __schemars_support::tuple(vec![
                generator.subschema_for::<u32>(),
                generator.subschema_for::<Option<Rev>>(),
                generator.subschema_for::<Mode>(),
            ]);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

#[derive(Debug, Clone, PartialEq, Eq)]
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

    #[automatically_derived]
    impl ::schemars::JsonSchema for Meters {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Meters")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Meters"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            generator.subschema_for::<u64>()
        }
    }
};

/// A newtype struct that is not transparent, around a type with a schema of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named(pub Rev);

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Named {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            serializer.serialize_newtype_struct("Named", &self.0)
        }
    }

    const EXPECTING: &str = "tuple struct Named";
    const ELEMENTS: &str = "tuple struct Named with 1 element";

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Named;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_newtype_struct<__E>(
            self,
            deserializer: __E,
        ) -> ::core::result::Result<Named, __E::Error>
        where
            __E: ::serde::Deserializer<'de>,
        {
            ::serde::Deserialize::deserialize(deserializer).map(Named)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Named, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            Ok(Named(field0))
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Named {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_newtype_struct("Named", __Visitor)
        }
    }

    const DOC: &str =
        "A newtype struct that is not transparent, around a type with a schema of its own.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Named {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Named")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Named"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let mut schema = generator.subschema_for::<Rev>();
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span<T>(pub T, pub T);

const _: () = {
    #[automatically_derived]
    impl<T> ::serde::Serialize for Span<T>
    where
        T: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeTupleStruct as _;
            let mut state = serializer.serialize_tuple_struct("Span", 2)?;
            state.serialize_field(&self.0)?;
            state.serialize_field(&self.1)?;
            state.end()
        }
    }

    const EXPECTING: &str = "tuple struct Span";
    const ELEMENTS: &str = "tuple struct Span with 2 elements";

    struct __Visitor<T>(::core::marker::PhantomData<Span<T>>);

    #[automatically_derived]
    impl<'de, T> ::serde::de::Visitor<'de> for __Visitor<T>
    where
        T: ::serde::Deserialize<'de>,
    {
        type Value = Span<T>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Span<T>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            let field0 = __serde_support::element(&mut seq, 0, ELEMENTS)?;
            let field1 = __serde_support::element(&mut seq, 1, ELEMENTS)?;
            Ok(Span(field0, field1))
        }
    }

    #[automatically_derived]
    impl<'de, T> ::serde::Deserialize<'de> for Span<T>
    where
        T: ::serde::Deserialize<'de>,
    {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_tuple_struct("Span", 2, __Visitor(::core::marker::PhantomData))
        }
    }

    #[automatically_derived]
    impl<T> ::schemars::JsonSchema for Span<T>
    where
        T: ::schemars::JsonSchema,
    {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Span")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            let id = format!(concat!(module_path!(), "::Span<{}>"), T::schema_id());
            ::std::borrow::Cow::Owned(id)
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            __schemars_support::tuple(vec![
                generator.subschema_for::<T>(),
                generator.subschema_for::<T>(),
            ])
        }
    }
};

/// How a thing is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    ReadWrite,
    HTTPServer,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Mode {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            let (index, name) = match self {
                Mode::ReadOnly => (0, "read_only"),
                Mode::ReadWrite => (1, "read_write"),
                Mode::HTTPServer => (2, "h_t_t_p_server"),
            };
            serializer.serialize_unit_variant("Mode", index, name)
        }
    }

    const EXPECTING: &str = "enum Mode";
    const VARIANTS: &[&str] = &["read_only", "read_write", "h_t_t_p_server"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Mode;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Mode, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            variant.unit_variant()?;
            match index {
                0 => Ok(Mode::ReadOnly),
                1 => Ok(Mode::ReadWrite),
                2 => Ok(Mode::HTTPServer),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Mode {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("Mode", VARIANTS, __Visitor)
        }
    }

    const UNITS: &[&str] = &["read_only", "read_write", "h_t_t_p_server"];

    const DOC: &str = "How a thing is opened.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Mode {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Mode")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Mode"))
        }

        fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let mut schema = __schemars_support::strings(UNITS);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plain {
    A,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Plain {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            let (index, name) = match self {
                Plain::A => (0, "A"),
            };
            serializer.serialize_unit_variant("Plain", index, name)
        }
    }

    const EXPECTING: &str = "enum Plain";
    const VARIANTS: &[&str] = &["A"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Plain;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Plain, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            variant.unit_variant()?;
            match index {
                0 => Ok(Plain::A),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Plain {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("Plain", VARIANTS, __Visitor)
        }
    }

    const UNITS: &[&str] = &["A"];

    #[automatically_derived]
    impl ::schemars::JsonSchema for Plain {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Plain")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Plain"))
        }

        fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            __schemars_support::strings(UNITS)
        }
    }
};

/// Why something is off.
/// The second line follows the first without a blank between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reason {
    /// It is on: nothing below holds.
    On,
    /// Off: the first of several reasons, with a description that is long enough that it has to go on a second line of the constant.
    OffSourceBuild,
    /// Off: a reason
    /// on two lines.
    OffEnv,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Reason {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            let (index, name) = match self {
                Reason::On => (0, "on"),
                Reason::OffSourceBuild => (1, "off_source_build"),
                Reason::OffEnv => (2, "off_env"),
            };
            serializer.serialize_unit_variant("Reason", index, name)
        }
    }

    const EXPECTING: &str = "enum Reason";
    const VARIANTS: &[&str] = &["on", "off_source_build", "off_env"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Reason;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Reason, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            variant.unit_variant()?;
            match index {
                0 => Ok(Reason::On),
                1 => Ok(Reason::OffSourceBuild),
                2 => Ok(Reason::OffEnv),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Reason {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("Reason", VARIANTS, __Visitor)
        }
    }

    const DOC: &str =
        "Why something is off.\nThe second line follows the first without a blank between them.";
    const DOC_ON: &str = "It is on: nothing below holds.";
    const DOC_OFF_SOURCE_BUILD: &str = "Off: the first of several reasons, with a description that \
        is long enough that it has to go on a second line of the constant.";
    const DOC_OFF_ENV: &str = "Off: a reason\non two lines.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Reason {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Reason")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Reason"))
        }

        fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let variants = vec![
                __schemars_support::unit("on", DOC_ON),
                __schemars_support::unit("off_source_build", DOC_OFF_SOURCE_BUILD),
                __schemars_support::unit("off_env", DOC_OFF_ENV),
            ];
            let mut schema = __schemars_support::one_of(variants);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

/// Some variants say more than others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mixed {
    First,
    /// The second one is documented.
    SecondOne,
    Third,
    ///
    EmptyDoc,
    Fifth,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Mixed {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            let (index, name) = match self {
                Mixed::First => (0, "first"),
                Mixed::SecondOne => (1, "second-one"),
                Mixed::Third => (2, "third"),
                Mixed::EmptyDoc => (3, "empty-doc"),
                Mixed::Fifth => (4, "fifth"),
            };
            serializer.serialize_unit_variant("Mixed", index, name)
        }
    }

    const EXPECTING: &str = "enum Mixed";
    const VARIANTS: &[&str] = &["first", "second-one", "third", "empty-doc", "fifth"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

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
            variant.unit_variant()?;
            match index {
                0 => Ok(Mixed::First),
                1 => Ok(Mixed::SecondOne),
                2 => Ok(Mixed::Third),
                3 => Ok(Mixed::EmptyDoc),
                4 => Ok(Mixed::Fifth),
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

    const UNITS: &[&str] = &["first", "third", "fifth"];

    const DOC: &str = "Some variants say more than others.";
    const DOC_SECOND_ONE: &str = "The second one is documented.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Mixed {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Mixed")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Mixed"))
        }

        fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let variants = vec![
                __schemars_support::strings(UNITS),
                __schemars_support::unit("second-one", DOC_SECOND_ONE),
                __schemars_support::unit("empty-doc", ""),
            ];
            let mut schema = __schemars_support::one_of(variants);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

/// A range of lines, numbered from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LineRange {
    /// The first line: at least 1.
    pub first: u64,
    /// The last line.
    pub last: u64,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for LineRange {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("LineRange", 2)?;
            state.serialize_field("first", &self.first)?;
            state.serialize_field("last", &self.last)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct LineRange";
    const ELEMENTS: &str = "struct LineRange with 2 elements";
    const FIELDS: &[&str] = &["first", "last"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = LineRange;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<LineRange, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(LineRange {
                first: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                last: __serde_support::element(&mut seq, 1, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<LineRange, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "first", &mut map)?,
                    Some(1) => read(&mut slots.1, "last", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(LineRange {
                first: required(slots.0, "first")?,
                last: required(slots.1, "last")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for LineRange {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("LineRange", FIELDS, __Visitor)
        }
    }

    const DOC: &str = "A range of lines, numbered from 1.";
    const DOC_FIRST: &str = "The first line: at least 1.";
    const DOC_LAST: &str = "The last line.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for LineRange {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("LineRange")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::LineRange"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let mut field = generator.subschema_for::<u64>();
            __schemars_support::describe(&mut field, DOC_FIRST);
            __schemars_support::validate(&mut field, "number", "minimum", 1);
            __schemars_support::insert_plain::<u64>(&mut schema, "first", reading, field);
            let mut field = generator.subschema_for::<u64>();
            __schemars_support::describe(&mut field, DOC_LAST);
            __schemars_support::validate(&mut field, "number", "minimum", 1);
            __schemars_support::insert_plain::<u64>(&mut schema, "last", reading, field);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

/// The caller of a mutation.
///
/// The name always follows the grammar below.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Identity {
    /// The name, exactly as the schema's `pattern` and `maxLength` give it.
    agent: String,
    /// The run the agent acts in, when it has one.
    run_id: Option<String>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Identity {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 1;
            len += usize::from(!Option::is_none(&self.run_id));
            let mut state = serializer.serialize_struct("Identity", len)?;
            state.serialize_field("agent", &self.agent)?;
            state.field("run_id", &self.run_id, Option::is_none)?;
            state.end()
        }
    }

    const DOC: &str = "The caller of a mutation.\n\nThe name always follows the grammar below.";
    const DOC_AGENT: &str = "The name, exactly as the schema's `pattern` and `maxLength` give it.";
    const DOC_RUN_ID: &str = "The run the agent acts in, when it has one.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Identity {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Identity")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Identity"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let mut field = generator.subschema_for::<String>();
            __schemars_support::describe(&mut field, DOC_AGENT);
            __schemars_support::validate(&mut field, "string", "maxLength", MAX_NAME_LEN);
            __schemars_support::validate(&mut field, "array", "maxItems", MAX_NAME_LEN);
            __schemars_support::pattern(&mut field, &name_pattern());
            __schemars_support::insert_plain::<String>(&mut schema, "agent", reading, field);
            let mut field = generator.subschema_for::<Option<String>>();
            __schemars_support::describe(&mut field, DOC_RUN_ID);
            __schemars_support::insert_skipped::<Option<String>>(
                &mut schema,
                "run_id",
                reading,
                field,
            );
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

/// A request with every kind of field.
///
/// - a list item
///   with a continuation line that is indented
///
///     let code = "indented by four";
///
/// A line with trailing words and a very long unbroken token: https://example.invalid/a/path/that/goes/on/and/on/and/on/and/on/and/on/and/on/and/on/and/on.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Request {
    /// Where to start.
    pub rev: Rev,
    /// Where to stop; omitted when open.
    pub until_rev: Option<Rev>,
    /// The most entries to return: at least 1.
    pub limit: usize,
    /// How deep to go.
    pub depth: u32,
    /// At most a thousand.
    pub at_most: Option<u32>,
    /// Whether to go on.
    pub go_on: u128,
    /// The names.
    pub names: Vec<String>,
    /// The labels.
    pub labels: BTreeMap<String, String>,
    /// A cursor.
    pub cursor: Option<String>,
    /// The mode.
    pub mode: Mode,
    /// A mode that is skipped when absent.
    pub other_mode: Option<Mode>,
    /// A reference under a keyword's name.
    pub reference: String,
    /// A raw identifier.
    pub r#type: String,
    pub undocumented: Option<LineRange>,
    /// Lines, each a range.
    pub lines: Vec<LineRange>,
    /// A pattern on a string.
    pub name: String,
    /// A length on a list.
    pub pair: Vec<u8>,
    /// A skipped number that is not optional.
    pub flag: u128,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Request {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 11;
            len += usize::from(!Option::is_none(&self.until_rev));
            len += usize::from(!is_zero(&self.go_on));
            len += usize::from(!Vec::is_empty(&self.names));
            len += usize::from(!Option::is_none(&self.cursor));
            len += usize::from(!Option::is_none(&self.other_mode));
            len += usize::from(!Vec::is_empty(&self.lines));
            len += usize::from(!is_zero(&self.flag));
            let mut state = serializer.serialize_struct("Request", len)?;
            state.serialize_field("rev", &self.rev)?;
            state.field("untilRev", &self.until_rev, Option::is_none)?;
            state.serialize_field("limit", &self.limit)?;
            state.serialize_field("depth", &self.depth)?;
            state.serialize_field("atMost", &self.at_most)?;
            state.field("goOn", &self.go_on, is_zero)?;
            state.field("names", &self.names, Vec::is_empty)?;
            state.serialize_field("labels", &self.labels)?;
            state.field("cursor", &self.cursor, Option::is_none)?;
            state.serialize_field("mode", &self.mode)?;
            state.field("otherMode", &self.other_mode, Option::is_none)?;
            state.serialize_field("ref", &self.reference)?;
            state.serialize_field("type", &self.r#type)?;
            state.serialize_field("undocumented", &self.undocumented)?;
            state.field("lines", &self.lines, Vec::is_empty)?;
            state.serialize_field("name", &self.name)?;
            state.serialize_field("pair", &self.pair)?;
            state.field("flag", &self.flag, is_zero)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Request";
    const ELEMENTS: &str = "struct Request with 18 elements";
    const FIELDS: &[&str] = &[
        "rev",
        "untilRev",
        "limit",
        "depth",
        "atMost",
        "goOn",
        "names",
        "labels",
        "cursor",
        "mode",
        "otherMode",
        "ref",
        "type",
        "undocumented",
        "lines",
        "name",
        "pair",
        "flag",
    ];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Request;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Request, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Request {
                rev: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                until_rev: __serde_support::element(&mut seq, 1, ELEMENTS)?,
                limit: seq.next_element()?.unwrap_or_else(default_limit),
                depth: seq.next_element()?.unwrap_or_else(default_depth),
                at_most: __serde_support::element(&mut seq, 4, ELEMENTS)?,
                go_on: seq.next_element()?.unwrap_or_default(),
                names: seq.next_element()?.unwrap_or_default(),
                labels: seq.next_element()?.unwrap_or_default(),
                cursor: seq.next_element()?.unwrap_or_default(),
                mode: seq.next_element()?.unwrap_or_else(default_mode),
                other_mode: __serde_support::element(&mut seq, 10, ELEMENTS)?,
                reference: __serde_support::element(&mut seq, 11, ELEMENTS)?,
                r#type: __serde_support::element(&mut seq, 12, ELEMENTS)?,
                undocumented: __serde_support::element(&mut seq, 13, ELEMENTS)?,
                lines: seq.next_element()?.unwrap_or_default(),
                name: __serde_support::element(&mut seq, 15, ELEMENTS)?,
                pair: __serde_support::element(&mut seq, 16, ELEMENTS)?,
                flag: __serde_support::element(&mut seq, 17, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Request, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (
                None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                None, None, None, None,
            );
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "rev", &mut map)?,
                    Some(1) => read(&mut slots.1, "untilRev", &mut map)?,
                    Some(2) => read(&mut slots.2, "limit", &mut map)?,
                    Some(3) => read(&mut slots.3, "depth", &mut map)?,
                    Some(4) => read(&mut slots.4, "atMost", &mut map)?,
                    Some(5) => read(&mut slots.5, "goOn", &mut map)?,
                    Some(6) => read(&mut slots.6, "names", &mut map)?,
                    Some(7) => read(&mut slots.7, "labels", &mut map)?,
                    Some(8) => read(&mut slots.8, "cursor", &mut map)?,
                    Some(9) => read(&mut slots.9, "mode", &mut map)?,
                    Some(10) => read(&mut slots.10, "otherMode", &mut map)?,
                    Some(11) => read(&mut slots.11, "ref", &mut map)?,
                    Some(12) => read(&mut slots.12, "type", &mut map)?,
                    Some(13) => read(&mut slots.13, "undocumented", &mut map)?,
                    Some(14) => read(&mut slots.14, "lines", &mut map)?,
                    Some(15) => read(&mut slots.15, "name", &mut map)?,
                    Some(16) => read(&mut slots.16, "pair", &mut map)?,
                    Some(17) => read(&mut slots.17, "flag", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Request {
                rev: required(slots.0, "rev")?,
                until_rev: required(slots.1, "untilRev")?,
                limit: slots.2.unwrap_or_else(default_limit),
                depth: slots.3.unwrap_or_else(default_depth),
                at_most: required(slots.4, "atMost")?,
                go_on: slots.5.unwrap_or_default(),
                names: slots.6.unwrap_or_default(),
                labels: slots.7.unwrap_or_default(),
                cursor: slots.8.unwrap_or_default(),
                mode: slots.9.unwrap_or_else(default_mode),
                other_mode: required(slots.10, "otherMode")?,
                reference: required(slots.11, "ref")?,
                r#type: required(slots.12, "type")?,
                undocumented: required(slots.13, "undocumented")?,
                lines: slots.14.unwrap_or_default(),
                name: required(slots.15, "name")?,
                pair: required(slots.16, "pair")?,
                flag: required(slots.17, "flag")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Request {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Request", FIELDS, __Visitor)
        }
    }

    const DOC: &str = "A request with every kind of field.\n\
        \n\
        - a list item\
        \n  with a continuation line that is indented\n\
        \n    let code = \"indented by four\";\n\
        \n\
        A line with trailing words and a very long unbroken token: \
        https://example.invalid/a/path/that/goes/on/and/on/and/on/and/on/and/on/and/on/and/on/and/on.";
    const DOC_REV: &str = "Where to start.";
    const DOC_UNTIL_REV: &str = "Where to stop; omitted when open.";
    const DOC_LIMIT: &str = "The most entries to return: at least 1.";
    const DOC_DEPTH: &str = "How deep to go.";
    const DOC_AT_MOST: &str = "At most a thousand.";
    const DOC_GO_ON: &str = "Whether to go on.";
    const DOC_NAMES: &str = "The names.";
    const DOC_LABELS: &str = "The labels.";
    const DOC_CURSOR: &str = "A cursor.";
    const DOC_MODE: &str = "The mode.";
    const DOC_OTHER_MODE: &str = "A mode that is skipped when absent.";
    const DOC_REFERENCE: &str = "A reference under a keyword's name.";
    const DOC_TYPE: &str = "A raw identifier.";
    const DOC_LINES: &str = "Lines, each a range.";
    const DOC_NAME: &str = "A pattern on a string.";
    const DOC_PAIR: &str = "A length on a list.";
    const DOC_FLAG: &str = "A skipped number that is not optional.";

    fn properties1(generator: &mut ::schemars::SchemaGenerator, schema: &mut ::schemars::Schema) {
        let reading = generator.contract().is_deserialize();
        let mut field = generator.subschema_for::<Rev>();
        __schemars_support::describe(&mut field, DOC_REV);
        __schemars_support::insert_plain::<Rev>(schema, "rev", reading, field);
        let mut field = generator.subschema_for::<Option<Rev>>();
        __schemars_support::describe(&mut field, DOC_UNTIL_REV);
        __schemars_support::insert_skipped::<Option<Rev>>(schema, "untilRev", reading, field);
        let mut field = generator.subschema_for::<usize>();
        __schemars_support::describe(&mut field, DOC_LIMIT);
        __schemars_support::validate(&mut field, "number", "minimum", 1);
        __schemars_support::default(&mut field, default_limit());
        __schemars_support::insert(schema, "limit", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_DEPTH);
        __schemars_support::validate(&mut field, "number", "minimum", 1);
        __schemars_support::validate(&mut field, "number", "maximum", MAX_ATTEMPTS);
        __schemars_support::default(&mut field, default_depth());
        __schemars_support::insert(schema, "depth", reading, field);
        let mut field = generator.subschema_for::<Option<u32>>();
        __schemars_support::describe(&mut field, DOC_AT_MOST);
        __schemars_support::validate(&mut field, "number", "maximum", 1000);
        __schemars_support::insert_plain::<Option<u32>>(schema, "atMost", reading, field);
        let mut field = generator.subschema_for::<u128>();
        __schemars_support::describe(&mut field, DOC_GO_ON);
        let value = <u128>::default();
        if !is_zero(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "goOn", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_NAMES);
        let value = <Vec<String>>::default();
        if !Vec::is_empty(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "names", true, field);
        let mut field = generator.subschema_for::<BTreeMap<String, String>>();
        __schemars_support::describe(&mut field, DOC_LABELS);
        __schemars_support::default(&mut field, <BTreeMap<String, String>>::default());
        __schemars_support::insert(schema, "labels", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_CURSOR);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "cursor", true, field);
        let mut field = generator.subschema_for::<Mode>();
        __schemars_support::describe(&mut field, DOC_MODE);
        __schemars_support::default(&mut field, default_mode());
        __schemars_support::insert(schema, "mode", reading, field);
        let mut field = generator.subschema_for::<Option<Mode>>();
        __schemars_support::describe(&mut field, DOC_OTHER_MODE);
        __schemars_support::insert_skipped::<Option<Mode>>(schema, "otherMode", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_REFERENCE);
        __schemars_support::insert_plain::<String>(schema, "ref", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_TYPE);
        __schemars_support::insert_plain::<String>(schema, "type", reading, field);
        let field = generator.subschema_for::<Option<LineRange>>();
        __schemars_support::insert_plain::<Option<LineRange>>(
            schema,
            "undocumented",
            reading,
            field,
        );
        let mut field = generator.subschema_for::<Vec<LineRange>>();
        __schemars_support::describe(&mut field, DOC_LINES);
        let value = <Vec<LineRange>>::default();
        if !Vec::is_empty(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "lines", true, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_NAME);
        __schemars_support::validate(&mut field, "string", "minLength", 1);
        __schemars_support::validate(&mut field, "string", "maxLength", MAX_NAME_LEN);
        __schemars_support::validate(&mut field, "array", "minItems", 1);
        __schemars_support::validate(&mut field, "array", "maxItems", MAX_NAME_LEN);
        __schemars_support::pattern(&mut field, &name_pattern());
        __schemars_support::insert_plain::<String>(schema, "name", reading, field);
        let mut field = generator.subschema_for::<Vec<u8>>();
        __schemars_support::describe(&mut field, DOC_PAIR);
        __schemars_support::validate(&mut field, "string", "minLength", 2);
        __schemars_support::validate(&mut field, "string", "maxLength", 2);
        __schemars_support::validate(&mut field, "array", "minItems", 2);
        __schemars_support::validate(&mut field, "array", "maxItems", 2);
        __schemars_support::insert_plain::<Vec<u8>>(schema, "pair", reading, field);
    }

    fn properties2(generator: &mut ::schemars::SchemaGenerator, schema: &mut ::schemars::Schema) {
        let reading = generator.contract().is_deserialize();
        let mut field = generator.subschema_for::<u128>();
        __schemars_support::describe(&mut field, DOC_FLAG);
        __schemars_support::insert_skipped::<u128>(schema, "flag", reading, field);
    }

    #[automatically_derived]
    impl ::schemars::JsonSchema for Request {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Request")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Request"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let mut schema = __schemars_support::object();
            properties1(generator, &mut schema);
            properties2(generator, &mut schema);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

/// A failed operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Failure {
    /// The code.
    pub code: String,
    /// Machine-readable context.
    pub details: Map<String, Value>,
    /// The next command to run, else null.
    pub hint: Option<String>,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Failure {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Failure", 3)?;
            state.serialize_field("code", &self.code)?;
            state.serialize_field("details", &self.details)?;
            state.serialize_field("hint", &self.hint)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Failure";
    const ELEMENTS: &str = "struct Failure with 3 elements";
    const FIELDS: &[&str] = &["code", "details", "hint"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __DeserializeWith1;

    #[automatically_derived]
    impl<'de> ::serde::de::DeserializeSeed<'de> for __DeserializeWith1 {
        type Value = Map<String, Value>;

        fn deserialize<__D>(
            self,
            deserializer: __D,
        ) -> ::core::result::Result<Map<String, Value>, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            null_as_empty(deserializer)
        }
    }

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Failure;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Failure, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Failure {
                code: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                details: seq
                    .next_element_seed(__DeserializeWith1)?
                    .unwrap_or_default(),
                hint: __serde_support::element(&mut seq, 2, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Failure, __A::Error>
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
            Ok(Failure {
                code: required(slots.0, "code")?,
                details: slots.1.unwrap_or_default(),
                hint: required(slots.2, "hint")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Failure {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Failure", FIELDS, __Visitor)
        }
    }

    const DOC: &str = "A failed operation.";
    const DOC_CODE: &str = "The code.";
    const DOC_DETAILS: &str = "Machine-readable context.";
    const DOC_HINT: &str = "The next command to run, else null.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Failure {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Failure")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Failure"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let mut field = generator.subschema_for::<String>();
            __schemars_support::describe(&mut field, DOC_CODE);
            __schemars_support::insert_plain::<String>(&mut schema, "code", reading, field);
            let mut field = generator.subschema_for::<Map<String, Value>>();
            __schemars_support::describe(&mut field, DOC_DETAILS);
            __schemars_support::default(&mut field, <Map<String, Value>>::default());
            __schemars_support::insert(&mut schema, "details", reading, field);
            let mut field = generator.subschema_for::<Option<String>>();
            __schemars_support::describe(&mut field, DOC_HINT);
            __schemars_support::insert_plain::<Option<String>>(&mut schema, "hint", reading, field);
            __schemars_support::describe(&mut schema, DOC);
            ::schemars::transform::Transform::transform(&mut require_details, &mut schema);
            schema
        }
    }
};

/// One command's output.
///
/// Exactly one of `result` and `error` is present.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Envelope<T> {
    /// Whether the operation succeeded.
    pub ok: bool,
    /// The response.
    pub result: Option<T>,
    /// The failure.
    pub error: Option<Failure>,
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

    const DOC: &str = "One command's output.\n\nExactly one of `result` and `error` is present.";
    const DOC_OK: &str = "Whether the operation succeeded.";
    const DOC_RESULT: &str = "The response.";
    const DOC_ERROR: &str = "The failure.";

    #[automatically_derived]
    impl<T> ::schemars::JsonSchema for Envelope<T>
    where
        T: ::schemars::JsonSchema,
    {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Envelope")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            let id = format!(concat!(module_path!(), "::Envelope<{}>"), T::schema_id());
            ::std::borrow::Cow::Owned(id)
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let mut field = generator.subschema_for::<bool>();
            __schemars_support::describe(&mut field, DOC_OK);
            __schemars_support::insert_plain::<bool>(&mut schema, "ok", reading, field);
            let mut field = generator.subschema_for::<Option<T>>();
            __schemars_support::describe(&mut field, DOC_RESULT);
            __schemars_support::insert_skipped::<Option<T>>(&mut schema, "result", reading, field);
            let mut field = generator.subschema_for::<Option<Failure>>();
            __schemars_support::describe(&mut field, DOC_ERROR);
            __schemars_support::insert_skipped::<Option<Failure>>(
                &mut schema,
                "error",
                reading,
                field,
            );
            __schemars_support::describe(&mut schema, DOC);
            ::schemars::transform::Transform::transform(&mut mark, &mut schema);
            ::schemars::transform::Transform::transform(&mut require_details, &mut schema);
            schema
        }
    }
};

/// A request on the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct WireRequest<T> {
    /// The protocol version.
    pub v: u32,
    /// The arguments.
    pub args: T,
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
            let mut state = serializer.serialize_struct("WireRequest", 2)?;
            state.serialize_field("v", &self.v)?;
            state.serialize_field("args", &self.args)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct WireRequest";
    const ELEMENTS: &str = "struct WireRequest with 2 elements";
    const FIELDS: &[&str] = &["v", "args"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor<T>(::core::marker::PhantomData<WireRequest<T>>);

    #[automatically_derived]
    impl<'de, T> ::serde::de::Visitor<'de> for __Visitor<T>
    where
        T: ::serde::Deserialize<'de>,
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
                v: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                args: __serde_support::element(&mut seq, 1, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<WireRequest<T>, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "v", &mut map)?,
                    Some(1) => read(&mut slots.1, "args", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(WireRequest {
                v: required(slots.0, "v")?,
                args: required(slots.1, "args")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de, T> ::serde::Deserialize<'de> for WireRequest<T>
    where
        T: ::serde::Deserialize<'de>,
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

    const DOC: &str = "A request on the wire.";
    const DOC_V: &str = "The protocol version.";
    const DOC_ARGS: &str = "The arguments.";

    #[automatically_derived]
    impl<T> ::schemars::JsonSchema for WireRequest<T>
    where
        T: ::schemars::JsonSchema,
    {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("WireRequest")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            let id = format!(concat!(module_path!(), "::WireRequest<{}>"), T::schema_id());
            ::std::borrow::Cow::Owned(id)
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let mut field = generator.subschema_for::<u32>();
            __schemars_support::describe(&mut field, DOC_V);
            __schemars_support::insert_plain::<u32>(&mut schema, "v", reading, field);
            let mut field = generator.subschema_for::<T>();
            __schemars_support::describe(&mut field, DOC_ARGS);
            __schemars_support::insert_plain::<T>(&mut schema, "args", reading, field);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

#[derive(Debug, Clone, PartialEq)]
pub struct Pair<B, A> {
    pub left: A,
    pub right: Vec<B>,
}

const _: () = {
    #[automatically_derived]
    impl<B, A> ::serde::Serialize for Pair<B, A>
    where
        B: ::serde::Serialize,
        A: ::serde::Serialize,
    {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Pair", 2)?;
            state.serialize_field("left", &self.left)?;
            state.serialize_field("right", &self.right)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Pair";
    const ELEMENTS: &str = "struct Pair with 2 elements";
    const FIELDS: &[&str] = &["left", "right"];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor<B, A>(::core::marker::PhantomData<Pair<B, A>>);

    #[automatically_derived]
    impl<'de, B, A> ::serde::de::Visitor<'de> for __Visitor<B, A>
    where
        B: ::serde::Deserialize<'de>,
        A: ::serde::Deserialize<'de>,
    {
        type Value = Pair<B, A>;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Pair<B, A>, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Pair {
                left: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                right: __serde_support::element(&mut seq, 1, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Pair<B, A>, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None);
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "left", &mut map)?,
                    Some(1) => read(&mut slots.1, "right", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Pair {
                left: required(slots.0, "left")?,
                right: required(slots.1, "right")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de, B, A> ::serde::Deserialize<'de> for Pair<B, A>
    where
        B: ::serde::Deserialize<'de>,
        A: ::serde::Deserialize<'de>,
    {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Pair", FIELDS, __Visitor(::core::marker::PhantomData))
        }
    }

    #[automatically_derived]
    impl<B, A> ::schemars::JsonSchema for Pair<B, A>
    where
        B: ::schemars::JsonSchema,
        A: ::schemars::JsonSchema,
    {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Pair")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            let id = format!(
                concat!(module_path!(), "::Pair<{}{}>"),
                A::schema_id(),
                B::schema_id(),
            );
            ::std::borrow::Cow::Owned(id)
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let field = generator.subschema_for::<A>();
            __schemars_support::insert_plain::<A>(&mut schema, "left", reading, field);
            let field = generator.subschema_for::<Vec<B>>();
            __schemars_support::insert_plain::<Vec<B>>(&mut schema, "right", reading, field);
            schema
        }
    }
};

#[derive(Debug, Clone, PartialEq, Eq)]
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

    #[automatically_derived]
    impl ::schemars::JsonSchema for Empty {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Empty")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Empty"))
        }

        fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            __schemars_support::object()
        }
    }
};

/// What a step does.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Step {
    Skip,
    /// Stop here.
    Stop,
    Wait,
    /// Read a range of lines.
    Read(LineRange),
    Open(Mode),
    /// Write a file.
    Write {
        /// The path.
        path: String,
        mode: Option<Mode>,
        /// The lines to write.
        lines: Vec<LineRange>,
    },
    Nothing {},
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Step {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStructVariant as _;
            match self {
                Step::Skip => serializer.serialize_unit_variant("Step", 0, "skip"),
                Step::Stop => serializer.serialize_unit_variant("Step", 1, "stop"),
                Step::Wait => serializer.serialize_unit_variant("Step", 2, "wait"),
                Step::Read(value) => serializer.serialize_newtype_variant("Step", 3, "read", value),
                Step::Open(value) => serializer.serialize_newtype_variant("Step", 4, "open", value),
                Step::Write { path, mode, lines } => {
                    let mut state = serializer.serialize_struct_variant("Step", 5, "write", 3)?;
                    state.serialize_field("path", path)?;
                    state.serialize_field("mode", mode)?;
                    state.serialize_field("lines", lines)?;
                    state.end()
                }
                Step::Nothing {} => {
                    let state = serializer.serialize_struct_variant("Step", 6, "nothing", 0)?;
                    state.end()
                }
            }
        }
    }

    const EXPECTING: &str = "enum Step";
    const VARIANTS: &[&str] = &["skip", "stop", "wait", "read", "open", "write", "nothing"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    const EXPECTING5: &str = "struct variant Step::Write";
    const ELEMENTS5: &str = "struct variant Step::Write with 3 elements";
    const FIELDS5: &[&str] = &["path", "mode", "lines"];
    const FIELD5: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS5, false);

    struct __Visitor5;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor5 {
        type Value = Step;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING5)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Step, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Step::Write {
                path: __serde_support::element(&mut seq, 0, ELEMENTS5)?,
                mode: __serde_support::element(&mut seq, 1, ELEMENTS5)?,
                lines: __serde_support::element(&mut seq, 2, ELEMENTS5)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Step, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None, None, None);
            while let Some(key) = map.next_key_seed(FIELD5)? {
                match key {
                    Some(0) => read(&mut slots.0, "path", &mut map)?,
                    Some(1) => read(&mut slots.1, "mode", &mut map)?,
                    Some(2) => read(&mut slots.2, "lines", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Step::Write {
                path: required(slots.0, "path")?,
                mode: required(slots.1, "mode")?,
                lines: required(slots.2, "lines")?,
            })
        }
    }

    const EXPECTING6: &str = "struct variant Step::Nothing";
    const FIELDS6: &[&str] = &[];
    const FIELD6: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS6, false);

    struct __Visitor6;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor6 {
        type Value = Step;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING6)
        }

        fn visit_seq<__A>(self, _: __A) -> ::core::result::Result<Step, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Step::Nothing {})
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Step, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            while map.next_key_seed(FIELD6)?.is_some() {
                map.next_value::<::serde::de::IgnoredAny>()?;
            }
            Ok(Step::Nothing {})
        }
    }

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Step;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<Step, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            match index {
                0 => {
                    variant.unit_variant()?;
                    Ok(Step::Skip)
                }
                1 => {
                    variant.unit_variant()?;
                    Ok(Step::Stop)
                }
                2 => {
                    variant.unit_variant()?;
                    Ok(Step::Wait)
                }
                3 => variant.newtype_variant().map(Step::Read),
                4 => variant.newtype_variant().map(Step::Open),
                5 => variant.struct_variant(FIELDS5, __Visitor5),
                6 => variant.struct_variant(FIELDS6, __Visitor6),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Step {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("Step", VARIANTS, __Visitor)
        }
    }

    const UNITS: &[&str] = &["skip", "wait"];

    const DOC: &str = "What a step does.";
    const DOC_STOP: &str = "Stop here.";
    const DOC_READ: &str = "Read a range of lines.";
    const DOC_WRITE: &str = "Write a file.";
    const DOC_WRITE_PATH: &str = "The path.";
    const DOC_WRITE_LINES: &str = "The lines to write.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Step {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Step")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Step"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut read_schema =
                __schemars_support::tagged("read", generator.subschema_for::<LineRange>());
            __schemars_support::describe(&mut read_schema, DOC_READ);
            let open_schema = __schemars_support::tagged("open", generator.subschema_for::<Mode>());
            let mut fields = __schemars_support::object();
            let mut field = generator.subschema_for::<String>();
            __schemars_support::describe(&mut field, DOC_WRITE_PATH);
            __schemars_support::insert_plain::<String>(&mut fields, "path", reading, field);
            let field = generator.subschema_for::<Option<Mode>>();
            __schemars_support::insert_plain::<Option<Mode>>(&mut fields, "mode", reading, field);
            let mut field = generator.subschema_for::<Vec<LineRange>>();
            __schemars_support::describe(&mut field, DOC_WRITE_LINES);
            __schemars_support::insert_plain::<Vec<LineRange>>(
                &mut fields,
                "lines",
                reading,
                field,
            );
            let mut write_schema = __schemars_support::tagged("write", fields);
            __schemars_support::describe(&mut write_schema, DOC_WRITE);
            let fields = __schemars_support::object();
            let nothing_schema = __schemars_support::tagged("nothing", fields);
            let variants = vec![
                __schemars_support::strings(UNITS),
                __schemars_support::unit("stop", DOC_STOP),
                read_schema,
                open_schema,
                write_schema,
                nothing_schema,
            ];
            let mut schema = __schemars_support::one_of(variants);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

#[derive(Debug, Clone, PartialEq)]
pub enum OnlyData {
    One(LineRange),
    Two { a: u8 },
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for OnlyData {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStructVariant as _;
            match self {
                OnlyData::One(value) => {
                    serializer.serialize_newtype_variant("OnlyData", 0, "One", value)
                }
                OnlyData::Two { a } => {
                    let mut state = serializer.serialize_struct_variant("OnlyData", 1, "Two", 1)?;
                    state.serialize_field("a", a)?;
                    state.end()
                }
            }
        }
    }

    const EXPECTING: &str = "enum OnlyData";
    const VARIANTS: &[&str] = &["One", "Two"];
    const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

    const EXPECTING1: &str = "struct variant OnlyData::Two";
    const ELEMENTS1: &str = "struct variant OnlyData::Two with 1 element";
    const FIELDS1: &[&str] = &["a"];
    const FIELD1: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS1, false);

    struct __Visitor1;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor1 {
        type Value = OnlyData;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING1)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<OnlyData, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(OnlyData::Two {
                a: __serde_support::element(&mut seq, 0, ELEMENTS1)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<OnlyData, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (None,);
            while let Some(key) = map.next_key_seed(FIELD1)? {
                match key {
                    Some(0) => read(&mut slots.0, "a", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(OnlyData::Two {
                a: required(slots.0, "a")?,
            })
        }
    }

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = OnlyData;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<OnlyData, __A::Error>
        where
            __A: ::serde::de::EnumAccess<'de>,
        {
            use ::serde::de::VariantAccess as _;
            let (index, variant) = data.variant_seed(VARIANT)?;
            match index {
                0 => variant.newtype_variant().map(OnlyData::One),
                1 => variant.struct_variant(FIELDS1, __Visitor1),
                _ => unreachable!("the seed reads no other variant"),
            }
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for OnlyData {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_enum("OnlyData", VARIANTS, __Visitor)
        }
    }

    #[automatically_derived]
    impl ::schemars::JsonSchema for OnlyData {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("OnlyData")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::OnlyData"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let one_schema =
                __schemars_support::tagged("One", generator.subschema_for::<LineRange>());
            let mut fields = __schemars_support::object();
            let field = generator.subschema_for::<u8>();
            __schemars_support::insert_plain::<u8>(&mut fields, "a", reading, field);
            let two_schema = __schemars_support::tagged("Two", fields);
            let variants = vec![one_schema, two_schema];
            __schemars_support::one_of(variants)
        }
    }
};

/// Nests the others, so that their definitions are referred to.
#[derive(Debug, Clone, PartialEq)]
pub struct Nest {
    pub request: Request,
    pub steps: Vec<Step>,
    pub by_name: BTreeMap<String, Reason>,
    pub envelope: Envelope<Request>,
    pub other: Option<Envelope<Vec<Mixed>>>,
    pub wire: WireRequest<LineRange>,
    pub pair: Pair<Bare, Rev>,
    pub code: Code,
    pub boxed: Box<Option<Wide>>,
    pub plain: Plain,
    pub only: OnlyData,
    pub empty: Empty,
    pub failure: Failure,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Nest {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use ::serde::ser::SerializeStruct as _;
            let mut state = serializer.serialize_struct("Nest", 13)?;
            state.serialize_field("request", &self.request)?;
            state.serialize_field("steps", &self.steps)?;
            state.serialize_field("by_name", &self.by_name)?;
            state.serialize_field("envelope", &self.envelope)?;
            state.serialize_field("other", &self.other)?;
            state.serialize_field("wire", &self.wire)?;
            state.serialize_field("pair", &self.pair)?;
            state.serialize_field("code", &self.code)?;
            state.serialize_field("boxed", &self.boxed)?;
            state.serialize_field("plain", &self.plain)?;
            state.serialize_field("only", &self.only)?;
            state.serialize_field("empty", &self.empty)?;
            state.serialize_field("failure", &self.failure)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Nest";
    const ELEMENTS: &str = "struct Nest with 13 elements";
    const FIELDS: &[&str] = &[
        "request", "steps", "by_name", "envelope", "other", "wire", "pair", "code", "boxed",
        "plain", "only", "empty", "failure",
    ];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Nest;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Nest, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Nest {
                request: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                steps: __serde_support::element(&mut seq, 1, ELEMENTS)?,
                by_name: __serde_support::element(&mut seq, 2, ELEMENTS)?,
                envelope: __serde_support::element(&mut seq, 3, ELEMENTS)?,
                other: __serde_support::element(&mut seq, 4, ELEMENTS)?,
                wire: __serde_support::element(&mut seq, 5, ELEMENTS)?,
                pair: __serde_support::element(&mut seq, 6, ELEMENTS)?,
                code: __serde_support::element(&mut seq, 7, ELEMENTS)?,
                boxed: __serde_support::element(&mut seq, 8, ELEMENTS)?,
                plain: __serde_support::element(&mut seq, 9, ELEMENTS)?,
                only: __serde_support::element(&mut seq, 10, ELEMENTS)?,
                empty: __serde_support::element(&mut seq, 11, ELEMENTS)?,
                failure: __serde_support::element(&mut seq, 12, ELEMENTS)?,
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Nest, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (
                None, None, None, None, None, None, None, None, None, None, None, None, None,
            );
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "request", &mut map)?,
                    Some(1) => read(&mut slots.1, "steps", &mut map)?,
                    Some(2) => read(&mut slots.2, "by_name", &mut map)?,
                    Some(3) => read(&mut slots.3, "envelope", &mut map)?,
                    Some(4) => read(&mut slots.4, "other", &mut map)?,
                    Some(5) => read(&mut slots.5, "wire", &mut map)?,
                    Some(6) => read(&mut slots.6, "pair", &mut map)?,
                    Some(7) => read(&mut slots.7, "code", &mut map)?,
                    Some(8) => read(&mut slots.8, "boxed", &mut map)?,
                    Some(9) => read(&mut slots.9, "plain", &mut map)?,
                    Some(10) => read(&mut slots.10, "only", &mut map)?,
                    Some(11) => read(&mut slots.11, "empty", &mut map)?,
                    Some(12) => read(&mut slots.12, "failure", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Nest {
                request: required(slots.0, "request")?,
                steps: required(slots.1, "steps")?,
                by_name: required(slots.2, "by_name")?,
                envelope: required(slots.3, "envelope")?,
                other: required(slots.4, "other")?,
                wire: required(slots.5, "wire")?,
                pair: required(slots.6, "pair")?,
                code: required(slots.7, "code")?,
                boxed: required(slots.8, "boxed")?,
                plain: required(slots.9, "plain")?,
                only: required(slots.10, "only")?,
                empty: required(slots.11, "empty")?,
                failure: required(slots.12, "failure")?,
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Nest {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Nest", FIELDS, __Visitor)
        }
    }

    const DOC: &str = "Nests the others, so that their definitions are referred to.";

    #[automatically_derived]
    impl ::schemars::JsonSchema for Nest {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Nest")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Nest"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let reading = generator.contract().is_deserialize();
            let mut schema = __schemars_support::object();
            let field = generator.subschema_for::<Request>();
            __schemars_support::insert_plain::<Request>(&mut schema, "request", reading, field);
            let field = generator.subschema_for::<Vec<Step>>();
            __schemars_support::insert_plain::<Vec<Step>>(&mut schema, "steps", reading, field);
            let field = generator.subschema_for::<BTreeMap<String, Reason>>();
            __schemars_support::insert_plain::<BTreeMap<String, Reason>>(
                &mut schema,
                "by_name",
                reading,
                field,
            );
            let field = generator.subschema_for::<Envelope<Request>>();
            __schemars_support::insert_plain::<Envelope<Request>>(
                &mut schema,
                "envelope",
                reading,
                field,
            );
            let field = generator.subschema_for::<Option<Envelope<Vec<Mixed>>>>();
            __schemars_support::insert_plain::<Option<Envelope<Vec<Mixed>>>>(
                &mut schema,
                "other",
                reading,
                field,
            );
            let field = generator.subschema_for::<WireRequest<LineRange>>();
            __schemars_support::insert_plain::<WireRequest<LineRange>>(
                &mut schema,
                "wire",
                reading,
                field,
            );
            let field = generator.subschema_for::<Pair<Bare, Rev>>();
            __schemars_support::insert_plain::<Pair<Bare, Rev>>(
                &mut schema,
                "pair",
                reading,
                field,
            );
            let field = generator.subschema_for::<Code>();
            __schemars_support::insert_plain::<Code>(&mut schema, "code", reading, field);
            let field = generator.subschema_for::<Box<Option<Wide>>>();
            __schemars_support::insert_plain::<Box<Option<Wide>>>(
                &mut schema,
                "boxed",
                reading,
                field,
            );
            let field = generator.subschema_for::<Plain>();
            __schemars_support::insert_plain::<Plain>(&mut schema, "plain", reading, field);
            let field = generator.subschema_for::<OnlyData>();
            __schemars_support::insert_plain::<OnlyData>(&mut schema, "only", reading, field);
            let field = generator.subschema_for::<Empty>();
            __schemars_support::insert_plain::<Empty>(&mut schema, "empty", reading, field);
            let field = generator.subschema_for::<Failure>();
            __schemars_support::insert_plain::<Failure>(&mut schema, "failure", reading, field);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

/// A struct with more fields than one function may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wide {
    /// Field number 0 of a struct with more fields than one function holds.
    pub field_0: String,
    /// Field number 1 of a struct with more fields than one function holds.
    pub field_1: u32,
    /// Field number 2 of a struct with more fields than one function holds.
    pub field_2: Option<String>,
    /// Field number 3 of a struct with more fields than one function holds.
    pub field_3: Vec<String>,
    /// Field number 4 of a struct with more fields than one function holds.
    pub field_4: String,
    /// Field number 5 of a struct with more fields than one function holds.
    pub field_5: u32,
    /// Field number 6 of a struct with more fields than one function holds.
    pub field_6: Option<String>,
    /// Field number 7 of a struct with more fields than one function holds.
    pub field_7: Vec<String>,
    /// Field number 8 of a struct with more fields than one function holds.
    pub field_8: String,
    /// Field number 9 of a struct with more fields than one function holds.
    pub field_9: u32,
    /// Field number 10 of a struct with more fields than one function holds.
    pub field_10: Option<String>,
    /// Field number 11 of a struct with more fields than one function holds.
    pub field_11: Vec<String>,
    /// Field number 12 of a struct with more fields than one function holds.
    pub field_12: String,
    /// Field number 13 of a struct with more fields than one function holds.
    pub field_13: u32,
    /// Field number 14 of a struct with more fields than one function holds.
    pub field_14: Option<String>,
    /// Field number 15 of a struct with more fields than one function holds.
    pub field_15: Vec<String>,
    /// Field number 16 of a struct with more fields than one function holds.
    pub field_16: String,
    /// Field number 17 of a struct with more fields than one function holds.
    pub field_17: u32,
    /// Field number 18 of a struct with more fields than one function holds.
    pub field_18: Option<String>,
    /// Field number 19 of a struct with more fields than one function holds.
    pub field_19: Vec<String>,
    /// Field number 20 of a struct with more fields than one function holds.
    pub field_20: String,
    /// Field number 21 of a struct with more fields than one function holds.
    pub field_21: u32,
    /// Field number 22 of a struct with more fields than one function holds.
    pub field_22: Option<String>,
    /// Field number 23 of a struct with more fields than one function holds.
    pub field_23: Vec<String>,
    /// Field number 24 of a struct with more fields than one function holds.
    pub field_24: String,
    /// Field number 25 of a struct with more fields than one function holds.
    pub field_25: u32,
    /// Field number 26 of a struct with more fields than one function holds.
    pub field_26: Option<String>,
    /// Field number 27 of a struct with more fields than one function holds.
    pub field_27: Vec<String>,
    /// Field number 28 of a struct with more fields than one function holds.
    pub field_28: String,
    /// Field number 29 of a struct with more fields than one function holds.
    pub field_29: u32,
    /// Field number 30 of a struct with more fields than one function holds.
    pub field_30: Option<String>,
    /// Field number 31 of a struct with more fields than one function holds.
    pub field_31: Vec<String>,
    /// Field number 32 of a struct with more fields than one function holds.
    pub field_32: String,
    /// Field number 33 of a struct with more fields than one function holds.
    pub field_33: u32,
}

const _: () = {
    #[automatically_derived]
    impl ::serde::Serialize for Wide {
        fn serialize<__S>(&self, serializer: __S) -> ::core::result::Result<__S::Ok, __S::Error>
        where
            __S: ::serde::Serializer,
        {
            use __serde_support::SkipField as _;
            use ::serde::ser::SerializeStruct as _;
            let mut len = 18;
            len += usize::from(!Option::is_none(&self.field_2));
            len += usize::from(!Vec::is_empty(&self.field_3));
            len += usize::from(!Option::is_none(&self.field_6));
            len += usize::from(!Vec::is_empty(&self.field_7));
            len += usize::from(!Option::is_none(&self.field_10));
            len += usize::from(!Vec::is_empty(&self.field_11));
            len += usize::from(!Option::is_none(&self.field_14));
            len += usize::from(!Vec::is_empty(&self.field_15));
            len += usize::from(!Option::is_none(&self.field_18));
            len += usize::from(!Vec::is_empty(&self.field_19));
            len += usize::from(!Option::is_none(&self.field_22));
            len += usize::from(!Vec::is_empty(&self.field_23));
            len += usize::from(!Option::is_none(&self.field_26));
            len += usize::from(!Vec::is_empty(&self.field_27));
            len += usize::from(!Option::is_none(&self.field_30));
            len += usize::from(!Vec::is_empty(&self.field_31));
            let mut state = serializer.serialize_struct("Wide", len)?;
            state.serialize_field("field_0", &self.field_0)?;
            state.serialize_field("field_1", &self.field_1)?;
            state.field("field_2", &self.field_2, Option::is_none)?;
            state.field("field_3", &self.field_3, Vec::is_empty)?;
            state.serialize_field("field_4", &self.field_4)?;
            state.serialize_field("field_5", &self.field_5)?;
            state.field("field_6", &self.field_6, Option::is_none)?;
            state.field("field_7", &self.field_7, Vec::is_empty)?;
            state.serialize_field("field_8", &self.field_8)?;
            state.serialize_field("field_9", &self.field_9)?;
            state.field("field_10", &self.field_10, Option::is_none)?;
            state.field("field_11", &self.field_11, Vec::is_empty)?;
            state.serialize_field("field_12", &self.field_12)?;
            state.serialize_field("field_13", &self.field_13)?;
            state.field("field_14", &self.field_14, Option::is_none)?;
            state.field("field_15", &self.field_15, Vec::is_empty)?;
            state.serialize_field("field_16", &self.field_16)?;
            state.serialize_field("field_17", &self.field_17)?;
            state.field("field_18", &self.field_18, Option::is_none)?;
            state.field("field_19", &self.field_19, Vec::is_empty)?;
            state.serialize_field("field_20", &self.field_20)?;
            state.serialize_field("field_21", &self.field_21)?;
            state.field("field_22", &self.field_22, Option::is_none)?;
            state.field("field_23", &self.field_23, Vec::is_empty)?;
            state.serialize_field("field_24", &self.field_24)?;
            state.serialize_field("field_25", &self.field_25)?;
            state.field("field_26", &self.field_26, Option::is_none)?;
            state.field("field_27", &self.field_27, Vec::is_empty)?;
            state.serialize_field("field_28", &self.field_28)?;
            state.serialize_field("field_29", &self.field_29)?;
            state.field("field_30", &self.field_30, Option::is_none)?;
            state.field("field_31", &self.field_31, Vec::is_empty)?;
            state.serialize_field("field_32", &self.field_32)?;
            state.serialize_field("field_33", &self.field_33)?;
            state.end()
        }
    }

    const EXPECTING: &str = "struct Wide";
    const ELEMENTS: &str = "struct Wide with 34 elements";
    const FIELDS: &[&str] = &[
        "field_0", "field_1", "field_2", "field_3", "field_4", "field_5", "field_6", "field_7",
        "field_8", "field_9", "field_10", "field_11", "field_12", "field_13", "field_14",
        "field_15", "field_16", "field_17", "field_18", "field_19", "field_20", "field_21",
        "field_22", "field_23", "field_24", "field_25", "field_26", "field_27", "field_28",
        "field_29", "field_30", "field_31", "field_32", "field_33",
    ];
    const FIELD: __serde_support::FieldKey = __serde_support::FieldKey(FIELDS, false);

    struct __Visitor;

    #[automatically_derived]
    impl<'de> ::serde::de::Visitor<'de> for __Visitor {
        type Value = Wide;

        fn expecting(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
            formatter.write_str(EXPECTING)
        }

        fn visit_seq<__A>(self, mut seq: __A) -> ::core::result::Result<Wide, __A::Error>
        where
            __A: ::serde::de::SeqAccess<'de>,
        {
            Ok(Wide {
                field_0: __serde_support::element(&mut seq, 0, ELEMENTS)?,
                field_1: seq.next_element()?.unwrap_or_default(),
                field_2: seq.next_element()?.unwrap_or_default(),
                field_3: __serde_support::element(&mut seq, 3, ELEMENTS)?,
                field_4: __serde_support::element(&mut seq, 4, ELEMENTS)?,
                field_5: seq.next_element()?.unwrap_or_default(),
                field_6: seq.next_element()?.unwrap_or_default(),
                field_7: __serde_support::element(&mut seq, 7, ELEMENTS)?,
                field_8: __serde_support::element(&mut seq, 8, ELEMENTS)?,
                field_9: seq.next_element()?.unwrap_or_default(),
                field_10: seq.next_element()?.unwrap_or_default(),
                field_11: __serde_support::element(&mut seq, 11, ELEMENTS)?,
                field_12: __serde_support::element(&mut seq, 12, ELEMENTS)?,
                field_13: seq.next_element()?.unwrap_or_default(),
                field_14: seq.next_element()?.unwrap_or_default(),
                field_15: __serde_support::element(&mut seq, 15, ELEMENTS)?,
                field_16: __serde_support::element(&mut seq, 16, ELEMENTS)?,
                field_17: seq.next_element()?.unwrap_or_default(),
                field_18: seq.next_element()?.unwrap_or_default(),
                field_19: __serde_support::element(&mut seq, 19, ELEMENTS)?,
                field_20: __serde_support::element(&mut seq, 20, ELEMENTS)?,
                field_21: seq.next_element()?.unwrap_or_default(),
                field_22: seq.next_element()?.unwrap_or_default(),
                field_23: __serde_support::element(&mut seq, 23, ELEMENTS)?,
                field_24: __serde_support::element(&mut seq, 24, ELEMENTS)?,
                field_25: seq.next_element()?.unwrap_or_default(),
                field_26: seq.next_element()?.unwrap_or_default(),
                field_27: __serde_support::element(&mut seq, 27, ELEMENTS)?,
                field_28: __serde_support::element(&mut seq, 28, ELEMENTS)?,
                field_29: seq.next_element()?.unwrap_or_default(),
                field_30: seq.next_element()?.unwrap_or_default(),
                field_31: __serde_support::element(&mut seq, 31, ELEMENTS)?,
                field_32: __serde_support::element(&mut seq, 32, ELEMENTS)?,
                field_33: seq.next_element()?.unwrap_or_default(),
            })
        }

        fn visit_map<__A>(self, mut map: __A) -> ::core::result::Result<Wide, __A::Error>
        where
            __A: ::serde::de::MapAccess<'de>,
        {
            use __serde_support::{read, required};
            let mut slots = (
                None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                None, None, None, None, None, None,
            );
            while let Some(key) = map.next_key_seed(FIELD)? {
                match key {
                    Some(0) => read(&mut slots.0, "field_0", &mut map)?,
                    Some(1) => read(&mut slots.1, "field_1", &mut map)?,
                    Some(2) => read(&mut slots.2, "field_2", &mut map)?,
                    Some(3) => read(&mut slots.3, "field_3", &mut map)?,
                    Some(4) => read(&mut slots.4, "field_4", &mut map)?,
                    Some(5) => read(&mut slots.5, "field_5", &mut map)?,
                    Some(6) => read(&mut slots.6, "field_6", &mut map)?,
                    Some(7) => read(&mut slots.7, "field_7", &mut map)?,
                    Some(8) => read(&mut slots.8, "field_8", &mut map)?,
                    Some(9) => read(&mut slots.9, "field_9", &mut map)?,
                    Some(10) => read(&mut slots.10, "field_10", &mut map)?,
                    Some(11) => read(&mut slots.11, "field_11", &mut map)?,
                    Some(12) => read(&mut slots.12, "field_12", &mut map)?,
                    Some(13) => read(&mut slots.13, "field_13", &mut map)?,
                    Some(14) => read(&mut slots.14, "field_14", &mut map)?,
                    Some(15) => read(&mut slots.15, "field_15", &mut map)?,
                    Some(16) => read(&mut slots.16, "field_16", &mut map)?,
                    Some(17) => read(&mut slots.17, "field_17", &mut map)?,
                    Some(18) => read(&mut slots.18, "field_18", &mut map)?,
                    Some(19) => read(&mut slots.19, "field_19", &mut map)?,
                    Some(20) => read(&mut slots.20, "field_20", &mut map)?,
                    Some(21) => read(&mut slots.21, "field_21", &mut map)?,
                    Some(22) => read(&mut slots.22, "field_22", &mut map)?,
                    Some(23) => read(&mut slots.23, "field_23", &mut map)?,
                    Some(24) => read(&mut slots.24, "field_24", &mut map)?,
                    Some(25) => read(&mut slots.25, "field_25", &mut map)?,
                    Some(26) => read(&mut slots.26, "field_26", &mut map)?,
                    Some(27) => read(&mut slots.27, "field_27", &mut map)?,
                    Some(28) => read(&mut slots.28, "field_28", &mut map)?,
                    Some(29) => read(&mut slots.29, "field_29", &mut map)?,
                    Some(30) => read(&mut slots.30, "field_30", &mut map)?,
                    Some(31) => read(&mut slots.31, "field_31", &mut map)?,
                    Some(32) => read(&mut slots.32, "field_32", &mut map)?,
                    Some(33) => read(&mut slots.33, "field_33", &mut map)?,
                    _ => {
                        map.next_value::<::serde::de::IgnoredAny>()?;
                    }
                }
            }
            Ok(Wide {
                field_0: required(slots.0, "field_0")?,
                field_1: slots.1.unwrap_or_default(),
                field_2: slots.2.unwrap_or_default(),
                field_3: required(slots.3, "field_3")?,
                field_4: required(slots.4, "field_4")?,
                field_5: slots.5.unwrap_or_default(),
                field_6: slots.6.unwrap_or_default(),
                field_7: required(slots.7, "field_7")?,
                field_8: required(slots.8, "field_8")?,
                field_9: slots.9.unwrap_or_default(),
                field_10: slots.10.unwrap_or_default(),
                field_11: required(slots.11, "field_11")?,
                field_12: required(slots.12, "field_12")?,
                field_13: slots.13.unwrap_or_default(),
                field_14: slots.14.unwrap_or_default(),
                field_15: required(slots.15, "field_15")?,
                field_16: required(slots.16, "field_16")?,
                field_17: slots.17.unwrap_or_default(),
                field_18: slots.18.unwrap_or_default(),
                field_19: required(slots.19, "field_19")?,
                field_20: required(slots.20, "field_20")?,
                field_21: slots.21.unwrap_or_default(),
                field_22: slots.22.unwrap_or_default(),
                field_23: required(slots.23, "field_23")?,
                field_24: required(slots.24, "field_24")?,
                field_25: slots.25.unwrap_or_default(),
                field_26: slots.26.unwrap_or_default(),
                field_27: required(slots.27, "field_27")?,
                field_28: required(slots.28, "field_28")?,
                field_29: slots.29.unwrap_or_default(),
                field_30: slots.30.unwrap_or_default(),
                field_31: required(slots.31, "field_31")?,
                field_32: required(slots.32, "field_32")?,
                field_33: slots.33.unwrap_or_default(),
            })
        }
    }

    #[automatically_derived]
    impl<'de> ::serde::Deserialize<'de> for Wide {
        fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
        where
            __D: ::serde::Deserializer<'de>,
        {
            deserializer.deserialize_struct("Wide", FIELDS, __Visitor)
        }
    }

    const DOC: &str = "A struct with more fields than one function may hold.";
    const DOC_FIELD_0: &str =
        "Field number 0 of a struct with more fields than one function holds.";
    const DOC_FIELD_1: &str =
        "Field number 1 of a struct with more fields than one function holds.";
    const DOC_FIELD_2: &str =
        "Field number 2 of a struct with more fields than one function holds.";
    const DOC_FIELD_3: &str =
        "Field number 3 of a struct with more fields than one function holds.";
    const DOC_FIELD_4: &str =
        "Field number 4 of a struct with more fields than one function holds.";
    const DOC_FIELD_5: &str =
        "Field number 5 of a struct with more fields than one function holds.";
    const DOC_FIELD_6: &str =
        "Field number 6 of a struct with more fields than one function holds.";
    const DOC_FIELD_7: &str =
        "Field number 7 of a struct with more fields than one function holds.";
    const DOC_FIELD_8: &str =
        "Field number 8 of a struct with more fields than one function holds.";
    const DOC_FIELD_9: &str =
        "Field number 9 of a struct with more fields than one function holds.";
    const DOC_FIELD_10: &str =
        "Field number 10 of a struct with more fields than one function holds.";
    const DOC_FIELD_11: &str =
        "Field number 11 of a struct with more fields than one function holds.";
    const DOC_FIELD_12: &str =
        "Field number 12 of a struct with more fields than one function holds.";
    const DOC_FIELD_13: &str =
        "Field number 13 of a struct with more fields than one function holds.";
    const DOC_FIELD_14: &str =
        "Field number 14 of a struct with more fields than one function holds.";
    const DOC_FIELD_15: &str =
        "Field number 15 of a struct with more fields than one function holds.";
    const DOC_FIELD_16: &str =
        "Field number 16 of a struct with more fields than one function holds.";
    const DOC_FIELD_17: &str =
        "Field number 17 of a struct with more fields than one function holds.";
    const DOC_FIELD_18: &str =
        "Field number 18 of a struct with more fields than one function holds.";
    const DOC_FIELD_19: &str =
        "Field number 19 of a struct with more fields than one function holds.";
    const DOC_FIELD_20: &str =
        "Field number 20 of a struct with more fields than one function holds.";
    const DOC_FIELD_21: &str =
        "Field number 21 of a struct with more fields than one function holds.";
    const DOC_FIELD_22: &str =
        "Field number 22 of a struct with more fields than one function holds.";
    const DOC_FIELD_23: &str =
        "Field number 23 of a struct with more fields than one function holds.";
    const DOC_FIELD_24: &str =
        "Field number 24 of a struct with more fields than one function holds.";
    const DOC_FIELD_25: &str =
        "Field number 25 of a struct with more fields than one function holds.";
    const DOC_FIELD_26: &str =
        "Field number 26 of a struct with more fields than one function holds.";
    const DOC_FIELD_27: &str =
        "Field number 27 of a struct with more fields than one function holds.";
    const DOC_FIELD_28: &str =
        "Field number 28 of a struct with more fields than one function holds.";
    const DOC_FIELD_29: &str =
        "Field number 29 of a struct with more fields than one function holds.";
    const DOC_FIELD_30: &str =
        "Field number 30 of a struct with more fields than one function holds.";
    const DOC_FIELD_31: &str =
        "Field number 31 of a struct with more fields than one function holds.";
    const DOC_FIELD_32: &str =
        "Field number 32 of a struct with more fields than one function holds.";
    const DOC_FIELD_33: &str =
        "Field number 33 of a struct with more fields than one function holds.";

    fn properties1(generator: &mut ::schemars::SchemaGenerator, schema: &mut ::schemars::Schema) {
        let reading = generator.contract().is_deserialize();
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_0);
        __schemars_support::insert_plain::<String>(schema, "field_0", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_1);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_1", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_2);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_2", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_3);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_3", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_4);
        __schemars_support::insert_plain::<String>(schema, "field_4", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_5);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_5", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_6);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_6", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_7);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_7", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_8);
        __schemars_support::insert_plain::<String>(schema, "field_8", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_9);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_9", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_10);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_10", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_11);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_11", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_12);
        __schemars_support::insert_plain::<String>(schema, "field_12", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_13);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_13", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_14);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_14", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_15);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_15", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_16);
        __schemars_support::insert_plain::<String>(schema, "field_16", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_17);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_17", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_18);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_18", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_19);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_19", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_20);
        __schemars_support::insert_plain::<String>(schema, "field_20", reading, field);
    }

    fn properties2(generator: &mut ::schemars::SchemaGenerator, schema: &mut ::schemars::Schema) {
        let reading = generator.contract().is_deserialize();
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_21);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_21", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_22);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_22", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_23);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_23", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_24);
        __schemars_support::insert_plain::<String>(schema, "field_24", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_25);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_25", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_26);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_26", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_27);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_27", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_28);
        __schemars_support::insert_plain::<String>(schema, "field_28", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_29);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_29", reading, field);
        let mut field = generator.subschema_for::<Option<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_30);
        let value = <Option<String>>::default();
        if !Option::is_none(&value) {
            __schemars_support::default(&mut field, value);
        }
        __schemars_support::insert(schema, "field_30", true, field);
        let mut field = generator.subschema_for::<Vec<String>>();
        __schemars_support::describe(&mut field, DOC_FIELD_31);
        __schemars_support::insert_skipped::<Vec<String>>(schema, "field_31", reading, field);
        let mut field = generator.subschema_for::<String>();
        __schemars_support::describe(&mut field, DOC_FIELD_32);
        __schemars_support::insert_plain::<String>(schema, "field_32", reading, field);
        let mut field = generator.subschema_for::<u32>();
        __schemars_support::describe(&mut field, DOC_FIELD_33);
        __schemars_support::default(&mut field, <u32>::default());
        __schemars_support::insert(schema, "field_33", reading, field);
    }

    #[automatically_derived]
    impl ::schemars::JsonSchema for Wide {
        fn schema_name() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed("Wide")
        }

        fn schema_id() -> ::std::borrow::Cow<'static, str> {
            ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Wide"))
        }

        fn json_schema(generator: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
            let mut schema = __schemars_support::object();
            properties1(generator, &mut schema);
            properties2(generator, &mut schema);
            __schemars_support::describe(&mut schema, DOC);
            schema
        }
    }
};

macro_rules! codes {
    ($($(#[$doc:meta])* $variant:ident => $code:literal, $exit:expr;)+) => {
        /// A stable code, with "quotes" and a \ backslash.
        ///
        /// Serialized as its string.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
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

            const DOC: &str =
                "A stable code, with \"quotes\" and a \\ backslash.\n\nSerialized as its string.";

            #[automatically_derived]
            impl ::schemars::JsonSchema for Code {
                fn schema_name() -> ::std::borrow::Cow<'static, str> {
                    ::std::borrow::Cow::Borrowed("Code")
                }

                fn schema_id() -> ::std::borrow::Cow<'static, str> {
                    ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::Code"))
                }

                fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
                    let mut schema =
                        __schemars_support::listed(&[$(($code, &[$(stringify!($doc)),*])),+]);
                    __schemars_support::describe(&mut schema, DOC);
                    schema
                }
            }
        };

        impl Code {
            /// The exit status of the code.
            #[must_use]
            pub fn exit(self) -> i32 {
                match self {
                    $(Code::$variant => $exit,)+
                }
            }
        }
    };
}

codes! {
    /// Something was not found.
    NotFound => "E_NOT_FOUND", 3;
    Undocumented => "E_UNDOCUMENTED", 4;
    /// A conflict, described
    /// on two lines with a "quote".
    ///
    /// And a second paragraph.
    Conflict => "E_CONFLICT", 5;
    Other => "E_OTHER", 6;
}

macro_rules! bare_codes {
    ($($variant:ident => $code:literal;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum BareCode {
            $($variant,)+
        }

        const _: () = {
            #[automatically_derived]
            impl ::serde::Serialize for BareCode {
                fn serialize<__S>(
                    &self,
                    serializer: __S,
                ) -> ::core::result::Result<__S::Ok, __S::Error>
                where
                    __S: ::serde::Serializer,
                {
                    match self {
                        $(BareCode::$variant => {
                            let index = BareCode::$variant as u32;
                            serializer.serialize_unit_variant("BareCode", index, $code)
                        })+
                    }
                }
            }

            const EXPECTING: &str = "enum BareCode";
            const VARIANTS: &[&str] = &[$($code),+];
            const VARIANT: __serde_support::VariantKey = __serde_support::VariantKey(VARIANTS);

            struct __Visitor;

            #[automatically_derived]
            impl<'de> ::serde::de::Visitor<'de> for __Visitor {
                type Value = BareCode;

                fn expecting(
                    &self,
                    formatter: &mut ::core::fmt::Formatter<'_>,
                ) -> ::core::fmt::Result {
                    formatter.write_str(EXPECTING)
                }

                fn visit_enum<__A>(self, data: __A) -> ::core::result::Result<BareCode, __A::Error>
                where
                    __A: ::serde::de::EnumAccess<'de>,
                {
                    use ::serde::de::VariantAccess as _;
                    let (index, variant) = data.variant_seed(VARIANT)?;
                    variant.unit_variant()?;
                    $(
                        if index == BareCode::$variant as usize {
                            return Ok(BareCode::$variant);
                        }
                    )+
                    unreachable!("the seed reads no other variant")
                }
            }

            #[automatically_derived]
            impl<'de> ::serde::Deserialize<'de> for BareCode {
                fn deserialize<__D>(deserializer: __D) -> ::core::result::Result<Self, __D::Error>
                where
                    __D: ::serde::Deserializer<'de>,
                {
                    deserializer.deserialize_enum("BareCode", VARIANTS, __Visitor)
                }
            }

            #[automatically_derived]
            impl ::schemars::JsonSchema for BareCode {
                fn schema_name() -> ::std::borrow::Cow<'static, str> {
                    ::std::borrow::Cow::Borrowed("BareCode")
                }

                fn schema_id() -> ::std::borrow::Cow<'static, str> {
                    ::std::borrow::Cow::Borrowed(concat!(module_path!(), "::BareCode"))
                }

                fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
                    __schemars_support::listed(&[$(($code, &[])),+])
                }
            }
        };
    };
}

bare_codes! {
    One => "one";
    Two => "two";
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
}

/// What the JsonSchema impls of this module share. Generated by swarmops-expand.
mod __schemars_support {
    // Parts of this module follow schemars' own helpers (MIT); see swarmops-expand's NOTICE.md.

    use ::schemars::{JsonSchema, Schema};
    use ::serde_json::{Map, Value};

    /// A schema for an object, to which the properties are then added.
    pub(super) fn object() -> Schema {
        let mut map = Map::new();
        map.insert("type".to_owned(), Value::from("object"));
        Schema::from(map)
    }

    /// Adds the property `key` to the object schema `schema`, and lists it as required unless it
    /// is `optional`.
    pub(super) fn insert(schema: &mut Schema, key: &str, optional: bool, property: Schema) {
        let object = schema.ensure_object();
        let properties = object
            .entry("properties")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(properties) = properties.as_object_mut() {
            properties.insert(key.to_owned(), Value::from(property));
        }
        if optional {
            return;
        }
        let required = object
            .entry("required")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(required) = required.as_array_mut() {
            required.push(Value::from(key));
        }
    }

    /// Whether `T` is an `Option`, or a wrapper that takes its schema from one. schemars gives
    /// those, and no other type of its own, an id that starts with `Option<`.
    fn is_option<T: JsonSchema>() -> bool {
        T::schema_id().starts_with("Option<")
    }

    /// Adds the property `key`, of type `T`, which has no default and is always written. It is
    /// required, except that a reader takes an absent `Option` as `None`; `reading` says that the
    /// schema is for input.
    pub(super) fn insert_plain<T: JsonSchema>(
        schema: &mut Schema,
        key: &str,
        reading: bool,
        property: Schema,
    ) {
        insert(schema, key, reading && is_option::<T>(), property);
    }

    /// Adds the property `key`, of type `T`, which has no default and is left out of the output
    /// for some values. It is required only of a reader, and not even there if it is an `Option`;
    /// `reading` says that the schema is for input.
    pub(super) fn insert_skipped<T: JsonSchema>(
        schema: &mut Schema,
        key: &str,
        reading: bool,
        property: Schema,
    ) {
        insert(schema, key, !reading || is_option::<T>(), property);
    }

    /// Sets the description of `schema`, unless the text is empty.
    pub(super) fn describe(schema: &mut Schema, description: &str) {
        if !description.is_empty() {
            schema.insert("description".to_owned(), Value::from(description));
        }
    }

    /// Sets the validation keyword `key` on `schema` if its type is `ty`; a keyword for numbers
    /// goes on integers too.
    pub(super) fn validate(schema: &mut Schema, ty: &str, key: &str, value: impl Into<Value>) {
        let has = |name: &str| match schema.get("type") {
            Some(Value::Array(types)) => types.iter().any(|one| one.as_str() == Some(name)),
            Some(Value::String(one)) => one == name,
            _ => false,
        };
        if has(ty) || (ty == "number" && has("integer")) {
            schema.insert(key.to_owned(), value.into());
        }
    }

    /// Sets the pattern that a string must match to the text `pattern` displays as.
    pub(super) fn pattern(schema: &mut Schema, pattern: &impl ::core::fmt::Display) {
        validate(schema, "string", "pattern", pattern.to_string());
    }

    /// Sets the default of `schema` to `value`, if that can be written as JSON.
    pub(super) fn default(schema: &mut Schema, value: impl ::serde::Serialize) {
        if let Ok(value) = ::serde_json::to_value(value) {
            schema.insert("default".to_owned(), value);
        }
    }

    /// A schema for a string that is one of `names`.
    pub(super) fn strings(names: &[&str]) -> Schema {
        let mut map = Map::new();
        map.insert("type".to_owned(), Value::from("string"));
        let names = names.iter().map(|name| Value::from(*name)).collect();
        map.insert("enum".to_owned(), Value::Array(names));
        Schema::from(map)
    }

    /// A schema for the string `name` and nothing else, described by `description` unless that
    /// is empty.
    pub(super) fn unit(name: &str, description: &str) -> Schema {
        let mut map = Map::new();
        map.insert("type".to_owned(), Value::from("string"));
        map.insert("const".to_owned(), Value::from(name));
        let mut schema = Schema::from(map);
        describe(&mut schema, description);
        schema
    }

    /// A schema for an object whose one property is `name`, with the schema `content`. The
    /// content is written out as schemars serializes a schema, which puts its keywords in
    /// schemars' order, as the derive's own template does.
    pub(super) fn tagged(name: &str, content: Schema) -> Schema {
        let content = ::serde_json::to_value(&content).unwrap_or_else(|_| Value::from(content));
        let mut properties = Map::new();
        properties.insert(name.to_owned(), content);
        let mut map = Map::new();
        map.insert("type".to_owned(), Value::from("object"));
        map.insert("properties".to_owned(), Value::Object(properties));
        map.insert("required".to_owned(), Value::Array(vec![Value::from(name)]));
        map.insert("additionalProperties".to_owned(), Value::Bool(false));
        Schema::from(map)
    }

    /// A schema for a value that matches exactly one of `variants`.
    pub(super) fn one_of(variants: Vec<Schema>) -> Schema {
        let variants = variants.into_iter().map(Value::from).collect();
        let mut map = Map::new();
        map.insert("oneOf".to_owned(), Value::Array(variants));
        Schema::from(map)
    }

    /// A schema for an enum of unit variants that a macro lists. Each row is a variant's name
    /// and its attributes as `stringify!` writes them; the attributes must be doc comments.
    /// The variants without one share a list of names, and each of the others stands alone with
    /// its description.
    ///
    /// # Panics
    ///
    /// Panics on an attribute that is not a `///` comment, and on a comment that opens with a
    /// `#` heading: schemars' derive reads those in ways this function does not follow.
    pub(super) fn listed(rows: &[(&str, &[&str])]) -> Schema {
        let mut plain = Vec::new();
        let mut documented = Vec::new();
        for (name, attributes) in rows {
            if attributes.is_empty() {
                plain.push(*name);
                continue;
            }
            let lines: Vec<&str> = attributes
                .iter()
                .map(|attribute| doc_line(attribute))
                .collect();
            let text = lines.join("\n");
            let text = text.trim_matches(|ch: char| ch.is_ascii_whitespace());
            assert!(
                !text.starts_with('#'),
                "swarmops-expand does not read a doc comment that opens with a heading: {text}"
            );
            documented.push(unit(name, text));
        }
        if documented.is_empty() {
            return strings(&plain);
        }
        if !plain.is_empty() {
            documented.insert(0, strings(&plain));
        }
        one_of(documented)
    }

    /// The text of the `///` comment that `stringify!` wrote as `attribute`, without the one
    /// space that follows the slashes.
    fn doc_line(attribute: &str) -> &str {
        let text = attribute
            .strip_prefix("doc")
            .and_then(|rest| rest.trim_start().strip_prefix('='))
            .and_then(|rest| rest.trim_start().strip_prefix('r'))
            .and_then(|rest| rest.trim_matches('#').strip_prefix('"'))
            .and_then(|rest| rest.strip_suffix('"'));
        let Some(text) = text else {
            panic!("swarmops-expand reads only `///` comments here, not #[{attribute}]");
        };
        text.strip_prefix(' ').unwrap_or(text)
    }

    /// A schema for an array of exactly the items `items` describe, in order.
    pub(super) fn tuple(items: Vec<Schema>) -> Schema {
        let len = items.len();
        let mut map = Map::new();
        map.insert("type".to_owned(), Value::from("array"));
        if len > 0 {
            let items = items.into_iter().map(Value::from).collect();
            map.insert("prefixItems".to_owned(), Value::Array(items));
            map.insert("minItems".to_owned(), Value::from(len));
        }
        map.insert("maxItems".to_owned(), Value::from(len));
        Schema::from(map)
    }
}
