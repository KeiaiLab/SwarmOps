//! The JSON of a value that serde can write, as the crate writes it into a snapshot.

use std::fmt::{self, Display, Write as _};

use serde::ser::{self, Serialize};

/// A value as serde described it, with what its JSON needs and no more.
enum Node {
    /// Nothing: a unit, a unit struct or an option that is none.
    Null,
    /// A boolean.
    Bool(bool),
    /// A signed integer of any width.
    Signed(i128),
    /// An unsigned integer of up to 64 bits.
    Unsigned(u64),
    /// An unsigned integer of 128 bits.
    Wide(u128),
    /// A floating-point number, as it displays.
    Float(String),
    /// A float that is infinite or not a number.
    NoNumber,
    /// A character.
    Char(char),
    /// A string.
    Text(String),
    /// A variant that holds nothing: its name.
    Unit(&'static str),
    /// An option that is some, or a struct around one value.
    Inner(Box<Node>),
    /// A variant that holds something: its name and what it holds.
    Variant(&'static str, Box<Node>),
    /// A sequence, a tuple or bytes.
    List(Vec<Node>),
    /// A map, in the order its entries came.
    Map(Vec<(Node, Node)>),
    /// A struct, in the order of its fields.
    Fields(Vec<(&'static str, Node)>),
}

impl Node {
    /// The node a map's key is read through: what an option, a struct around one value or a
    /// variant around one value holds.
    fn key(&self) -> &Node {
        match self {
            Node::Inner(inner) => inner.key(),
            Node::Variant(_, inner) if !matches!(**inner, Node::List(_) | Node::Fields(_)) => {
                inner.key()
            }
            other => other,
        }
    }
}

/// Why a value has no JSON.
#[derive(Debug)]
pub struct Error(String);

impl Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

/// Reads a value into a [`Node`].
struct Reader;

/// The node of `value`.
fn node<T: Serialize + ?Sized>(value: &T) -> Result<Node, Error> {
    value.serialize(Reader)
}

/// The node of a float that displays as `shown`.
fn float(shown: String, finite: bool) -> Node {
    if finite {
        Node::Float(shown)
    } else {
        Node::NoNumber
    }
}

/// The items of a sequence or a tuple, and for a variant its name.
struct Items {
    /// The variant, if the items are a variant's.
    variant: Option<&'static str>,
    /// The items so far.
    items: Vec<Node>,
}

impl Items {
    /// Adds an item.
    fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.items.push(node(value)?);
        Ok(())
    }

    /// The node of the items.
    fn finish(self) -> Node {
        let list = Node::List(self.items);
        match self.variant {
            Some(variant) => Node::Variant(variant, Box::new(list)),
            None => list,
        }
    }
}

/// The entries of a map.
struct Entries {
    /// The entries so far.
    entries: Vec<(Node, Node)>,
    /// A key whose value has not come yet.
    key: Option<Node>,
}

/// The fields of a struct, and for a variant its name.
struct Fields {
    /// The variant, if the fields are a variant's.
    variant: Option<&'static str>,
    /// The fields so far.
    fields: Vec<(&'static str, Node)>,
}

impl Fields {
    /// Adds a field.
    fn push<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), Error> {
        self.fields.push((key, node(value)?));
        Ok(())
    }

    /// The node of the fields.
    fn finish(self) -> Node {
        let fields = Node::Fields(self.fields);
        match self.variant {
            Some(variant) => Node::Variant(variant, Box::new(fields)),
            None => fields,
        }
    }
}

impl ser::Serializer for Reader {
    type Ok = Node;
    type Error = Error;
    type SerializeSeq = Items;
    type SerializeTuple = Items;
    type SerializeTupleStruct = Items;
    type SerializeTupleVariant = Items;
    type SerializeMap = Entries;
    type SerializeStruct = Fields;
    type SerializeStructVariant = Fields;

    fn serialize_bool(self, value: bool) -> Result<Node, Error> {
        Ok(Node::Bool(value))
    }

    fn serialize_i8(self, value: i8) -> Result<Node, Error> {
        Ok(Node::Signed(i128::from(value)))
    }

    fn serialize_i16(self, value: i16) -> Result<Node, Error> {
        Ok(Node::Signed(i128::from(value)))
    }

    fn serialize_i32(self, value: i32) -> Result<Node, Error> {
        Ok(Node::Signed(i128::from(value)))
    }

    fn serialize_i64(self, value: i64) -> Result<Node, Error> {
        Ok(Node::Signed(i128::from(value)))
    }

    fn serialize_i128(self, value: i128) -> Result<Node, Error> {
        Ok(Node::Signed(value))
    }

    fn serialize_u8(self, value: u8) -> Result<Node, Error> {
        Ok(Node::Unsigned(u64::from(value)))
    }

    fn serialize_u16(self, value: u16) -> Result<Node, Error> {
        Ok(Node::Unsigned(u64::from(value)))
    }

    fn serialize_u32(self, value: u32) -> Result<Node, Error> {
        Ok(Node::Unsigned(u64::from(value)))
    }

    fn serialize_u64(self, value: u64) -> Result<Node, Error> {
        Ok(Node::Unsigned(value))
    }

    fn serialize_u128(self, value: u128) -> Result<Node, Error> {
        Ok(Node::Wide(value))
    }

    fn serialize_f32(self, value: f32) -> Result<Node, Error> {
        Ok(float(value.to_string(), value.is_finite()))
    }

    fn serialize_f64(self, value: f64) -> Result<Node, Error> {
        Ok(float(value.to_string(), value.is_finite()))
    }

    fn serialize_char(self, value: char) -> Result<Node, Error> {
        Ok(Node::Char(value))
    }

    fn serialize_str(self, value: &str) -> Result<Node, Error> {
        Ok(Node::Text(value.to_owned()))
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<Node, Error> {
        let bytes = value.iter().map(|&byte| Node::Unsigned(u64::from(byte)));
        Ok(Node::List(bytes.collect()))
    }

    fn serialize_none(self) -> Result<Node, Error> {
        Ok(Node::Null)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Node, Error> {
        Ok(Node::Inner(Box::new(node(value)?)))
    }

    fn serialize_unit(self) -> Result<Node, Error> {
        Ok(Node::Null)
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<Node, Error> {
        Ok(Node::Null)
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<Node, Error> {
        Ok(Node::Unit(variant))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Node, Error> {
        Ok(Node::Inner(Box::new(node(value)?)))
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Node, Error> {
        Ok(Node::Variant(variant, Box::new(node(value)?)))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Items, Error> {
        Ok(Items {
            variant: None,
            items: Vec::with_capacity(len.unwrap_or(0)),
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Items, Error> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Items, Error> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Items, Error> {
        Ok(Items {
            variant: Some(variant),
            items: Vec::with_capacity(len),
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Entries, Error> {
        Ok(Entries {
            entries: Vec::with_capacity(len.unwrap_or(0)),
            key: None,
        })
    }

    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Fields, Error> {
        Ok(Fields {
            variant: None,
            fields: Vec::with_capacity(len),
        })
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Fields, Error> {
        Ok(Fields {
            variant: Some(variant),
            fields: Vec::with_capacity(len),
        })
    }
}

impl ser::SerializeSeq for Items {
    type Ok = Node;
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.push(value)
    }

    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeTuple for Items {
    type Ok = Node;
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.push(value)
    }

    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeTupleStruct for Items {
    type Ok = Node;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.push(value)
    }

    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeTupleVariant for Items {
    type Ok = Node;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.push(value)
    }

    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeMap for Entries {
    type Ok = Node;
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.key = Some(node(key)?);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let key = self
            .key
            .take()
            .ok_or_else(|| Error(String::from("a value came before its key")))?;
        self.entries.push((key, node(value)?));
        Ok(())
    }

    fn end(self) -> Result<Node, Error> {
        Ok(Node::Map(self.entries))
    }
}

impl ser::SerializeStruct for Fields {
    type Ok = Node;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.push(key, value)
    }

    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeStructVariant for Fields {
    type Ok = Node;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.push(key, value)
    }

    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

/// Writes nodes as JSON with two spaces a level.
struct Writer {
    /// The text so far.
    out: String,
    /// How deep the place being written is.
    depth: usize,
}

impl Writer {
    /// Starts a line at the depth of the place being written.
    fn line(&mut self) {
        self.out.push('\n');
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    /// Writes a string between quotes, with what JSON has to escape escaped.
    fn string(&mut self, text: &str) {
        self.out.push('"');
        for character in text.chars() {
            match character {
                '"' => self.out.push_str("\\\""),
                '\\' => self.out.push_str("\\\\"),
                '\u{8}' => self.out.push_str("\\b"),
                '\t' => self.out.push_str("\\t"),
                '\n' => self.out.push_str("\\n"),
                '\u{c}' => self.out.push_str("\\f"),
                '\r' => self.out.push_str("\\r"),
                control if control < ' ' => {
                    let _ = write!(self.out, "\\u{:04x}", u32::from(control));
                }
                other => self.out.push(other),
            }
        }
        self.out.push('"');
    }

    /// Writes what stands between `open` and `close`: each of `count` items on a line of its own,
    /// written by `item`, or nothing at all for none.
    fn within(
        &mut self,
        open: char,
        close: char,
        count: usize,
        mut item: impl FnMut(&mut Self, usize),
    ) {
        self.out.push(open);
        self.depth += 1;
        for at in 0..count {
            if at > 0 {
                self.out.push(',');
            }
            self.line();
            item(self, at);
        }
        self.depth -= 1;
        if count > 0 {
            self.line();
        }
        self.out.push(close);
    }

    /// Writes a map's key, which JSON has as a string. A number is written as the crate writes
    /// it, which is as a signed one: an unsigned key past the largest signed number of its
    /// width comes out negative.
    fn key(&mut self, key: &Node) {
        let number = match key.key() {
            Node::Text(text) => return self.string(text),
            Node::Unit(variant) => return self.string(variant),
            Node::Signed(number) => *number,
            Node::Unsigned(number) => i128::from(number.cast_signed()),
            Node::Wide(number) => {
                // The crate keeps the low 64 bits if they are the whole number, sign and all.
                let low = u64::try_from(number & u128::from(u64::MAX)).map(u64::cast_signed);
                match low.map(i128::from) {
                    Ok(low) if low.cast_unsigned() == *number => low,
                    _ => number.cast_signed(),
                }
            }
            _ => panic!("cannot serialize maps without string keys to JSON"),
        };
        self.string(&number.to_string());
    }

    /// Writes a node.
    fn node(&mut self, node: &Node) {
        match node {
            Node::Null | Node::NoNumber => self.out.push_str("null"),
            Node::Bool(value) => self.out.push_str(if *value { "true" } else { "false" }),
            Node::Signed(number) => self.out.push_str(&number.to_string()),
            Node::Unsigned(number) => self.out.push_str(&number.to_string()),
            Node::Wide(number) => self.out.push_str(&number.to_string()),
            Node::Float(shown) => {
                self.out.push_str(shown);
                // A whole number keeps a fraction, so that it reads back as a float.
                if !shown.contains('.') {
                    self.out.push_str(".0");
                }
            }
            Node::Char(character) => self.string(&character.to_string()),
            Node::Text(text) => self.string(text),
            Node::Unit(variant) => self.string(variant),
            Node::Inner(inner) => self.node(inner),
            Node::Variant(variant, inner) => self.within('{', '}', 1, |writer, _| {
                writer.string(variant);
                writer.out.push_str(": ");
                writer.node(inner);
            }),
            Node::List(items) => {
                self.within('[', ']', items.len(), |writer, at| writer.node(&items[at]));
            }
            Node::Map(entries) => self.within('{', '}', entries.len(), |writer, at| {
                let (key, value) = &entries[at];
                writer.key(key);
                writer.out.push_str(": ");
                writer.node(value);
            }),
            Node::Fields(fields) => self.within('{', '}', fields.len(), |writer, at| {
                let (key, value) = &fields[at];
                writer.string(key);
                writer.out.push_str(": ");
                writer.node(value);
            }),
        }
    }
}

/// The JSON of `value` as a snapshot holds it.
///
/// # Panics
///
/// If the value cannot be written (its own `Serialize` says so), or if it has a map whose keys
/// are neither strings nor integers.
pub fn to_json<T: Serialize>(value: &T) -> String {
    let node = node(value).expect("the value can be serialized");
    let mut writer = Writer {
        out: String::new(),
        depth: 0,
    };
    writer.node(&node);
    writer.out
}
