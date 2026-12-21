//! Rewrites one source file: takes the derives out and puts the impls in.
//!
//! Every change is an edit of a byte range of the input, so whatever the expander does not
//! touch comes out as it went in.

use std::collections::{BTreeMap, BTreeSet};

use crate::clap;
use crate::de;
use crate::emit::Code;
use crate::error::Error;
use crate::generate::{self, Target};
use crate::imports;
use crate::lex::Kind;
use crate::model::{self, Body};
use crate::parse::{Source, collapse};
use crate::schema;
use crate::support::{self, CLAP_MODULE, MODULE, Piece, SCHEMA_MODULE};
use crate::syntax::{Attr, AttrKind, Data, Fields, Item, Variant};

/// The widest line rustfmt writes.
const MAX_WIDTH: usize = 100;
/// The widest body of a variant with named fields that rustfmt keeps on one line.
const VARIANT_WIDTH: usize = 35;
/// The longest function body, in lines, that `clippy::too_many_lines` accepts.
const MAX_BODY: usize = 100;
/// The constants an expanded item's block defines; an index may follow each.
const CONSTANTS: [&str; 7] = [
    "EXPECTING",
    "ELEMENTS",
    "FIELDS",
    "FIELD",
    "VARIANTS",
    "VARIANT",
    "UNITS",
];
/// The constant that holds an item's doc comment, and the start of the name of each constant
/// that holds the doc comment of a field or a variant.
const DOC_CONSTANT: &str = "DOC";

/// One replacement: the bytes from `start` up to `end` become `text`.
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

/// The offset of the start of the line that holds `offset`.
fn line_start(src: &str, offset: usize) -> usize {
    src[..offset].rfind('\n').map_or(0, |newline| newline + 1)
}

/// The white space that starts the line holding `offset`, as a number of columns.
fn indent_at(src: &str, offset: usize) -> usize {
    let line = &src[line_start(src, offset)..];
    line.len() - line.trim_start_matches(' ').len()
}

/// The edit that takes the bytes from `start` to `end` out, with the whole line if nothing
/// else stands on it, and otherwise with the spaces that follow.
fn removal(src: &str, start: usize, end: usize) -> Edit {
    let begin = line_start(src, start);
    let rest = &src[end..];
    let line_end = rest
        .find('\n')
        .map_or(src.len(), |newline| end + newline + 1);
    let alone = src[begin..start].trim().is_empty() && src[end..line_end].trim().is_empty();
    let (start, end) = if alone {
        (begin, line_end)
    } else {
        (start, end + rest.len() - rest.trim_start_matches(' ').len())
    };
    Edit {
        start,
        end,
        text: String::new(),
    }
}

/// Whether the derive path `last` names one of the derives the expander writes out.
fn is_expanded_derive(last: &str) -> bool {
    let clap = matches!(last, "Parser" | "Args" | "Subcommand" | "ValueEnum");
    clap || matches!(last, "Serialize" | "Deserialize" | "JsonSchema")
}

/// The edits that take the expanded derives out of the item's `#[derive]` attributes.
fn derive_edits(src: &str, attrs: &[Attr], edits: &mut Vec<Edit>) {
    for attr in attrs {
        let AttrKind::Derive(paths) = &attr.kind else {
            continue;
        };
        let kept: Vec<&str> = paths
            .iter()
            .filter(|(_, last)| !is_expanded_derive(last))
            .map(|(path, _)| path.as_str())
            .collect();
        if kept.len() == paths.len() {
            continue;
        }
        if kept.is_empty() {
            edits.push(removal(src, attr.start, attr.end));
            continue;
        }
        let indent = attr.start - line_start(src, attr.start);
        let mut text = format!("#[derive({})]", kept.join(", "));
        if indent + text.len() > MAX_WIDTH {
            let pad = " ".repeat(indent);
            let paths: Vec<String> = kept
                .iter()
                .map(|path| format!("{pad}    {path},\n"))
                .collect();
            text = format!("#[derive(\n{}{pad})]", paths.concat());
        }
        edits.push(Edit {
            start: attr.start,
            end: attr.end,
            text,
        });
    }
}

