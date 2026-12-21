//! What the comparison needs beside the two modules: a log of what each did, the inputs
//! derived from the values, a serializer that records every call made on it, and a
//! deserializer that records the first.

use std::collections::BTreeMap;
use std::fmt::{self, Debug, Display, Write as _};

use serde::de::value::Error as ValueError;
use serde::de::{DeserializeOwned, Visitor};
use serde::ser::{self, Impossible};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// What one of the two modules did, line by line, and what it was given.
#[derive(Default)]
pub struct Log {
    /// One line for each result.
    pub lines: Vec<String>,
    /// The JSON text and the postcard bytes of every value written, by type.
    pub seeds: BTreeMap<String, (Vec<String>, Vec<Vec<u8>>)>,
    /// How many values were written.
    pub values: usize,
    /// How many inputs were read.
    pub inputs: usize,
}

fn shown<T: Debug, E: Display>(result: Result<T, E>) -> String {
    match result {
        Ok(value) => format!("Ok({value:?})"),
        Err(error) => format!("Err({error})"),
    }
}

impl Log {
    /// Writes `value` with every format and records the results and the calls made.
    pub fn ser<T: Serialize>(&mut self, ty: &str, value: &T) {
        self.values += 1;
        let json = serde_json::to_string(value);
        let bytes = postcard::to_stdvec(value);
        let seeds = self.seeds.entry(ty.to_owned()).or_default();
        if let Ok(json) = &json {
            seeds.0.push(json.clone());
        }
        if let Ok(bytes) = &bytes {
            seeds.1.push(bytes.clone());
        }
        self.lines.push(format!("{ty} to_string {}", shown(json)));
        self.lines.push(format!(
            "{ty} to_value {}",
            shown(serde_json::to_value(value))
        ));
        self.lines.push(format!("{ty} postcard {}", shown(bytes)));
        self.lines
            .push(format!("{ty} toml {}", shown(toml::to_string(value))));
        let mut calls = String::new();
        let outcome = value
            .serialize(Recorder(&mut calls))
            .map_err(|error| error.to_string());
        self.lines
            .push(format!("{ty} calls {calls} -> {outcome:?}"));
    }

    /// Names a JSON text as an input for `ty` without writing a value.
    pub fn seed(&mut self, ty: &str, json: &str) {
        self.seeds
            .entry(ty.to_owned())
            .or_default()
            .0
            .push(json.to_owned());
    }

    /// Reads `input` as JSON text.
    pub fn json<'de, T: Deserialize<'de> + Debug>(&mut self, ty: &str, input: &'de str) {
        self.inputs += 1;
        let result = shown(serde_json::from_str::<T>(input));
        self.lines
            .push(format!("{ty} from_str {input} => {result}"));
    }

    /// Reads `input` as a JSON value and, where it can be written as TOML, as TOML.
    pub fn owned<T: DeserializeOwned + Debug>(&mut self, ty: &str, input: &str) {
        let Ok(value) = serde_json::from_str::<Value>(input) else {
            return;
        };
        self.inputs += 1;
        let result = shown(serde_json::from_value::<T>(value.clone()));
        self.lines
            .push(format!("{ty} from_value {input} => {result}"));
        if let Ok(text) = toml::to_string(&value) {
            self.inputs += 1;
            let result = shown(toml::from_str::<T>(&text));
            self.lines.push(format!("{ty} toml {text:?} => {result}"));
        }
    }

    /// Reads `input` as postcard bytes.
    pub fn bytes<'de, T: Deserialize<'de> + Debug>(&mut self, ty: &str, input: &'de [u8]) {
        self.inputs += 1;
        let result = shown(postcard::from_bytes::<T>(input));
        self.lines
            .push(format!("{ty} postcard {input:?} => {result}"));
    }

    /// Reads from one of serde's own deserializers of plain values.
    pub fn plain<'de, T, D>(&mut self, ty: &str, what: &str, deserializer: D)
    where
        T: Deserialize<'de> + Debug,
        D: Deserializer<'de, Error = ValueError>,
    {
        self.inputs += 1;
        let result = shown(T::deserialize(deserializer));
        self.lines.push(format!("{ty} value {what} => {result}"));
    }

