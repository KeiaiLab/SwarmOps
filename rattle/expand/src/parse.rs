//! Finds the items that derive a trait the expander writes out, and parses what the derives
//! need of them.
//!
//! The scan walks every token of a file once. It follows inline modules, function bodies and
//! `macro_rules!` bodies, so a derive is found wherever an item can stand; everything that is
//! not such an item is skipped without being understood.

use crate::error::Error;
use crate::lex::{Kind, Token, lex};
use crate::syntax::{
    Attr, AttrKind, ClapAttr, ClapDerive, Data, Field, Fields, Generics, Item, MacroEnum, Param,
    ParamKind, Range, Variant,
};

/// A source file with its tokens and the matching delimiter of each bracket.
pub(crate) struct Source<'a> {
    /// The text.
    pub(crate) src: &'a str,
    /// Its tokens.
    pub(crate) tokens: Vec<Token>,
    /// For a bracket token, the index of its partner; for any other token, its own index.
    partner: Vec<usize>,
}

/// The names that, under a `cfg_attr`, would make a derive or its attributes conditional.
const READERS: [&str; 10] = [
    "serde",
    "schemars",
    "Serialize",
    "Deserialize",
    "JsonSchema",
    "JsonSchema_repr",
    "clap",
    "Parser",
    "Subcommand",
    "ValueEnum",
];

/// What an opening bracket starts, as far as the scan cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    /// The body of an inline module; the index is its opening brace.
    Module(usize),
    /// The body of a `macro_rules!` definition.
    MacroRules,
    /// The input of a macro invocation.
    MacroCall,
    /// Anything else.
    Other,
}