/// The token indices that lie inside the item.
fn tokens_of(source: &Source<'_>, item: &Item) -> std::ops::Range<usize> {
    let first = source
        .tokens
        .partition_point(|token| token.start < item.start);
    let last = source.tokens.partition_point(|token| token.end <= item.end);
    first..last
}

/// The edit that puts the named fields of `variant` on one line, if that is where rustfmt puts
/// them once the attributes in `removed` are gone: no field keeps an attribute or a comment,
/// and the fields are no wider than rustfmt keeps the body of a variant together.
fn variant_edit(
    source: &Source<'_>,
    variant: &Variant,
    removed: &[std::ops::Range<usize>],
) -> Option<Edit> {
    let Fields::Named(fields) = &variant.fields else {
        return None;
    };
    let first = fields.first()?;
    let open = source
        .tokens
        .partition_point(|token| token.start < first.start)
        .checked_sub(1)?;
    let close = source.partner(open);
    let (start, end) = (source.offset(open), source.tokens[close].end);
    let gone = |attr: &Attr| removed.iter().any(|range| range.start == attr.start);
    let touched = removed
        .iter()
        .any(|range| start < range.start && range.end < end);
    let bare = fields.iter().all(|field| field.attrs.iter().all(gone));
    let comments = (open..close).any(|index| {
        let gap = &source.src[source.tokens[index].end..source.offset(index + 1)];
        !gap.trim().is_empty()
    });
    if !touched || !bare || comments {
        return None;
    }
    let body: Vec<String> = fields
        .iter()
        .map(|field| {
            let name = field.name.as_deref().unwrap_or_default();
            format!("{name}: {}", collapse(source.range_text(field.ty)))
        })
        .collect();
    let body = body.join(", ");
    let lead = start - line_start(source.src, start);
    let fits = lead + body.len() + 5 <= MAX_WIDTH;
    (body.len() <= VARIANT_WIDTH && fits).then(|| Edit {
        start,
        end,
        text: format!("{{ {body} }}"),
    })
}

/// The edits that take every `#[serde(…)]` and `#[schemars(…)]` attribute out of the item,
/// and the attributes of clap out of an item that has one of its derives. A variant whose
/// fields rustfmt then puts on one line is rewritten whole.
fn attr_edits(source: &Source<'_>, item: &Item, edits: &mut Vec<Edit>) {
    let mut removed = Vec::new();
    for index in tokens_of(source, item) {
        let name = source.text(index + 2);
        let clap = item.clap.is_some() && matches!(name, "arg" | "command" | "value");
        let opens = source.is(index, "#")
            && source.is(index + 1, "[")
            && (clap || matches!(name, "serde" | "schemars"));
        if opens && source.is(index + 3, "(") {
            let close = source.partner(index + 1);
            removed.push(source.offset(index)..source.tokens[close].end);
        }
    }
    let variants: &[Variant] = match &item.data {
        Data::Enum(variants) => variants,
        _ => &[],
    };
    let whole: Vec<Edit> = variants
        .iter()
        .filter_map(|variant| variant_edit(source, variant, &removed))
        .collect();
    for edit in whole {
        removed.retain(|range| !(edit.start < range.start && range.end < edit.end));
        edits.push(edit);
    }
    for range in removed {
        edits.push(removal(source.src, range.start, range.end));
    }
}

/// Refuses an item that uses a name its generated block defines.
fn check_names(source: &Source<'_>, item: &Item) -> Result<(), Error> {
    for index in tokens_of(source, item) {
        if source.kind(index) != Some(Kind::Ident) {
            continue;
        }
        let text = source.text(index);
        let constant = CONSTANTS.iter().any(|name| {
            text.strip_prefix(name)
                .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()))
        });
        let doc = text
            .strip_prefix(DOC_CONSTANT)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'));
        if constant || doc || text.starts_with("__") {
            let message = format!("unsupported: the name `{text}`, which generated code defines");
            return Err(source.error(index, message));
        }
    }
    Ok(())
}