    /// Records which method of the deserializer the type calls first, and with what.
    pub fn probe<'de, T: Deserialize<'de>>(&mut self, ty: &str) {
        let mut call = String::new();
        let _ = T::deserialize(Probe(&mut call));
        self.lines.push(format!("{ty} first call {call}"));
    }
}

const SCALARS: [&str; 9] = [
    "null", "true", "7", "-3", "1.5", "\"text\"", "[]", "{}", "[1,2]",
];

fn scalars() -> impl Iterator<Item = Value> {
    SCALARS
        .iter()
        .map(|text| serde_json::from_str(text).expect("a scalar"))
}

/// The values a reader of `seed` should be tried on: the seed, and the seed with one thing
/// wrong, `depth` levels down.
fn variations(seed: &Value, depth: usize) -> Vec<Value> {
    let mut out = vec![seed.clone()];
    out.extend(scalars());
    match seed {
        Value::Object(map) => {
            for (key, value) in map {
                let mut without = map.clone();
                without.remove(key);
                out.push(Value::Object(without.clone()));
                let mut renamed = without;
                renamed.insert(format!("{key}_x"), value.clone());
                out.push(Value::Object(renamed));
                let replacements: Vec<Value> = if depth > 0 {
                    variations(value, depth - 1)
                } else {
                    scalars().collect()
                };
                for replacement in replacements {
                    let mut replaced = map.clone();
                    replaced.insert(key.clone(), replacement);
                    out.push(Value::Object(replaced));
                }
            }
            let mut more = map.clone();
            more.insert("zz_unknown".to_owned(), Value::from(1));
            out.push(Value::Object(more));
            let items: Vec<Value> = map.values().cloned().collect();
            for length in 0..=items.len() {
                out.push(Value::Array(items[..length].to_vec()));
            }
            let mut longer = items;
            longer.push(Value::from("extra"));
            out.push(Value::Array(longer));
        }
        Value::Array(items) => {
            for length in 0..items.len() {
                out.push(Value::Array(items[..length].to_vec()));
            }
            for (at, item) in items.iter().enumerate() {
                let replacements: Vec<Value> = if depth > 0 {
                    variations(item, depth - 1)
                } else {
                    scalars().collect()
                };
                for replacement in replacements {
                    let mut replaced = items.clone();
                    replaced[at] = replacement;
                    out.push(Value::Array(replaced));
                }
            }
        }
        Value::String(text) => {
            out.push(Value::from("nope"));
            out.push(Value::from(""));
            for inner in scalars() {
                out.push(serde_json::json!({ text.as_str(): inner }));
            }
            out.push(serde_json::json!({ "nope": null }));
            out.push(serde_json::json!({ text.as_str(): null, "second": null }));
        }
        Value::Number(_) => out.extend([0, 1, 2, 99].map(Value::from)),
        Value::Null | Value::Bool(_) => {}
    }
    out
}

/// Texts that are not JSON values, or that say a key twice.
fn texts(seed: &str) -> Vec<String> {
    let mut out: Vec<String> = ["", "nope", "{", "[1,", "{\"a\":}", "1 2"]
        .map(str::to_owned)
        .into();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(seed) {
        for (key, value) in &map {
            let entry = format!("{}:{value}", Value::from(key.as_str()));
            out.push(format!("{{{entry},{}", &seed[1..]));
            out.push(format!("{},{entry}}}", &seed[..seed.len() - 1]));
        }
    }
    out
}

/// The inputs each type is read from, made from what the real derives wrote.
#[derive(Default)]
pub struct Corpus {
    json: BTreeMap<String, Vec<String>>,
    bytes: BTreeMap<String, Vec<Vec<u8>>>,
}

