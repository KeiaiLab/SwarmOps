//! The definitions under test, with serde's derives.
//!
//! Each shape and serde attribute the workspace uses is here at least once. `mine.rs` is this
//! file after the expander has run over it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

/// Defaults, renames, a skipped field and a raw identifier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Plain {
    /// A required field.
    pub name: String,
    /// An optional field that is left out when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A field with a default from a function.
    #[serde(default = "seven")]
    pub count: u32,
    /// A renamed field with a raw name.
    #[serde(rename = "type")]
    pub r#type: u8,
    /// An optional field without a default.
    pub tail: Option<bool>,
}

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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Camel {
    /// Renamed by the rule.
    pub protocol_version: String,
    /// Skipped when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_list: Vec<u32>,
    /// Skipped when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    /// Skipped when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retry_count: u64,
    /// Skipped when zero, by a longer path.
    #[serde(default, skip_serializing_if = "crate::helpers::is_zero")]
    pub other_count: u64,
    /// Skipped when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_map: BTreeMap<String, u32>,
    /// Skipped without a default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<u64>,
}

/// Kebab case names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Kebab {
    /// Renamed by the rule.
    pub first_name: String,
    /// Renamed by the rule.
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
}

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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strict {
    /// A required field.
    pub oid: u32,
    /// A defaulted field.
    #[serde(default)]
    pub parents: Vec<String>,
    /// Bytes through a module.
    #[serde(with = "hex_bytes")]
    pub raw: Vec<u8>,
    /// A map through a module.
    #[serde(with = "hex_values")]
    pub trees: BTreeMap<String, Vec<u8>>,
}

fn null_as_empty<'de, D>(deserializer: D) -> Result<serde_json::Map<String, Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// A field with a default and a function that reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpError {
    /// A required field.
    pub code: String,
    /// Read by a function, empty when absent.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub details: serde_json::Map<String, Value>,
    /// An optional field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// An internally tagged enum.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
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

/// An externally tagged enum with every supported kind of variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// An enum of unit variants.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    /// A variant.
    AlphaBeta,
    /// A variant.
    Gamma,
    /// A variant with an acronym.
    HTTPServer,
}

/// An enum of one variant, without a rule.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum One {
    /// The variant.
    Only,
}

/// A transparent newtype.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Rev(pub String);

/// A tuple struct: its fields in order, as a sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pair(pub u8, pub String);

/// A tuple struct with a name of its own and an optional last field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename = "Couple", expecting = "a count and maybe a word")]
pub struct Renamed(pub u32, pub Option<String>);

/// A newtype struct that is not transparent: written as a newtype struct.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meters(pub u64);

/// A generic tuple struct around another of the definitions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Labelled<T>(pub T, pub Units, pub bool);

/// A struct that keeps unknown fields in a table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// A required field.
    pub url: String,
    /// A renamed optional field.
    #[serde(default, rename = "push-url", skip_serializing_if = "Option::is_none")]
    pub push: Option<String>,
    /// Everything else.
    #[serde(flatten)]
    pub unknown: toml::Table,
}

/// A struct that flattens a struct, an enum and a map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outer {
    /// A required field.
    pub id: u32,
    /// A flattened struct.
    #[serde(flatten)]
    pub inner: Kebab,
    /// A flattened enum.
    #[serde(flatten)]
    pub mode: Mixed,
    /// Everything else.
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

/// A generic struct that flattens its parameter; written only.
#[derive(Serialize)]
pub struct LatestResult<R> {
    /// A renamed field.
    #[serde(rename = "resultType")]
    pub result_type: &'static str,
    /// The flattened parameter.
    #[serde(flatten)]
    pub result: R,
    /// A renamed field.
    #[serde(rename = "_meta")]
    pub meta: Empty,
}

/// A struct without fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Empty {}

/// A generic struct.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope<T> {
    /// A required field.
    pub ok: bool,
    /// An optional field of the parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<T>,
    /// An optional field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<OpError>,
}

/// A generic struct whose parameter is required.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireRequest<T> {
    /// A required field.
    pub op: String,
    /// The parameter.
    pub req: T,
    /// The parameter, defaulted.
    #[serde(default)]
    pub spare: T,
}

