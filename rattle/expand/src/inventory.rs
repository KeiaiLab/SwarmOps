//! Counts the shapes and attributes of the items that derive a trait the expander writes out.
//!
//! The expander supports what the workspace uses and nothing else. This listing shows what
//! that is, so that a maintainer can see at once when a source starts to use a new form.

use std::collections::BTreeMap;

use crate::error::Error;
use crate::lex::Kind;
use crate::parse::Source;
use crate::syntax::{Attr, AttrKind, Data, Field, Fields, Item, ParamKind, Range};

/// Adds one to the count of every fact about the items of `src`.
pub(crate) fn count(src: &str, counts: &mut BTreeMap<String, usize>) -> Result<(), Error> {
    let source = Source::new(src)?;
    for item in source.items()? {
        for fact in facts(&source, &item) {
            *counts.entry(fact).or_insert(0) += 1;
        }
    }
    Ok(())
}

/// The facts about one item, one string each.
fn facts(source: &Source<'_>, item: &Item) -> Vec<String> {
    let mut out = Vec::new();
    let derive = match (item.serialize, item.deserialize) {
        (true, true) => Some("Serialize + Deserialize"),
        (true, false) => Some("Serialize"),
        (false, true) => Some("Deserialize"),
        (false, false) => None,
    };
    out.extend(derive.map(|derive| format!("derive: {derive}")));
    if item.schema {
        out.push("derive: JsonSchema".to_owned());
    }
    if let Some(derive) = item.clap {
        out.push(format!("derive: {}", derive.name()));
    }
    attributes(source, &item.attrs, "container", &mut out);
    let mut generics: Vec<&str> = Vec::new();
    for param in &item.generics.params {
        generics.push(match param.kind {
            ParamKind::Lifetime => "lifetime",
            ParamKind::Type => "type",
            ParamKind::Const => "const",
        });
    }
    if !generics.is_empty() {
        out.push(format!("generics: <{}>", generics.join(", ")));
    }
    if !item.generics.predicates.is_empty() {
        out.push("generics: where clause".to_owned());
    }
    match &item.data {
        Data::Struct(fields) => {
            out.push(format!("shape: {}", shape(fields, "struct")));
            fields_facts(source, fields, "field", &mut out);
        }
        Data::Enum(variants) => {
            let all_unit = variants.iter().all(|v| v.fields == Fields::Unit);
            out.push(if all_unit {
                "shape: enum of unit variants only".to_owned()
            } else {
                "shape: enum with data variants".to_owned()
            });
            for variant in variants {
                out.push(format!("shape: {}", shape(&variant.fields, "variant")));
                attributes(source, &variant.attrs, "variant", &mut out);
                fields_facts(source, &variant.fields, "variant field", &mut out);
            }
        }
        Data::MacroEnum(_) => {
            out.push("shape: enum of unit variants in a macro_rules! repetition".to_owned());
            out.push("serde attribute on variant: rename = $metavariable".to_owned());
        }
    }
    out
}

/// The name of a struct's or variant's shape.
fn shape(fields: &Fields, what: &str) -> String {
    match fields {
        Fields::Named(_) => format!("named {what}"),
        Fields::Tuple(fields) if fields.len() == 1 => format!("newtype {what}"),
        Fields::Tuple(_) => format!("tuple {what}"),
        Fields::Unit => format!("unit {what}"),
    }
}

/// The facts about every field of `fields`.
fn fields_facts(source: &Source<'_>, fields: &Fields, place: &str, out: &mut Vec<String>) {
    let (Fields::Named(fields) | Fields::Tuple(fields)) = fields else {
        return;
    };
    for field in fields {
        attributes(source, &field.attrs, place, out);
        field_type(source, field, out);
    }
}

/// The facts about a field's type that the borrow rules look at.
fn field_type(source: &Source<'_>, field: &Field, out: &mut Vec<String>) {
    let lifetimes = (field.ty.lo..field.ty.hi)
        .filter(|index| source.kind(*index) == Some(Kind::Lifetime))
        .count();
    if lifetimes > 0 {
        let text = source.range_text(field.ty);
        let reference = text.starts_with('&');
        let form = if reference { "a reference" } else { "a path" };
        out.push(format!("field type with a lifetime: {form}"));
    }
}

/// The serde, schemars, cfg and cfg_attr attributes among `attrs`, with string values
/// blanked, and whether a doc comment is among them.
fn attributes(source: &Source<'_>, attrs: &[Attr], place: &str, out: &mut Vec<String>) {
    if attrs.iter().any(|attr| attr.kind == AttrKind::Doc) {
        out.push(format!("doc comment on {place}"));
    }
    for attr in attrs {
        match &attr.kind {
            AttrKind::Serde(arguments) | AttrKind::Schemars(arguments) => {
                let name = if matches!(attr.kind, AttrKind::Serde(_)) {
                    "serde"
                } else {
                    "schemars"
                };
                for part in source.split(*arguments, false) {
                    out.push(format!(
                        "{name} attribute on {place}: {}",
                        blank(source, part)
                    ));
                }
            }
            AttrKind::Clap(kind, arguments) => {
                for part in source.split(*arguments, false) {
                    let key = source.text(part.lo);
                    let form = match source.text(part.lo + 1) {
                        "=" => " = …",
                        "(" => "(…)",
                        _ => "",
                    };
                    let name = kind.name();
                    out.push(format!("clap attribute on {place}: #[{name}({key}{form})]"));
                }
            }
            AttrKind::Cfg => out.push(format!("cfg on {place}")),
            AttrKind::CfgAttr(serde) => {
                let what = if *serde { " naming serde" } else { "" };
                out.push(format!("cfg_attr{what} on {place}"));
            }
            AttrKind::Doc | AttrKind::Derive(_) | AttrKind::Other(_) => {}
        }
    }
}

/// The tokens of `range` joined by spaces, each string literal replaced by `"…"`.
fn blank(source: &Source<'_>, range: Range) -> String {
    let words: Vec<&str> = (range.lo..range.hi)
        .map(|index| {
            if source.kind(index) == Some(Kind::Str) {
                "\"…\""
            } else {
                source.text(index)
            }
        })
        .collect();
    words.join(" ")
}