impl Corpus {
    /// Builds the inputs from the values a first run wrote.
    pub fn new(seeds: &BTreeMap<String, (Vec<String>, Vec<Vec<u8>>)>) -> Self {
        let mut corpus = Self::default();
        for (ty, (jsons, byte_seeds)) in seeds {
            let mut inputs: Vec<String> = Vec::new();
            for seed in jsons {
                let value: Value = serde_json::from_str(seed).expect("a seed is JSON");
                inputs.extend(variations(&value, 2).iter().map(Value::to_string));
                inputs.extend(texts(seed));
            }
            inputs.sort();
            inputs.dedup();
            corpus.json.insert(ty.clone(), inputs);
            let mut inputs: Vec<Vec<u8>> = Vec::new();
            for seed in byte_seeds {
                for length in 0..=seed.len() {
                    inputs.push(seed[..length].to_vec());
                }
                for at in 0..seed.len().min(48) {
                    for byte in [0, 1, 2, 0x7f, 0xff, seed[at] ^ 1] {
                        let mut changed = seed.clone();
                        changed[at] = byte;
                        inputs.push(changed);
                    }
                }
                let mut longer = seed.clone();
                longer.push(1);
                inputs.push(longer);
            }
            inputs.sort();
            inputs.dedup();
            corpus.bytes.insert(ty.clone(), inputs);
        }
        corpus
    }

    /// The JSON inputs of a type.
    pub fn json(&self, ty: &str) -> &[String] {
        self.json.get(ty).map_or(&[], Vec::as_slice)
    }

    /// The postcard inputs of a type.
    pub fn bytes(&self, ty: &str) -> &[Vec<u8>] {
        self.bytes.get(ty).map_or(&[], Vec::as_slice)
    }
}

/// The error of the recording serializer.
#[derive(Debug)]
pub struct Refused(String);

impl Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

impl ser::Error for Refused {
    fn custom<T: Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

/// A serializer that writes down every call made on it, with every argument.
struct Recorder<'a>(&'a mut String);

macro_rules! record_scalars {
    ($($method:ident($ty:ty);)*) => {
        $(
            fn $method(self, value: $ty) -> Result<(), Refused> {
                let _ = write!(self.0, "{}({value:?}) ", stringify!($method));
                Ok(())
            }
        )*
    };
}