/// A struct that borrows from its input by request.
#[derive(Debug, Deserialize)]
pub struct RawStep<'a> {
    /// An owned field.
    pub args: String,
    /// A defaulted field.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// A borrowed optional field.
    #[serde(borrow, default)]
    pub stdin: Option<&'a RawValue>,
    /// An owned field.
    pub exit: i64,
    /// A borrowed field.
    #[serde(borrow)]
    pub stdout: &'a RawValue,
}

/// A struct that borrows from its input without being asked.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Borrowed<'a> {
    /// A borrowed string.
    pub id: &'a str,
    /// Borrowed bytes.
    pub bytes: &'a [u8],
    /// A borrowed optional string.
    pub maybe: Option<&'a str>,
}

/// A written-only struct with a lifetime and a type parameter.
#[derive(Serialize)]
pub struct Response<'a, R> {
    /// A static string.
    pub jsonrpc: &'static str,
    /// A borrowed value.
    pub id: &'a Value,
    /// The parameter.
    pub result: R,
}

/// A written-only struct with a lifetime.
#[derive(Serialize)]
pub struct ErrorResponse<'a> {
    /// A static string.
    pub jsonrpc: &'static str,
    /// A borrowed optional value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<&'a Value>,
    /// A nested struct.
    pub error: OpError,
}

/// A read-only struct.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadOnly {
    /// A required field.
    pub path: String,
    /// A defaulted field with a long path to its default.
    #[serde(default = "crate::helpers::a_default_with_quite_a_long_name")]
    pub limit_of_the_number_of_entries: usize,
    /// A nested enum.
    #[serde(default = "crate::helpers::default_units")]
    pub units: Units,
}

/// Long names, which the generated code has to break lines for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LongNames {
    /// A long name with a skip test.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub the_changeset_description_as_it_was_given: Option<String>,
    /// A long name with a long skip test.
    #[serde(default, skip_serializing_if = "crate::helpers::is_zero")]
    pub the_number_of_bytes_dropped_from_the_end: u64,
    /// A long required name.
    pub a_required_field_with_a_name_that_goes_on: String,
    /// A long name with a default from a function.
    #[serde(default = "crate::helpers::a_default_with_quite_a_long_name")]
    pub a_defaulted_field_with_a_name_that_goes_on: usize,
}

/// A struct with as many fields as the largest of the workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Big {
    /// Field 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_a: Option<u32>,
    /// Field 1.
    pub plain_number_b: String,
    /// Field 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_c: Option<u32>,
    /// Field 3.
    pub plain_number_d: String,
    /// Field 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_e: Option<u32>,
    /// Field 5.
    pub plain_number_f: String,
    /// Field 6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_g: Option<u32>,
    /// Field 7.
    pub plain_number_h: String,
    /// Field 8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_i: Option<u32>,
    /// Field 9.
    pub plain_number_j: String,
    /// Field 10.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_k: Option<u32>,
    /// Field 11.
    pub plain_number_l: String,
    /// Field 12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_m: Option<u32>,
    /// Field 13.
    pub plain_number_n: String,
    /// Field 14.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_o: Option<u32>,
    /// Field 15.
    pub plain_number_p: String,
    /// Field 16.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_q: Option<u32>,
    /// Field 17.
    pub plain_number_r: String,
    /// Field 18.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_s: Option<u32>,
    /// Field 19.
    pub plain_number_t: String,
    /// Field 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_u: Option<u32>,
    /// Field 21.
    pub plain_number_v: String,
    /// Field 22.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_number_w: Option<u32>,
}

/// Declares an enum from a table, the way the workspace's error codes are declared.
macro_rules! codes {
    ($($(#[$doc:meta])* $variant:ident => $code:literal;)+) => {
        /// A code.
        #[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code {
            $($(#[$doc])* #[serde(rename = $code)] $variant,)+
        }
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
    #[derive(Debug, Serialize, Deserialize)]
    #[serde(rename = "Identity", expecting = "struct Identity")]
    struct Raw {
        name: String,
        #[serde(default)]
        email: Option<String>,
    }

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
    use serde::{Deserialize, Serialize};

    /// A struct in a nested module.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Inner {
        /// A required field.
        pub depth: u8,
        /// A skipped field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub children: Vec<Inner>,
    }
}