impl<'a> Source<'a> {
    /// Lexes `src` and pairs its brackets.
    pub(crate) fn new(src: &'a str) -> Result<Self, Error> {
        let tokens = lex(src)?;
        let mut partner: Vec<usize> = (0..tokens.len()).collect();
        let mut open: Vec<usize> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            if token.kind != Kind::Punct {
                continue;
            }
            match &src[token.start..token.end] {
                "(" | "[" | "{" => open.push(index),
                closing @ (")" | "]" | "}") => {
                    let Some(opening) = open.pop() else {
                        return Err(Error::at(src, token.start, "unmatched closing bracket"));
                    };
                    let expected = match &src[tokens[opening].start..tokens[opening].end] {
                        "(" => ")",
                        "[" => "]",
                        _ => "}",
                    };
                    if closing != expected {
                        return Err(Error::at(src, token.start, "mismatched closing bracket"));
                    }
                    partner[opening] = index;
                    partner[index] = opening;
                }
                _ => {}
            }
        }
        if let Some(opening) = open.pop() {
            return Err(Error::at(src, tokens[opening].start, "unclosed bracket"));
        }
        Ok(Self {
            src,
            tokens,
            partner,
        })
    }

    /// The text of token `index`, or the empty string past the end.
    pub(crate) fn text(&self, index: usize) -> &'a str {
        self.tokens
            .get(index)
            .map_or("", |token| &self.src[token.start..token.end])
    }

    /// The kind of token `index`, if there is one.
    pub(crate) fn kind(&self, index: usize) -> Option<Kind> {
        self.tokens.get(index).map(|token| token.kind)
    }

    /// Whether token `index` is the punctuation or word `text`.
    pub(crate) fn is(&self, index: usize, text: &str) -> bool {
        self.text(index) == text
    }

    /// The index of the bracket that pairs with the bracket at `index`.
    pub(crate) fn partner(&self, index: usize) -> usize {
        self.partner[index]
    }

    /// The source text the tokens of `range` cover; empty for an empty range.
    pub(crate) fn range_text(&self, range: Range) -> &'a str {
        if range.lo >= range.hi {
            return "";
        }
        &self.src[self.tokens[range.lo].start..self.tokens[range.hi - 1].end]
    }

    /// The byte offset where token `index` starts, or the end of the text.
    pub(crate) fn offset(&self, index: usize) -> usize {
        self.tokens
            .get(index)
            .map_or(self.src.len(), |token| token.start)
    }

    /// An error at token `index`.
    pub(crate) fn error(&self, index: usize, message: impl Into<String>) -> Error {
        Error::at(self.src, self.offset(index), message)
    }

    /// Whether the `>` at `index` is the head of an `->` arrow.
    fn is_arrow_head(&self, index: usize) -> bool {
        index > 0
            && self.is(index - 1, "-")
            && self.tokens[index - 1].end == self.tokens[index].start
    }

    /// Splits the tokens of `range` at the commas that are in no bracket and, when
    /// `angles` is set, in no pair of angle brackets. An empty last part is dropped.
    pub(crate) fn split(&self, range: Range, angles: bool) -> Vec<Range> {
        let mut parts = Vec::new();
        let mut lo = range.lo;
        let mut depth = 0_usize;
        let mut index = range.lo;
        while index < range.hi {
            match self.text(index) {
                "(" | "[" | "{" => index = self.partner(index),
                "<" if angles => depth += 1,
                ">" if angles && !self.is_arrow_head(index) => depth = depth.saturating_sub(1),
                "," if depth == 0 => {
                    parts.push(Range { lo, hi: index });
                    lo = index + 1;
                }
                _ => {}
            }
            index += 1;
        }
        if lo < range.hi {
            parts.push(Range { lo, hi: range.hi });
        }
        parts
    }

    /// The index of the `>` that closes the `<` at `open`.
    pub(crate) fn angle_close(&self, open: usize) -> Result<usize, Error> {
        let mut depth = 0_usize;
        let mut index = open;
        while index < self.tokens.len() {
            match self.text(index) {
                "(" | "[" | "{" => index = self.partner(index),
                "<" => depth += 1,
                ">" if !self.is_arrow_head(index) => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(index);
                    }
                }
                ";" => break,
                _ => {}
            }
            index += 1;
        }
        Err(self.error(open, "unclosed angle bracket"))
    }

    /// What the opening bracket at `index` starts.
    fn context(&self, index: usize) -> Context {
        let before = |back: usize| index.checked_sub(back);
        let ident = |at: Option<usize>| at.is_some_and(|at| self.kind(at) == Some(Kind::Ident));
        let word = |at: Option<usize>, text: &str| at.is_some_and(|at| self.is(at, text));
        if self.is(index, "{") && ident(before(1)) && word(before(2), "mod") {
            return Context::Module(index);
        }
        if ident(before(1)) && word(before(2), "!") && word(before(3), "macro_rules") {
            return Context::MacroRules;
        }
        if word(before(1), "!") && ident(before(2)) {
            let name = before(2).map_or("", |at| self.text(at));
            let keyword = matches!(
                name,
                "if" | "while" | "match" | "return" | "in" | "break" | "else" | "yield"
            );
            if !keyword {
                return Context::MacroCall;
            }
        }
        Context::Other
    }

    /// The outer attributes that start at `index`, and the index after them.
    pub(crate) fn attributes(&self, mut index: usize) -> Result<(Vec<Attr>, usize), Error> {
        let mut attrs = Vec::new();
        loop {
            if self.kind(index) == Some(Kind::OuterDoc) {
                attrs.push(Attr {
                    kind: AttrKind::Doc,
                    start: self.tokens[index].start,
                    end: self.tokens[index].end,
                });
                index += 1;
            } else if self.is(index, "#") && self.is(index + 1, "[") {
                let close = self.partner(index + 1);
                attrs.push(Attr {
                    kind: self.attribute_kind(Range {
                        lo: index + 2,
                        hi: close,
                    })?,
                    start: self.tokens[index].start,
                    end: self.tokens[close].end,
                });
                index = close + 1;
            } else {
                return Ok((attrs, index));
            }
        }
    }

    /// Classifies the attribute whose tokens between the square brackets are `inner`.
    fn attribute_kind(&self, inner: Range) -> Result<AttrKind, Error> {
        let mut at = inner.lo;
        let mut name = "";
        while at < inner.hi {
            if self.kind(at) == Some(Kind::Ident) {
                name = self.text(at);
            } else if !self.is(at, ":") {
                break;
            }
            at += 1;
        }
        let arguments = if at < inner.hi && self.is(at, "(") {
            Range {
                lo: at + 1,
                hi: self.partner(at),
            }
        } else {
            Range { lo: at, hi: at }
        };
        Ok(match name {
            "doc" => AttrKind::Doc,
            "serde" => AttrKind::Serde(arguments),
            "schemars" => AttrKind::Schemars(arguments),
            "arg" => AttrKind::Clap(ClapAttr::Arg, arguments),
            "command" => AttrKind::Clap(ClapAttr::Command, arguments),
            "value" => AttrKind::Clap(ClapAttr::Value, arguments),
            "group" => AttrKind::Clap(ClapAttr::Group, arguments),
            "clap" => AttrKind::Clap(ClapAttr::Clap, arguments),
            "cfg" => AttrKind::Cfg,
            "cfg_attr" => AttrKind::CfgAttr(
                (arguments.lo..arguments.hi).any(|index| READERS.contains(&self.text(index))),
            ),
            "derive" => {
                let mut paths = Vec::new();
                for part in self.split(arguments, true) {
                    let path: String = (part.lo..part.hi).map(|index| self.text(index)).collect();
                    let last = self.text(part.hi - 1);
                    let home = match last {
                        "Serialize" | "Deserialize" => "serde",
                        "JsonSchema" => "schemars",
                        "Parser" | "Args" | "Subcommand" | "ValueEnum" => "clap",
                        _ => "",
                    };
                    let prefix = path.trim_start_matches("::").rsplit_once("::");
                    if !home.is_empty() && prefix.is_some_and(|(prefix, _)| prefix != home) {
                        return Err(self.error(part.lo, format!("unsupported: derive({path})")));
                    }
                    paths.push((path, last.to_owned()));
                }
                AttrKind::Derive(paths)
            }
            other => AttrKind::Other(other.to_owned()),
        })
    }

    /// The index after the visibility that starts at `index`, if one does.
    fn skip_visibility(&self, index: usize) -> usize {
        if !self.is(index, "pub") {
            return index;
        }
        let restricted = self.is(index + 1, "(")
            && matches!(self.text(index + 2), "crate" | "self" | "super" | "in");
        if restricted {
            self.partner(index + 1) + 1
        } else {
            index + 1
        }
    }

    /// Parses the generic parameters at `index`, if any, and returns the index after them.
    fn generic_params(&self, index: usize, generics: &mut Generics) -> Result<usize, Error> {
        if !self.is(index, "<") {
            return Ok(index);
        }
        let close = self.angle_close(index)?;
        let inner = Range {
            lo: index + 1,
            hi: close,
        };
        for part in self.split(inner, true) {
            if self.is(part.lo, "#") {
                return Err(self.error(part.lo, "unsupported: an attribute on a generic parameter"));
            }
            let (kind, name_at) = if self.kind(part.lo) == Some(Kind::Lifetime) {
                (ParamKind::Lifetime, part.lo)
            } else if self.is(part.lo, "const") {
                (ParamKind::Const, part.lo + 1)
            } else {
                (ParamKind::Type, part.lo)
            };
            let mut hi = part.hi;
            let mut depth = 0_usize;
            for at in part.lo..part.hi {
                match self.text(at) {
                    "<" => depth += 1,
                    ">" if !self.is_arrow_head(at) => depth = depth.saturating_sub(1),
                    "=" if depth == 0 => {
                        hi = at;
                        break;
                    }
                    _ => {}
                }
            }
            generics.params.push(Param {
                kind,
                name: self.text(name_at).to_owned(),
                decl: collapse(self.range_text(Range { lo: part.lo, hi })),
            });
        }
        Ok(close + 1)
    }

    /// Parses the where clause at `index`, if any, and returns the index after it.
    fn where_clause(&self, index: usize, generics: &mut Generics) -> usize {
        if !self.is(index, "where") {
            return index;
        }
        let mut end = index + 1;
        while end < self.tokens.len() && !matches!(self.text(end), "{" | ";") {
            end = match self.text(end) {
                "(" | "[" => self.partner(end) + 1,
                _ => end + 1,
            };
        }
        let clause = Range {
            lo: index + 1,
            hi: end,
        };
        for part in self.split(clause, true) {
            generics.predicates.push(collapse(self.range_text(part)));
        }
        end
    }

    /// Parses the fields between the brackets at `open`.
    fn fields(&self, open: usize, named: bool) -> Result<Vec<Field>, Error> {
        let inner = Range {
            lo: open + 1,
            hi: self.partner(open),
        };
        let mut fields = Vec::new();
        for part in self.split(inner, true) {
            let (attrs, after) = self.attributes(part.lo)?;
            let at = self.skip_visibility(after);
            let (name, ty_lo) = if named {
                if self.kind(at) != Some(Kind::Ident) || !self.is(at + 1, ":") {
                    return Err(self.error(at, "unsupported: expected a field name and a colon"));
                }
                (Some(self.text(at).to_owned()), at + 2)
            } else {
                (None, at)
            };
            if ty_lo >= part.hi {
                return Err(self.error(at, "unsupported: a field without a type"));
            }
            if (ty_lo..part.hi).any(|index| self.is(index, "$")) {
                return Err(self.error(ty_lo, "unsupported: a macro metavariable in a field"));
            }
            fields.push(Field {
                name,
                ty: Range {
                    lo: ty_lo,
                    hi: part.hi,
                },
                attrs,
                start: self.offset(part.lo),
            });
        }
        Ok(fields)
    }

    /// Parses the variants between the braces at `open`.
    fn variants(&self, open: usize) -> Result<Vec<Variant>, Error> {
        let close = self.partner(open);
        let mut variants = Vec::new();
        let mut index = open + 1;
        while index < close {
            let start = self.offset(index);
            let (attrs, at) = self.attributes(index)?;
            if self.kind(at) != Some(Kind::Ident) {
                return Err(self.error(at, "unsupported: expected a variant name"));
            }
            let name = self.text(at).to_owned();
            index = at + 1;
            let fields = match self.text(index) {
                "{" => {
                    let fields = Fields::Named(self.fields(index, true)?);
                    index = self.partner(index) + 1;
                    fields
                }
                "(" => {
                    let fields = Fields::Tuple(self.fields(index, false)?);
                    index = self.partner(index) + 1;
                    fields
                }
                _ => Fields::Unit,
            };
            while index < close && !self.is(index, ",") {
                index = match self.text(index) {
                    "(" | "[" | "{" => self.partner(index) + 1,
                    _ => index + 1,
                };
            }
            index += 1;
            variants.push(Variant {
                name,
                fields,
                attrs,
                start,
            });
        }
        Ok(variants)
    }

    /// Parses the struct or enum that follows `attrs` at `index`, outside any macro.
    /// Returns the item's name, generics and body, and the index after the item.
    fn item_body(&self, index: usize) -> Result<(String, Generics, Data, usize), Error> {
        let keyword = self.skip_visibility(index);
        let is_enum = match self.text(keyword) {
            "struct" => false,
            "enum" => true,
            other => {
                let message =
                    format!("unsupported: a serde derive on `{other}`, not a struct or an enum");
                return Err(self.error(keyword, message));
            }
        };
        if self.kind(keyword + 1) != Some(Kind::Ident) {
            return Err(self.error(keyword + 1, "unsupported: expected the item's name"));
        }
        let name = self.text(keyword + 1).to_owned();
        let mut generics = Generics::default();
        let mut at = self.generic_params(keyword + 2, &mut generics)?;
        at = self.where_clause(at, &mut generics);
        let (data, end) = match (is_enum, self.text(at)) {
            (true, "{") => (Data::Enum(self.variants(at)?), self.partner(at) + 1),
            (false, "{") => (
                Data::Struct(Fields::Named(self.fields(at, true)?)),
                self.partner(at) + 1,
            ),
            (false, "(") => {
                let fields = Fields::Tuple(self.fields(at, false)?);
                let after = self.where_clause(self.partner(at) + 1, &mut generics);
                if !self.is(after, ";") {
                    return Err(self.error(after, "unsupported: expected `;` after a tuple struct"));
                }
                (Data::Struct(fields), after + 1)
            }
            (false, ";") => (Data::Struct(Fields::Unit), at + 1),
            _ => return Err(self.error(at, "unsupported: expected the item's body")),
        };
        Ok((name, generics, data, end))
    }

    /// Parses the one enum shape accepted in a `macro_rules!` transcriber; see
    /// [`MacroEnum`]. Returns the enum's name and shape, and the index after the item.
    fn macro_item_body(&self, index: usize) -> Result<(String, Data, usize), Error> {
        const SHAPE: &str = "unsupported: a serde derive in a macro_rules! body on anything but \
            `enum Name { $( … #[serde(rename = $name)] $variant, )+ }`";
        let keyword = self.skip_visibility(index);
        let open = keyword + 2;
        let named = self.kind(keyword + 1) == Some(Kind::Ident) && !self.is(keyword, "$");
        if !self.is(keyword, "enum") || !named || !self.is(open, "{") {
            return Err(self.error(keyword, SHAPE));
        }
        let close = self.partner(open);
        if !self.is(open + 1, "$") || !self.is(open + 2, "(") {
            return Err(self.error(open + 1, SHAPE));
        }
        let group_close = self.partner(open + 2);
        let mut after = group_close + 1;
        if self.is(after, ",") {
            after += 1;
        }
        let repeat = match self.text(after) {
            "+" => '+',
            "*" => '*',
            _ => return Err(self.error(after, SHAPE)),
        };
        if after + 1 != close {
            return Err(self.error(after + 1, SHAPE));
        }
        let mut rename = None;
        let mut variant = None;
        let mut doc = None;
        let mut fixed_doc = false;
        let mut at = open + 3;
        while at < group_close {
            if self.kind(at) == Some(Kind::OuterDoc) {
                fixed_doc = true;
                at += 1;
            } else if self.is(at, "$") && self.is(at + 1, "(") {
                let inner_close = self.partner(at + 1);
                let expected = ["#", "[", "$"];
                let matches = expected
                    .iter()
                    .enumerate()
                    .all(|(offset, text)| self.is(at + 2 + offset, text));
                let closes = self.is(at + 6, "]") && inner_close == at + 7;
                if !matches || !closes || doc.is_some() || !self.is(inner_close + 1, "*") {
                    return Err(self.error(at, SHAPE));
                }
                doc = Some(format!("${}", self.text(at + 5)));
                at = inner_close + 2;
            } else if self.is(at, "#") && self.is(at + 1, "[") {
                let attr_close = self.partner(at + 1);
                if self.is(at + 2, "serde") {
                    let expected = ["(", "rename", "=", "$"];
                    let matches = expected
                        .iter()
                        .enumerate()
                        .all(|(offset, text)| self.is(at + 3 + offset, text));
                    if !matches || attr_close != at + 9 || rename.is_some() {
                        return Err(self.error(at, SHAPE));
                    }
                    rename = Some(format!("${}", self.text(at + 7)));
                }
                at = attr_close + 1;
            } else if self.is(at, "$") && self.kind(at + 1) == Some(Kind::Ident) {
                variant = Some(format!("${}", self.text(at + 1)));
                at += 2;
                if self.is(at, ",") {
                    at += 1;
                }
                if at != group_close {
                    return Err(self.error(at, SHAPE));
                }
            } else {
                return Err(self.error(at, SHAPE));
            }
        }
        let (Some(variant), Some(rename)) = (variant, rename) else {
            return Err(self.error(open + 1, SHAPE));
        };
        let shape = MacroEnum {
            variant,
            rename,
            repeat,
            doc,
            fixed_doc,
        };
        Ok((
            self.text(keyword + 1).to_owned(),
            Data::MacroEnum(shape),
            close + 1,
        ))
    }

    /// Every item of the file that derives `Serialize`, `Deserialize` or `JsonSchema`, in
    /// source order.
    pub(crate) fn items(&self) -> Result<Vec<Item>, Error> {
        let mut items = Vec::new();
        let mut stack: Vec<Context> = Vec::new();
        let mut index = 0;
        while index < self.tokens.len() {
            match self.text(index) {
                "(" | "[" | "{" => {
                    stack.push(self.context(index));
                    index += 1;
                    continue;
                }
                ")" | "]" | "}" => {
                    stack.pop();
                    index += 1;
                    continue;
                }
                _ => {}
            }
            let outer_attribute = self.kind(index) == Some(Kind::OuterDoc)
                || (self.is(index, "#") && self.is(index + 1, "["));
            if !outer_attribute {
                index += 1;
                continue;
            }
            let (attrs, after) = self.attributes(index)?;
            let derives = |name: &str| {
                attrs.iter().any(|attr| match &attr.kind {
                    AttrKind::Derive(paths) => paths.iter().any(|(_, last)| last == name),
                    _ => false,
                })
            };
            let (serialize, deserialize) = (derives("Serialize"), derives("Deserialize"));
            let schema = derives("JsonSchema");
            let mut clap = ClapDerive::ALL
                .into_iter()
                .filter(|derive| derives(derive.name()));
            let (clap, second) = (clap.next(), clap.next());
            if second.is_some() {
                let message = "unsupported: two of clap's derives on one item";
                return Err(self.error(index, message));
            }
            if !serialize && !deserialize && !schema && clap.is_none() {
                if let Some(attr) = attrs
                    .iter()
                    .find(|attr| attr.kind == AttrKind::CfgAttr(true))
                {
                    let message =
                        "unsupported: serde, schemars, clap or their derives under cfg_attr";
                    return Err(Error::at(self.src, attr.start, message));
                }
                index = after;
                continue;
            }
            let in_macro_rules = stack.contains(&Context::MacroRules);
            if !in_macro_rules && stack.contains(&Context::MacroCall) {
                return Err(self.error(
                    index,
                    "unsupported: a derive to expand in a macro invocation",
                ));
            }
            let module = stack.iter().rev().find_map(|context| match context {
                Context::Module(open) => Some(*open),
                _ => None,
            });
            if in_macro_rules && clap.is_some() {
                let message = "unsupported: a derive of clap in a macro_rules! body";
                return Err(self.error(index, message));
            }
            let (name, generics, data, end) = if in_macro_rules {
                let (name, data, end) = self.macro_item_body(after)?;
                (name, Generics::default(), data, end)
            } else {
                self.item_body(after)?
            };
            items.push(Item {
                name,
                generics,
                data,
                attrs,
                serialize,
                deserialize,
                schema,
                clap,
                start: self.offset(index),
                end: self.tokens[end - 1].end,
                module,
            });
            index = end;
        }
        Ok(items)
    }
}