/// Refuses generated code with a function longer than clippy accepts.
fn check_lengths(source: &Source<'_>, item: &Item, block: &str) -> Result<(), Error> {
    let lines: Vec<&str> = block.lines().collect();
    for (at, line) in lines.iter().enumerate() {
        let body = line.trim_start();
        if !body.starts_with("fn ") {
            continue;
        }
        let pad = &line[..line.len() - body.len()];
        let close = format!("{pad}}}");
        let Some(open) = lines[at..]
            .iter()
            .position(|line| line.ends_with('{') && line.starts_with(pad))
        else {
            continue;
        };
        let length = lines[at + open + 1..]
            .iter()
            .take_while(|line| **line != close)
            .filter(|line| !line.trim().is_empty())
            .count();
        if length > MAX_BODY {
            let message = format!(
                "unsupported: {} has so many fields or variants that a generated function is \
                 {length} lines long, more than clippy::too_many_lines accepts",
                item.name
            );
            return Err(Error::at(source.src, item.start, message));
        }
    }
    Ok(())
}

/// Writes the serde and schemars impls of one item into its block.
fn serde_block(target: &mut Target<'_, '_>, code: &mut Code) -> Result<(), Error> {
    let item = target.item;
    let serde = item.serialize || item.deserialize;
    if let Body::MacroEnum(shape) = &target.model.body {
        de::macro_enum(target, shape, code);
        if item.schema {
            if serde {
                code.blank();
            }
            schema::macro_enum(target, shape, code)?;
        }
        return Ok(());
    }
    if item.serialize {
        generate::serialize(target, code)?;
    }
    if item.serialize && item.deserialize {
        code.blank();
    }
    if item.deserialize {
        de::deserialize(target, code)?;
    }
    if item.schema {
        if serde {
            code.blank();
        }
        schema::json_schema(target, code)?;
    }
    Ok(())
}

/// Writes the block that holds the impls of one item, and notes the helpers they call.
fn block(source: &Source<'_>, item: &Item, needs: &mut BTreeSet<Piece>) -> Result<String, Error> {
    check_names(source, item)?;
    let mut code = Code::new(indent_at(source.src, item.start));
    let cfgs = item.attrs.iter().filter(|attr| attr.kind == AttrKind::Cfg);
    for cfg in cfgs {
        code.line(&collapse(&source.src[cfg.start..cfg.end]));
    }
    code.open("const _: () = {");
    let others = item.serialize || item.deserialize || item.schema;
    if others {
        let model = model::resolve(source, item)?;
        let mut target = Target {
            source,
            item,
            model: &model,
            needs: BTreeSet::new(),
        };
        serde_block(&mut target, &mut code)?;
        needs.append(&mut target.needs);
    }
    if let Some(derive) = item.clap {
        if others {
            code.blank();
        }
        clap::implement(source, item, derive, &mut code, needs)?;
    }
    code.close("};");
    let text = code.finish();
    check_lengths(source, item, &text)?;
    Ok(text)
}

/// Where the helper module of a module goes: the offset, and the column it starts at. It
/// goes before a `#[cfg(test)]` module, which clippy wants last, and otherwise at the end.
fn support_place(source: &Source<'_>, module: Option<usize>) -> Result<(usize, usize), Error> {
    let src = source.src;
    let (first, last, end, base) = match module {
        None => (0, source.tokens.len(), src.len(), 0),
        Some(open) => {
            let close = source.partner(open);
            let end = line_start(src, source.offset(close));
            (
                open + 1,
                close,
                end,
                indent_at(src, source.offset(close)) + 4,
            )
        }
    };
    let mut index = first;
    while index < last {
        let attribute = source.kind(index) == Some(Kind::OuterDoc)
            || (source.is(index, "#") && source.is(index + 1, "["));
        if attribute {
            let (attrs, mut after) = source.attributes(index)?;
            if source.is(after, "pub") {
                after += 1;
                if source.is(after, "(") {
                    after = source.partner(after) + 1;
                }
            }
            let tests = attrs.iter().any(|attr| {
                attr.kind == AttrKind::Cfg && collapse(&src[attr.start..attr.end]) == "#[cfg(test)]"
            });
            if tests && source.is(after, "mod") && source.is(after + 2, "{") {
                return Ok((line_start(src, source.offset(index)), base));
            }
            index = after;
        } else if matches!(source.text(index), "(" | "[" | "{") {
            index = source.partner(index) + 1;
        } else {
            index += 1;
        }
    }
    Ok((end, base))
}