impl Serializer for Recorder<'_> {
    type Ok = ();
    type Error = Refused;
    type SerializeSeq = Self;
    type SerializeTuple = Impossible<(), Refused>;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Impossible<(), Refused>;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    record_scalars! {
        serialize_bool(bool);
        serialize_i8(i8);
        serialize_i16(i16);
        serialize_i32(i32);
        serialize_i64(i64);
        serialize_u8(u8);
        serialize_u16(u16);
        serialize_u32(u32);
        serialize_u64(u64);
        serialize_f32(f32);
        serialize_f64(f64);
        serialize_char(char);
        serialize_str(&str);
        serialize_bytes(&[u8]);
    }

    fn serialize_none(self) -> Result<(), Refused> {
        self.0.push_str("none ");
        Ok(())
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Refused> {
        self.0.push_str("some ");
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Refused> {
        self.0.push_str("unit ");
        Ok(())
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<(), Refused> {
        let _ = write!(self.0, "unit_struct({name}) ");
        Ok(())
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<(), Refused> {
        let _ = write!(self.0, "unit_variant({name}, {index}, {variant}) ");
        Ok(())
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        let _ = write!(self.0, "newtype_struct({name}) ");
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        let _ = write!(self.0, "newtype_variant({name}, {index}, {variant}) ");
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self, Refused> {
        let _ = write!(self.0, "seq({len:?}) ");
        Ok(self)
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Refused> {
        Err(Refused("a tuple".to_owned()))
    }

    fn serialize_tuple_struct(self, name: &'static str, len: usize) -> Result<Self, Refused> {
        let _ = write!(self.0, "tuple_struct({name}, {len}) ");
        Ok(self)
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Refused> {
        Err(Refused("a tuple variant".to_owned()))
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self, Refused> {
        let _ = write!(self.0, "map({len:?}) ");
        Ok(self)
    }

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<Self, Refused> {
        let _ = write!(self.0, "struct({name}, {len}) ");
        Ok(self)
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self, Refused> {
        let _ = write!(self.0, "struct_variant({name}, {index}, {variant}, {len}) ");
        Ok(self)
    }
}

impl ser::SerializeSeq for Recorder<'_> {
    type Ok = ();
    type Error = Refused;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Refused> {
        self.0.push_str("element ");
        value.serialize(Recorder(self.0))
    }

    fn end(self) -> Result<(), Refused> {
        self.0.push_str("end ");
        Ok(())
    }
}

impl ser::SerializeTupleStruct for Recorder<'_> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Refused> {
        self.0.push_str("field ");
        value.serialize(Recorder(self.0))
    }

    fn end(self) -> Result<(), Refused> {
        self.0.push_str("end ");
        Ok(())
    }
}

impl ser::SerializeMap for Recorder<'_> {
    type Ok = ();
    type Error = Refused;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Refused> {
        self.0.push_str("key ");
        key.serialize(Recorder(self.0))
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Refused> {
        self.0.push_str("value ");
        value.serialize(Recorder(self.0))
    }

    fn end(self) -> Result<(), Refused> {
        self.0.push_str("end ");
        Ok(())
    }
}

impl ser::SerializeStruct for Recorder<'_> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        let _ = write!(self.0, "field({key}) ");
        value.serialize(Recorder(self.0))
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), Refused> {
        let _ = write!(self.0, "skip_field({key}) ");
        Ok(())
    }

    fn end(self) -> Result<(), Refused> {
        self.0.push_str("end ");
        Ok(())
    }
}

impl ser::SerializeStructVariant for Recorder<'_> {
    type Ok = ();
    type Error = Refused;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        let _ = write!(self.0, "field({key}) ");
        value.serialize(Recorder(self.0))
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), Refused> {
        let _ = write!(self.0, "skip_field({key}) ");
        Ok(())
    }

    fn end(self) -> Result<(), Refused> {
        self.0.push_str("end ");
        Ok(())
    }
}

/// A deserializer that writes down the call made on it and then fails.
struct Probe<'a>(&'a mut String);

macro_rules! probe_plain {
    ($($method:ident)*) => {
        $(
            fn $method<V: Visitor<'de>>(self, _: V) -> Result<V::Value, ValueError> {
                self.0.push_str(stringify!($method));
                Err(serde::de::Error::custom("probe"))
            }
        )*
    };
}

impl<'de> Deserializer<'de> for Probe<'_> {
    type Error = ValueError;

    probe_plain! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32
        deserialize_i64 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
        deserialize_f32 deserialize_f64 deserialize_char deserialize_str deserialize_string
        deserialize_bytes deserialize_byte_buf deserialize_option deserialize_unit
        deserialize_seq deserialize_map deserialize_identifier deserialize_ignored_any
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        _: V,
    ) -> Result<V::Value, ValueError> {
        let _ = write!(self.0, "deserialize_unit_struct({name})");
        Err(serde::de::Error::custom("probe"))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        _: V,
    ) -> Result<V::Value, ValueError> {
        let _ = write!(self.0, "deserialize_newtype_struct({name})");
        Err(serde::de::Error::custom("probe"))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, _: V) -> Result<V::Value, ValueError> {
        let _ = write!(self.0, "deserialize_tuple({len})");
        Err(serde::de::Error::custom("probe"))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        _: V,
    ) -> Result<V::Value, ValueError> {
        let _ = write!(self.0, "deserialize_tuple_struct({name}, {len})");
        Err(serde::de::Error::custom("probe"))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, ValueError> {
        struct Expecting<'a, V>(&'a V);
        impl<'de, V: Visitor<'de>> Display for Expecting<'_, V> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.expecting(formatter)
            }
        }
        let _ = write!(
            self.0,
            "deserialize_struct({name}, {fields:?}) expecting {}",
            Expecting(&visitor)
        );
        Err(serde::de::Error::custom("probe"))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, ValueError> {
        let _ = write!(self.0, "deserialize_enum({name}, {variants:?})");
        Err(serde::de::Error::custom("probe"))
    }
}