/// `text` with every run of white space as one space.
pub(crate) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(src: &str) -> Vec<Item> {
        let source = Source::new(src).expect("the source lexes");
        source.items().expect("the items parse")
    }

    fn fields(item: &Item) -> &[Field] {
        match &item.data {
            Data::Struct(Fields::Named(fields) | Fields::Tuple(fields)) => fields,
            _ => &[],
        }
    }

    #[test]
    fn only_items_that_derive_a_serde_trait_are_found() {
        let src = "#[derive(Debug)] struct A;\n#[derive(Debug, Serialize)] pub(crate) struct B { a: u8 }\n\
                   #[derive(serde::Serialize, ::serde::Deserialize)] enum C { X }\nstruct D;";
        let found = items(src);
        let names: Vec<&str> = found.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["B", "C"]);
        assert!(found[0].serialize && !found[0].deserialize);
        assert!(found[1].serialize && found[1].deserialize);
        assert!(src[found[0].start..found[0].end].starts_with("#[derive(Debug, Serialize)]"));
        assert!(src[found[0].start..found[0].end].ends_with("{ a: u8 }"));
    }

    #[test]
    fn comments_and_strings_hold_no_items() {
        let src = "// #[derive(Serialize)] struct A { a: u8 }\n/* #[derive(Serialize)] struct B; */\n\
                   const TEXT: &str = \"#[derive(Serialize)] struct C { a: u8 }\";\n\
                   const RAW: &str = r#\"#[derive(Deserialize)] struct D { a: u8 }\"#;";
        assert_eq!(items(src), Vec::<Item>::new());
    }

    #[test]
    fn generics_keep_their_bounds_and_drop_their_defaults() {
        let src = "#[derive(Serialize)] struct W<'a, 'b: 'a, T: Clone + 'a = u8, const N: usize = 4> \
                   where T: Copy, Vec<T>: Default { a: &'a T, b: &'b [u8; N] }";
        let found = items(src);
        let generics = &found[0].generics;
        let kinds: Vec<ParamKind> = generics.params.iter().map(|param| param.kind).collect();
        assert_eq!(
            kinds,
            [
                ParamKind::Lifetime,
                ParamKind::Lifetime,
                ParamKind::Type,
                ParamKind::Const
            ]
        );
        let names: Vec<&str> = generics
            .params
            .iter()
            .map(|param| param.name.as_str())
            .collect();
        assert_eq!(names, ["'a", "'b", "T", "N"]);
        let decls: Vec<&str> = generics
            .params
            .iter()
            .map(|param| param.decl.as_str())
            .collect();
        assert_eq!(decls, ["'a", "'b: 'a", "T: Clone + 'a", "const N: usize"]);
        assert_eq!(generics.predicates, ["T: Copy", "Vec<T>: Default"]);
        assert_eq!(fields(&found[0]).len(), 2);
    }

    #[test]
    fn a_type_ends_at_its_own_comma() {
        let src = "#[derive(Deserialize)] struct A {\n    a: BTreeMap<String, Vec<(u8, u16)>>,\n    \
                   pub b: fn(u8, u8) -> Option<u8>,\n    pub(crate) c: [u8; 4],\n    r#type: Option<Box<A>>\n}";
        let source = Source::new(src).expect("the source lexes");
        let found = source.items().expect("the items parse");
        let types: Vec<&str> = fields(&found[0])
            .iter()
            .map(|field| source.range_text(field.ty))
            .collect();
        assert_eq!(
            types,
            [
                "BTreeMap<String, Vec<(u8, u16)>>",
                "fn(u8, u8) -> Option<u8>",
                "[u8; 4]",
                "Option<Box<A>>"
            ]
        );
        let names: Vec<Option<&str>> = fields(&found[0])
            .iter()
            .map(|field| field.name.as_deref())
            .collect();
        assert_eq!(names, [Some("a"), Some("b"), Some("c"), Some("r#type")]);
    }

    #[test]
    fn attributes_are_told_apart() {
        let src = "/// Doc.\n#[derive(Serialize)]\n#[serde(rename_all = \"camelCase\")]\n#[cfg(unix)]\n\
                   #[cfg_attr(test, derive(Debug))]\n#[cfg_attr(test, serde(default))]\n#[must_use]\n\
                   struct A {\n    /// Doc.\n    #[serde(default, rename = \"b\")]\n    a: u8,\n}";
        let found = items(src);
        let kinds: Vec<&AttrKind> = found[0].attrs.iter().map(|attr| &attr.kind).collect();
        assert!(matches!(
            kinds.as_slice(),
            [
                AttrKind::Doc,
                AttrKind::Derive(_),
                AttrKind::Serde(_),
                AttrKind::Cfg,
                AttrKind::CfgAttr(false),
                AttrKind::CfgAttr(true),
                AttrKind::Other(_),
            ]
        ));
        let field = &fields(&found[0])[0];
        assert!(matches!(
            field
                .attrs
                .iter()
                .map(|attr| &attr.kind)
                .collect::<Vec<_>>()
                .as_slice(),
            [AttrKind::Doc, AttrKind::Serde(_)]
        ));
        let serde = &found[0].attrs[2];
        assert_eq!(
            &src[serde.start..serde.end],
            "#[serde(rename_all = \"camelCase\")]"
        );
    }

    #[test]
    fn variants_come_in_three_shapes() {
        let src = "#[derive(Serialize)] enum E { A, B = 2, C(u8), D(u8, Vec<(u8, u8)>), E { a: u8, b: Option<u8> }, }";
        let found = items(src);
        let Data::Enum(variants) = &found[0].data else {
            panic!("an enum");
        };
        let shapes: Vec<(&str, usize)> = variants
            .iter()
            .map(|variant| match &variant.fields {
                Fields::Unit => ("unit", 0),
                Fields::Tuple(fields) => ("tuple", fields.len()),
                Fields::Named(fields) => ("named", fields.len()),
            })
            .collect();
        assert_eq!(
            shapes,
            [
                ("unit", 0),
                ("unit", 0),
                ("tuple", 1),
                ("tuple", 2),
                ("named", 2)
            ]
        );
    }

    #[test]
    fn an_item_knows_its_inline_module() {
        let src = "#[derive(Serialize)] struct A { a: u8 }\nmod m {\n    #[derive(Serialize)] struct B { a: u8 }\n    \
                   fn f() {\n        #[derive(Serialize)] struct C { a: u8 }\n    }\n    mod n { #[derive(Serialize)] struct D { a: u8 } }\n}";
        let source = Source::new(src).expect("the source lexes");
        let found = source.items().expect("the items parse");
        assert_eq!(found[0].module, None);
        let outer = found[1].module.expect("a module");
        assert_eq!(found[2].module, Some(outer));
        let inner = found[3].module.expect("a module");
        assert!(inner > outer && source.is(inner, "{"));
    }

    #[test]
    fn a_macro_body_gives_its_enum_shape() {
        let src = "macro_rules! codes {\n    ($($variant:ident => $name:literal,)+) => {\n        \
                   #[derive(Debug, Serialize, Deserialize)]\n        pub enum Code {\n            \
                   $(\n                #[serde(rename = $name)]\n                $variant,\n            )+\n        }\n    };\n}";
        let found = items(src);
        let Data::MacroEnum(shape) = &found[0].data else {
            panic!("a macro enum");
        };
        assert_eq!(
            (shape.variant.as_str(), shape.rename.as_str(), shape.repeat),
            ("$variant", "$name", '+')
        );
    }

    #[test]
    fn a_derive_in_a_macro_call_is_refused() {
        let src = "fn f() {}\nwrap! {\n    #[derive(Serialize)]\n    struct A { a: u8 }\n}";
        let source = Source::new(src).expect("the source lexes");
        let error = source
            .items()
            .expect_err("a derive the expander cannot reach");
        assert_eq!(error.line(), Some(3));
    }

    #[test]
    fn brackets_have_to_match() {
        assert!(Source::new("fn f() { (] }").is_err());
        assert!(Source::new("fn f() { ) }").is_err());
        let source = Source::new("fn f(a: [u8; 2]) { g(a) }").expect("the source lexes");
        let open = (0..source.tokens.len())
            .find(|index| source.is(*index, "["))
            .expect("a bracket");
        assert!(source.is(source.partner(open), "]"));
    }

    #[test]
    fn angle_brackets_close_past_arrows_and_shifts() {
        let source = Source::new("X<Vec<Vec<u8>>, fn() -> u8> y").expect("the source lexes");
        let close = source.angle_close(1).expect("the list closes");
        assert!(source.is(close + 1, "y"));
    }
}