/// Applies the edits, which must not overlap, to `src`.
fn apply(src: &str, mut edits: Vec<Edit>) -> Result<String, Error> {
    edits.sort_by_key(|edit| edit.start);
    let mut out = String::with_capacity(src.len() * 2);
    let mut at = 0;
    for edit in edits {
        if edit.start < at {
            return Err(Error::at(
                src,
                edit.start,
                "internal error: two edits overlap",
            ));
        }
        out.push_str(&src[at..edit.start]);
        out.push_str(&edit.text);
        at = edit.end;
    }
    out.push_str(&src[at..]);
    Ok(out)
}

/// Expands every derive of `src` that the expander writes out; a source without one comes
/// back unchanged.
pub(crate) fn expand(src: &str) -> Result<String, Error> {
    let source = Source::new(src)?;
    let items = source.items()?;
    if items.is_empty() {
        return Ok(src.to_owned());
    }
    let taken = (0..source.tokens.len())
        .find(|index| matches!(source.text(*index), MODULE | SCHEMA_MODULE | CLAP_MODULE));
    if let Some(index) = taken {
        let name = source.text(index);
        let message = format!("unsupported: the name `{name}`, which generated code defines");
        return Err(source.error(index, message));
    }
    let mut edits = Vec::new();
    let derives: Vec<std::ops::Range<usize>> = items
        .iter()
        .flat_map(|item| &item.attrs)
        .filter(|attr| matches!(attr.kind, AttrKind::Derive(_)))
        .map(|attr| attr.start..attr.end)
        .collect();
    for (bytes, text) in imports::changes(&source, &derives) {
        edits.push(Edit {
            start: bytes.start,
            end: bytes.end,
            text,
        });
    }
    let mut needs: BTreeMap<Option<usize>, BTreeSet<Piece>> = BTreeMap::new();
    for item in &items {
        derive_edits(src, &item.attrs, &mut edits);
        attr_edits(&source, item, &mut edits);
        let text = block(&source, item, needs.entry(item.module).or_default())?;
        edits.push(Edit {
            start: item.end,
            end: item.end,
            text: format!("\n\n{}", text.trim_end()),
        });
    }
    for (module, pieces) in needs {
        if pieces.is_empty() {
            continue;
        }
        let (offset, base) = support_place(&source, module)?;
        let text = support::modules(&pieces, base);
        let at_end = offset == src.len() && module.is_none();
        let text = match (at_end, src.ends_with('\n')) {
            (true, true) => format!("\n{text}"),
            (true, false) => format!("\n\n{text}"),
            (false, _) if module.is_some() && src[..offset].ends_with("{\n") => format!("{text}\n"),
            (false, _) => {
                let closes = src[offset..].trim_start().starts_with('}');
                if closes {
                    format!("\n{text}")
                } else {
                    format!("{text}\n")
                }
            }
        };
        edits.push(Edit {
            start: offset,
            end: offset,
            text,
        });
    }
    apply(src, edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line and the message of the refusal of `src`.
    fn refusal(src: &str) -> (Option<usize>, String) {
        let error = expand(src).expect_err("a refusal");
        (error.line(), error.message().to_owned())
    }

    #[test]
    fn a_source_without_serde_derives_is_unchanged() {
        let src = "#[derive(Debug)]\nstruct A;\n// #[derive(Serialize)]\nfn f() {}\n";
        assert_eq!(expand(src).expect("nothing to do"), src);
    }

    #[test]
    fn other_derives_and_their_attributes_stay() {
        let src = "#[derive(Debug, Serialize, Clone)]\n#[serde(rename_all = \"camelCase\")]\nstruct A {\n    \
                   #[serde(default)]\n    one_two: u8,\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.starts_with(
            "#[derive(Debug, Clone)]\nstruct A {\n    one_two: u8,\n}\n\nconst _: () = {\n"
        ));
        assert!(out.contains("state.serialize_field(\"oneTwo\", &self.one_two)?;"));
        let schema = src.replace("Clone", "JsonSchema");
        let out = expand(&schema).expect("it expands");
        assert!(
            out.starts_with(
                "#[derive(Debug)]\nstruct A {\n    one_two: u8,\n}\n\nconst _: () = {\n"
            )
        );
        assert!(out.contains("    impl ::schemars::JsonSchema for A {\n"));
    }

    #[test]
    fn a_lone_derive_goes_with_its_line() {
        let src = "/// Doc.\n#[derive(Deserialize)]\n#[serde(deny_unknown_fields)]\npub struct A {\n    a: u8,\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.starts_with("/// Doc.\npub struct A {\n    a: u8,\n}\n\nconst _: () = {\n"));
        assert!(out.contains("__serde_support::FieldKey(FIELDS, true)"));
        assert!(out.contains("\nmod __serde_support {\n"));
    }

    #[test]
    fn the_support_module_stands_before_the_tests() {
        let src = "#[derive(Deserialize)]\nstruct A {\n    a: u8,\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n";
        let out = expand(src).expect("it expands");
        let support = out.find("mod __serde_support {").expect("the module");
        let tests = out.find("#[cfg(test)]\nmod tests {").expect("the tests");
        assert!(support < tests);
        assert!(out.ends_with("mod tests {\n    #[test]\n    fn t() {}\n}\n"));
    }

    #[test]
    fn an_inline_module_gets_its_own_support() {
        let src = "mod a {\n    #[derive(Serialize)]\n    pub struct A {\n        #[serde(skip_serializing_if = \"Option::is_none\")]\n        \
                   a: Option<u8>,\n    }\n}\n\n#[derive(Serialize)]\nstruct B {\n    b: u8,\n}\n";
        let out = expand(src).expect("it expands");
        assert_eq!(out.matches("mod __serde_support {").count(), 1);
        assert!(out.contains("\n    mod __serde_support {\n"));
    }

    #[test]
    fn expanding_twice_changes_nothing_more() {
        let src = "use serde::{Deserialize, Serialize};\n\n#[derive(Serialize, Deserialize)]\n#[serde(tag = \"kind\", rename_all = \"snake_case\")]\n\
                   enum E {\n    A,\n    B { x: u8 },\n}\n";
        let once = expand(src).expect("it expands");
        assert_eq!(expand(src).expect("it expands again"), once);
        assert_eq!(expand(&once).expect("the output expands"), once);
        assert!(!once.contains("use serde::{Deserialize, Serialize};"));
    }

    #[test]
    fn a_tag_is_written_as_a_reference_to_its_string() {
        let src = "#[derive(Serialize)]\n#[serde(tag = \"kind\", rename_all = \"snake_case\")]\n\
                   enum E {\n    A,\n    B { x: u8 },\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.contains("state.serialize_field(\"kind\", &\"a\")?;"));
        assert!(out.contains("state.serialize_field(\"kind\", &\"b\")?;"));
        assert!(!out.contains("(\"kind\", \""));
    }

    #[test]
    fn a_tuple_struct_is_written_as_serde_writes_it() {
        let src = "#[derive(Serialize, Deserialize)]\nstruct P(u8, String);\n\n\
                   #[derive(Serialize, Deserialize)]\nstruct N(u64);\n";
        let out = expand(src).expect("it expands");
        for line in [
            "let mut state = serializer.serialize_tuple_struct(\"P\", 2)?;",
            "state.serialize_field(&self.1)?;",
            "const ELEMENTS: &str = \"tuple struct P with 2 elements\";",
            "let field1 = __serde_support::element(&mut seq, 1, ELEMENTS)?;",
            "Ok(P(field0, field1))",
            "deserializer.deserialize_tuple_struct(\"P\", 2, __Visitor)",
            "serializer.serialize_newtype_struct(\"N\", &self.0)",
            "::serde::Deserialize::deserialize(deserializer).map(N)",
            "deserializer.deserialize_newtype_struct(\"N\", __Visitor)",
        ] {
            assert!(out.contains(line), "{line}\n{out}");
        }
        assert!(!out.contains("visit_map"), "a tuple struct reads no map");
        assert_eq!(expand(&out).expect("the output expands"), out);
    }

    #[test]
    fn unsupported_shapes_are_refused_by_line() {
        let cases = [
            (
                "#[derive(Serialize)]\nstruct A(#[serde(default)] u8, u8);",
                2,
                "of a tuple",
            ),
            (
                "#[derive(Serialize)]\n#[serde(rename_all = \"lowercase\")]\nstruct A(u8, u8);",
                1,
                "tuple struct",
            ),
            (
                "#[derive(Serialize)]\nstruct A();",
                1,
                "tuple struct without fields",
            ),
            ("#[derive(Serialize)]\nstruct A;", 1, "unit struct"),
            (
                "\n#[derive(Serialize)]\nstruct A<T> where T: Copy { a: T }",
                2,
                "where clause",
            ),
            (
                "#[derive(Serialize)]\nstruct A<const N: usize> { a: [u8; N] }",
                1,
                "const parameter",
            ),
            (
                "#[derive(Serialize)]\nenum E<T> { A(T) }",
                1,
                "generic enum",
            ),
            (
                "#[derive(Serialize)]\nenum E {\n    A,\n    B(u8, u8),\n}",
                4,
                "tuple variant",
            ),
            ("#[derive(Serialize)]\nenum E {}", 1, "without variants"),
            (
                "#[derive(Serialize)]\n#[serde(untagged)]\nenum E { A }",
                2,
                "untagged",
            ),
            (
                "#[derive(Serialize)]\nstruct A {\n    #[serde(skip)]\n    a: u8,\n}",
                3,
                "skip",
            ),
            (
                "#[derive(Serialize)]\n#[serde(rename_all = \"UPPERCASE\", rename_all = \"x\")]\nstruct A { a: u8 }",
                2,
                "rename_all",
            ),
            (
                "#[derive(Serialize)]\n#[cfg_attr(test, serde(default))]\nstruct A { a: u8 }",
                2,
                "cfg_attr",
            ),
            (
                "#[derive(Serialize)]\nstruct A {\n    #[cfg(unix)]\n    a: u8,\n}",
                3,
                "cfg",
            ),
            (
                "#[derive(Deserialize)]\nstruct A {\n    #[serde(flatten)]\n    a: Option<B>,\n}",
                4,
                "flatten",
            ),
            (
                "#[derive(Deserialize)]\n#[serde(deny_unknown_fields)]\nstruct A {\n    #[serde(flatten)]\n    a: B,\n}",
                5,
                "flatten",
            ),
            (
                "#[derive(Serialize)]\nstruct A {\n    __a: u8,\n}",
                3,
                "__a",
            ),
            (
                "#[derive(Serialize)]\nstruct A {\n    a: FIELDS,\n}",
                3,
                "FIELDS",
            ),
            (
                "mod __serde_support {}\n#[derive(Serialize)]\nstruct A { a: u8 }",
                1,
                "__serde_support",
            ),
        ];
        for (src, line, word) in cases {
            let (at, message) = refusal(src);
            assert_eq!(at, Some(line), "{src}: {message}");
            assert!(
                message.starts_with("unsupported: ") && message.contains(word),
                "{src}: {message}"
            );
        }
    }

    #[test]
    fn a_schema_derive_becomes_an_impl_and_its_attributes_go() {
        let src = "use schemars::JsonSchema;\nuse serde::Serialize;\n\n/// A thing.\n#[derive(Serialize, JsonSchema, Debug)]\n\
                   #[serde(rename_all = \"camelCase\")]\npub struct Thing {\n    /// How many: at least 1.\n    \
                   #[serde(default = \"one\")]\n    #[schemars(range(min = 1, max = MOST))]\n    pub how_many: u32,\n    \
                   #[serde(skip_serializing_if = \"Option::is_none\")]\n    pub note: Option<String>,\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.starts_with("/// A thing.\n#[derive(Debug)]\npub struct Thing {\n    /// How many: at least 1.\n    pub how_many: u32,\n    pub note: Option<String>,\n}\n"));
        for line in [
            "    const DOC: &str = \"A thing.\";\n    const DOC_HOW_MANY: &str = \"How many: at least 1.\";\n",
            "    impl ::schemars::JsonSchema for Thing {\n",
            "            ::std::borrow::Cow::Borrowed(concat!(module_path!(), \"::Thing\"))\n",
            "            let mut field = generator.subschema_for::<u32>();\n",
            "            __schemars_support::validate(&mut field, \"number\", \"minimum\", 1);\n",
            "            __schemars_support::validate(&mut field, \"number\", \"maximum\", MOST);\n",
            "            __schemars_support::default(&mut field, one());\n",
            "            __schemars_support::insert(&mut schema, \"howMany\", reading, field);\n",
            "            let field = generator.subschema_for::<Option<String>>();\n",
            "            __schemars_support::insert_skipped::<Option<String>>(\n                &mut schema,\n                \"note\",\n                reading,\n                field,\n            );\n",
            "            __schemars_support::describe(&mut schema, DOC);\n            schema\n",
            "\nmod __schemars_support {\n",
        ] {
            assert!(out.contains(line), "{line} is not in:\n{out}");
        }
        assert!(!out.contains("use schemars::JsonSchema;") && !out.contains("#[serde("));
        assert_eq!(expand(&out).expect("the output expands"), out);
    }

    #[test]
    fn the_variants_of_an_enum_are_sorted_as_the_derive_sorts_them() {
        let src = "#[derive(JsonSchema)]\n#[serde(rename_all = \"snake_case\")]\nenum E {\n    Plain,\n    /// Said.\n    \
                   Documented,\n    Holds(u8),\n}\n";
        let out = expand(src).expect("it expands");
        for line in [
            "    const UNITS: &[&str] = &[\"plain\"];\n",
            "            let holds_schema = __schemars_support::tagged(\"holds\", generator.subschema_for::<u8>());\n",
            "                __schemars_support::strings(UNITS),\n                __schemars_support::unit(\"documented\", DOC_DOCUMENTED),\n                holds_schema,\n",
            "            __schemars_support::one_of(variants)\n",
        ] {
            assert!(out.contains(line), "{line} is not in:\n{out}");
        }
        let all =
            expand("#[derive(JsonSchema)]\nenum E {\n    A,\n    B,\n}\n").expect("it expands");
        assert!(all.contains("fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {\n            __schemars_support::strings(UNITS)\n"));
    }

    #[test]
    fn a_transparent_struct_takes_the_schema_of_its_field() {
        let bare = expand("#[derive(JsonSchema)]\n#[serde(transparent)]\nstruct A(Vec<u8>);\n")
            .expect("it expands");
        assert!(bare.contains("            <Vec<u8> as ::schemars::JsonSchema>::schema_id()\n"));
        assert!(!bare.contains("__schemars_support"));
        let described =
            expand("/// Said.\n#[derive(JsonSchema)]\n#[serde(transparent)]\nstruct A(Vec<u8>);\n")
                .expect("it expands");
        assert!(
            described
                .contains("            let mut schema = generator.subschema_for::<Vec<u8>>();\n")
        );
        assert!(described.contains("::Borrowed(\"A\")"));
    }

    #[test]
    fn a_struct_with_many_fields_is_built_in_parts() {
        let fields: Vec<String> = (0..40)
            .map(|n| format!("    /// Field {n}.\n    f{n}: u8,\n"))
            .collect();
        let fields = fields.concat();
        let out = expand(&format!(
            "#[derive(JsonSchema)]\nstruct Wide {{\n{fields}}}\n"
        ))
        .expect("it expands");
        assert!(out.contains("    fn properties1(generator: &mut ::schemars::SchemaGenerator, schema: &mut ::schemars::Schema) {\n"));
        assert!(out.contains("            properties2(generator, &mut schema);\n"));
        assert!(out.contains(
            "        __schemars_support::insert_plain::<u8>(schema, \"f39\", reading, field);\n"
        ));
    }

    #[test]
    fn unsupported_schema_forms_are_refused_by_line() {
        let cases = [
            (
                "#[derive(JsonSchema)]\nstruct A {\n    #[serde(flatten)]\n    a: B,\n}",
                3,
                "flatten",
            ),
            (
                "/// # Title\n/// Text.\n#[derive(JsonSchema)]\nstruct A { a: u8 }",
                1,
                "heading",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A {\n    #[doc = \"x\"]\n    a: u8,\n}",
                3,
                "doc attribute",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A {\n    #[schemars(required)]\n    a: Option<u8>,\n}",
                3,
                "required",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A {\n    #[schemars(range(min = \"X\"))]\n    a: u8,\n}",
                3,
                "range",
            ),
            (
                "#[derive(JsonSchema)]\n#[schemars(inline)]\nstruct A { a: u8 }",
                2,
                "inline",
            ),
            (
                "#[derive(JsonSchema)]\n#[schemars(rename = \"A{T}\")]\nstruct A<T> { a: T }",
                2,
                "rename",
            ),
            (
                "#[derive(JsonSchema)]\n#[serde(tag = \"kind\")]\nenum E { A }",
                1,
                "internally tagged",
            ),
            (
                "#[derive(JsonSchema)]\n#[serde(deny_unknown_fields)]\nstruct A { a: u8 }",
                1,
                "deny_unknown_fields",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A<'a> { a: &'a str }",
                1,
                "lifetime",
            ),
            (
                "#[derive(JsonSchema)]\n#[serde(transparent)]\nstruct A(Option<u8>);",
                1,
                "Option",
            ),
            (
                "#[derive(JsonSchema)]\nenum E {\n    #[schemars(title = \"x\")]\n    A,\n}",
                3,
                "title",
            ),
            (
                "#[derive(JsonSchema)]\nenum E {\n    A(\n        /// Said.\n        u8,\n    ),\n}",
                4,
                "doc comment",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A {\n    #[validate(length(min = 1))]\n    a: String,\n}",
                3,
                "validate",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A {\n    a: DOC_B,\n}",
                3,
                "DOC_B",
            ),
            (
                "#[derive(JsonSchema)]\nstruct A {\n    #[serde(default = \"schema::value\")]\n    a: u8,\n}",
                1,
                "schema::value",
            ),
            (
                "#[derive(other::JsonSchema)]\nstruct A { a: u8 }",
                1,
                "derive",
            ),
            (
                "mod __schemars_support {}\n#[derive(JsonSchema)]\nstruct A { a: u8 }",
                1,
                "__schemars_support",
            ),
        ];
        for (src, line, word) in cases {
            let (at, message) = refusal(src);
            assert_eq!(at, Some(line), "{src}: {message}");
            assert!(
                message.starts_with("unsupported: ") && message.contains(word),
                "{src}: {message}"
            );
        }
    }

    #[test]
    fn the_enum_of_a_macro_hands_its_doc_comments_to_the_schema() {
        let src = "macro_rules! codes {\n    ($($(#[$doc:meta])* $variant:ident => $code:literal;)+) => {\n        /// A code.\n        \
                   #[derive(Serialize, JsonSchema)]\n        pub enum Code {\n            $($(#[$doc])* #[serde(rename = $code)] $variant,)+\n        }\n    };\n}\n";
        let out = expand(src).expect("it expands");
        assert!(
            out.contains(
                "__schemars_support::listed(&[$(($code, &[$(stringify!($doc)),*])),+]);\n"
            )
        );
        assert!(out.contains("            const DOC: &str = \"A code.\";\n"));
        assert!(out.contains("        #[derive()]\n") || !out.contains("derive("));
    }
}
