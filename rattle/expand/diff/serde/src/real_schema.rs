//! Definitions that derive `JsonSchema` in every form the workspace uses.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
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
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct Rev(pub String);

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct Bare(pub Vec<u32>);

/// A tuple struct: an array of exactly its fields.
///
/// A second paragraph.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Couple(pub u32, pub Option<Rev>, pub Mode);

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Meters(pub u64);

/// A newtype struct that is not transparent, around a type with a schema of its own.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Named(pub Rev);

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Span<T>(pub T, pub T);

/// How a thing is opened.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    ReadOnly,
    ReadWrite,
    HTTPServer,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plain {
    A,
}

/// Why something is off.
/// The second line follows the first without a blank between them.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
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

/// Some variants say more than others.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Mixed {
    First,
    /// The second one is documented.
    SecondOne,
    Third,
    ///
    EmptyDoc,
    Fifth,
}

/// A range of lines, numbered from 1.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LineRange {
    /// The first line: at least 1.
    #[schemars(range(min = 1))]
    pub first: u64,
    /// The last line.
    #[schemars(range(min = 1))]
    pub last: u64,
}

/// The caller of a mutation.
///
/// The name always follows the grammar below.
#[derive(Serialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Identity {
    /// The name, exactly as the schema's `pattern` and `maxLength` give it.
    #[schemars(pattern(name_pattern()), length(max = MAX_NAME_LEN))]
    agent: String,
    /// The run the agent acts in, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
}

/// A request with every kind of field.
///
/// - a list item
///   with a continuation line that is indented
///
///     let code = "indented by four";
///
/// A line with trailing words and a very long unbroken token: https://example.invalid/a/path/that/goes/on/and/on/and/on/and/on/and/on/and/on/and/on/and/on.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Request {
    /// Where to start.
    pub rev: Rev,
    /// Where to stop; omitted when open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until_rev: Option<Rev>,
    /// The most entries to return: at least 1.
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1))]
    pub limit: usize,
    /// How deep to go.
    #[serde(default = "default_depth")]
    #[schemars(range(min = 1, max = MAX_ATTEMPTS))]
    pub depth: u32,
    /// At most a thousand.
    #[schemars(range(max = 1000))]
    pub at_most: Option<u32>,
    /// Whether to go on.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub go_on: u128,
    /// The names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// The labels.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// A cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The mode.
    #[serde(default = "default_mode")]
    pub mode: Mode,
    /// A mode that is skipped when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_mode: Option<Mode>,
    /// A reference under a keyword's name.
    #[serde(rename = "ref")]
    pub reference: String,
    /// A raw identifier.
    pub r#type: String,
    pub undocumented: Option<LineRange>,
    /// Lines, each a range.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<LineRange>,
    /// A pattern on a string.
    #[schemars(pattern(name_pattern()), length(min = 1, max = MAX_NAME_LEN))]
    pub name: String,
    /// A length on a list.
    #[schemars(length(equal = 2))]
    pub pair: Vec<u8>,
    /// A skipped number that is not optional.
    #[serde(skip_serializing_if = "is_zero")]
    pub flag: u128,
}

/// A failed operation.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[schemars(transform = require_details)]
#[non_exhaustive]
pub struct Failure {
    /// The code.
    pub code: String,
    /// Machine-readable context.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub details: Map<String, Value>,
    /// The next command to run, else null.
    pub hint: Option<String>,
}

/// One command's output.
///
/// Exactly one of `result` and `error` is present.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[schemars(rename = "Envelope", transform = mark, transform = require_details)]
#[non_exhaustive]
pub struct Envelope<T> {
    /// Whether the operation succeeded.
    pub ok: bool,
    /// The response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<T>,
    /// The failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
}

/// A request on the wire.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
pub struct WireRequest<T> {
    /// The protocol version.
    pub v: u32,
    /// The arguments.
    pub args: T,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
pub struct Pair<B, A> {
    pub left: A,
    pub right: Vec<B>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Empty {}

/// What a step does.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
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

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
pub enum OnlyData {
    One(LineRange),
    Two { a: u8 },
}

/// Nests the others, so that their definitions are referred to.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq)]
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

/// A struct with more fields than one function may hold.
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
pub struct Wide {
    /// Field number 0 of a struct with more fields than one function holds.
    pub field_0: String,
    /// Field number 1 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_1: u32,
    /// Field number 2 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_2: Option<String>,
    /// Field number 3 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_3: Vec<String>,
    /// Field number 4 of a struct with more fields than one function holds.
    pub field_4: String,
    /// Field number 5 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_5: u32,
    /// Field number 6 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_6: Option<String>,
    /// Field number 7 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_7: Vec<String>,
    /// Field number 8 of a struct with more fields than one function holds.
    pub field_8: String,
    /// Field number 9 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_9: u32,
    /// Field number 10 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_10: Option<String>,
    /// Field number 11 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_11: Vec<String>,
    /// Field number 12 of a struct with more fields than one function holds.
    pub field_12: String,
    /// Field number 13 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_13: u32,
    /// Field number 14 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_14: Option<String>,
    /// Field number 15 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_15: Vec<String>,
    /// Field number 16 of a struct with more fields than one function holds.
    pub field_16: String,
    /// Field number 17 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_17: u32,
    /// Field number 18 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_18: Option<String>,
    /// Field number 19 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_19: Vec<String>,
    /// Field number 20 of a struct with more fields than one function holds.
    pub field_20: String,
    /// Field number 21 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_21: u32,
    /// Field number 22 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_22: Option<String>,
    /// Field number 23 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_23: Vec<String>,
    /// Field number 24 of a struct with more fields than one function holds.
    pub field_24: String,
    /// Field number 25 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_25: u32,
    /// Field number 26 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_26: Option<String>,
    /// Field number 27 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_27: Vec<String>,
    /// Field number 28 of a struct with more fields than one function holds.
    pub field_28: String,
    /// Field number 29 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_29: u32,
    /// Field number 30 of a struct with more fields than one function holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_30: Option<String>,
    /// Field number 31 of a struct with more fields than one function holds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub field_31: Vec<String>,
    /// Field number 32 of a struct with more fields than one function holds.
    pub field_32: String,
    /// Field number 33 of a struct with more fields than one function holds.
    #[serde(default)]
    pub field_33: u32,
}

macro_rules! codes {
    ($($(#[$doc:meta])* $variant:ident => $code:literal, $exit:expr;)+) => {
        /// A stable code, with "quotes" and a \ backslash.
        ///
        /// Serialized as its string.
        #[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum Code {
            $($(#[$doc])* #[serde(rename = $code)] $variant,)+
        }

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
        #[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum BareCode {
            $(#[serde(rename = $code)] $variant,)+
        }
    };
}

bare_codes! {
    One => "one";
    Two => "two";
}
