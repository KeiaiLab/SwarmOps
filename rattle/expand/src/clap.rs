//! Writes the impls of clap's derives: `Parser`, `Args`, `Subcommand` and `ValueEnum`.
//!
//! An impl makes the calls of clap's builder API that the derive makes, in the same order, so
//! the command it builds and the values it reads back are the derive's: the ids, the names in
//! kebab case, the value names, the help taken from the doc comments, the action and the
//! value parser each field's type asks for, and the group every struct of arguments is.
//!
//! What the derive does at compile time the expander does when it runs: it reads the doc
//! comments and names the arguments. A long text goes into a constant of the item's block,
//! and a command with many arguments is built by several functions, so that no line and no
//! function is longer than rustfmt and clippy accept.
//!
//! This file follows the sources of clap_derive (MIT OR Apache-2.0), and its naming rules
//! those of heck (MIT OR Apache-2.0); see `NOTICE.md`.

use std::collections::BTreeSet;

use crate::emit::{Code, Link, quote};
use crate::error::Error;
use crate::lex::Kind;
use crate::model::unquote;
use crate::parse::{Source, collapse};
use crate::support::Piece;
use crate::syntax::{
    Attr, AttrKind, ClapAttr, ClapDerive, Data, Field, Fields, Item, Range, Variant,
};

/// The most lines of statements one generated function gets before the rest goes into the
/// next; with the lines around them this stays under what `clippy::too_many_lines` accepts.
const BODY: usize = 80;
/// The type a generated function that can fail returns, up to its parameters.
const RESULT: &str = "::core::result::Result";
/// The parameter a function takes the parsed command line by.
const MATCHES: &str = "matches: &mut ::clap::ArgMatches";
/// The names generated functions give their parameters and their locals.
const LOCALS: [&str; 6] = ["arg", "command", "group", "matches", "members", "update"];
/// The widest method chain rustfmt keeps on one line.
const CHAIN: usize = 60;
/// The entries of `#[arg(…)]` the expander does not write out.
const ARG_REFUSED: [&str; 15] = [
    "action",
    "default_value_os_t",
    "default_values_os_t",
    "default_values_t",
    "external_subcommand",
    "flatten",
    "from_global",
    "id",
    "name",
    "rename_all",
    "rename_all_env",
    "skip",
    "subcommand",
    "value_parser",
    "verbatim_doc_comment",
];
/// The entries of `#[command(…)]` the expander does not write out.
const COMMAND_REFUSED: [&str; 10] = [
    "defer",
    "external_subcommand",
    "flatten",
    "id",
    "next_display_order",
    "next_help_heading",
    "rename_all",
    "rename_all_env",
    "skip",
    "verbatim_doc_comment",
];

/// An error at `offset` for something the expander does not support.
fn refuse<T>(source: &Source<'_>, offset: usize, what: &str) -> Result<T, Error> {
    Err(Error::at(
        source.src,
        offset,
        format!("unsupported: {what}"),
    ))
}

/// The case clap gives a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Casing {
    /// `camelCase`.
    Camel,
    /// `kebab-case`.
    Kebab,
    /// `PascalCase`.
    Pascal,
    /// `SCREAMING_SNAKE_CASE`.
    ScreamingSnake,
    /// `snake_case`.
    Snake,
    /// `lowercase`, the words run together.
    Lower,
    /// `UPPERCASE`, the words run together.
    Upper,
    /// The name as it is written.
    Verbatim,
}

/// Where a scan of a word stands: at its start, or after a letter of the case named.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Boundary,
    Lower,
    Upper,
}

/// The words of an identifier: its parts between the characters that are neither letters nor
/// digits, each cut where a lower-case letter meets an upper-case one and before the last
/// capital of a run that a lower-case letter follows.
fn words(name: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for word in name.split(|ch: char| !ch.is_alphanumeric()) {
        let chars: Vec<(usize, char)> = word.char_indices().collect();
        let mut init = 0;
        let mut mode = Mode::Boundary;
        for (at, &(offset, ch)) in chars.iter().enumerate() {
            let Some(&(next_offset, next)) = chars.get(at + 1) else {
                out.push(&word[init..]);
                break;
            };
            let next_mode = if ch.is_lowercase() {
                Mode::Lower
            } else if ch.is_uppercase() {
                Mode::Upper
            } else {
                mode
            };
            if next_mode == Mode::Lower && next.is_uppercase() {
                out.push(&word[init..next_offset]);
                init = next_offset;
                mode = Mode::Boundary;
            } else if mode == Mode::Upper && ch.is_uppercase() && next.is_lowercase() {
                out.push(&word[init..offset]);
                init = offset;
                mode = Mode::Boundary;
            } else {
                mode = next_mode;
            }
        }
    }
    out
}

/// `word` with its first letter in upper case and the rest in lower case.
fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase())
    })
}

impl Casing {
    /// The case a `rename_all` value names.
    fn from_name(name: &str) -> Option<Self> {
        let normalized = Self::Pascal.apply(name).to_lowercase();
        Some(match normalized.as_str() {
            "camel" | "camelcase" => Self::Camel,
            "kebab" | "kebabcase" => Self::Kebab,
            "pascal" | "pascalcase" => Self::Pascal,
            "screamingsnake" | "screamingsnakecase" => Self::ScreamingSnake,
            "snake" | "snakecase" => Self::Snake,
            "lower" | "lowercase" => Self::Lower,
            "upper" | "uppercase" => Self::Upper,
            "verbatim" | "verbatimcase" => Self::Verbatim,
            _ => return None,
        })
    }

    /// The identifier `name` in this case.
    fn apply(self, name: &str) -> String {
        let words = words(name);
        let lower = |join: &str| {
            let words: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
            words.join(join)
        };
        let upper = |join: &str| {
            let words: Vec<String> = words.iter().map(|word| word.to_uppercase()).collect();
            words.join(join)
        };
        match self {
            Self::Camel => {
                let words: Vec<String> = words
                    .iter()
                    .enumerate()
                    .map(|(index, word)| {
                        if index == 0 {
                            word.to_lowercase()
                        } else {
                            capitalize(word)
                        }
                    })
                    .collect();
                words.concat()
            }
            Self::Kebab => lower("-"),
            Self::Pascal => {
                let words: Vec<String> = words.iter().map(|word| capitalize(word)).collect();
                words.concat()
            }
            Self::ScreamingSnake => upper("_"),
            Self::Snake => lower("_"),
            Self::Lower => lower(""),
            Self::Upper => upper(""),
            Self::Verbatim => name.to_owned(),
        }
    }
}

/// An identifier without the `r#` of a raw one.
fn unraw(ident: &str) -> &str {
    ident.strip_prefix("r#").unwrap_or(ident)
}

/// What clap makes of a doc comment: the short text, and the long one if the comment has
/// more than one paragraph.
struct Help {
    short: String,
    long: Option<String>,
}

/// Reads the doc comments among `attrs` the way clap's derive does. The lines of a
/// paragraph are joined by spaces and the paragraphs by empty lines; the short text is the
/// first paragraph without its full stop.
fn help(source: &Source<'_>, attrs: &[Attr]) -> Result<Option<Help>, Error> {
    let blank = |line: &&str| line.trim().is_empty();
    let mut lines: Vec<&str> = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.kind == AttrKind::Doc) {
        let text = &source.src[attr.start..attr.end];
        let Some(line) = text.strip_prefix("///") else {
            let what = "a doc attribute or a block doc comment on an item with a derive of clap";
            return refuse(source, attr.start, what);
        };
        if lines.is_empty() && blank(&line) {
            continue;
        }
        lines.push(line.strip_prefix(' ').unwrap_or(line));
    }
    while lines.last().is_some_and(blank) {
        lines.pop();
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let merge = |lines: &[&str]| {
        let lines: Vec<&str> = lines.iter().map(|line| line.trim()).collect();
        lines.join(" ")
    };
    let (mut short, long) = if lines.iter().any(blank) {
        let paragraphs: Vec<String> = lines
            .split(|line| blank(line))
            .filter(|paragraph| !paragraph.is_empty())
            .map(merge)
            .collect();
        (paragraphs[0].clone(), Some(paragraphs.join("\n\n")))
    } else {
        (merge(&lines), None)
    };
    if short.ends_with('.') && !short.ends_with("..") {
        short.pop();
    }
    Ok(Some(Help { short, long }))
}

/// How an entry of an attribute is written.
#[derive(Clone, Copy)]
enum Given {
    /// `key`.
    Bare,
    /// `key = value`: the tokens of the value.
    Value(Range),
    /// `key(arguments)`: the tokens of the arguments.
    Call(Range),
}

/// One entry of an `#[arg(…)]`, `#[command(…)]` or `#[value(…)]` attribute.
struct Entry {
    /// The attribute it is in.
    kind: ClapAttr,
    /// Its key.
    key: String,
    /// The token of its key.
    at: usize,
    /// How it is written.
    given: Given,
}

/// The entries of the attributes of clap among `attrs`; an attribute not in `allowed` is
/// refused.
fn entries(source: &Source<'_>, attrs: &[Attr], allowed: &[ClapAttr]) -> Result<Vec<Entry>, Error> {
    let mut found = Vec::new();
    for attr in attrs {
        let AttrKind::Clap(kind, arguments) = &attr.kind else {
            continue;
        };
        if !allowed.contains(kind) {
            let what = format!("#[{}(…)] in this place", kind.name());
            return refuse(source, attr.start, &what);
        }
        for part in source.split(*arguments, false) {
            let at = part.lo;
            let given = if part.hi == at + 1 {
                Given::Bare
            } else if source.is(at + 1, "=") && !source.is(at + 2, "=") && at + 2 < part.hi {
                Given::Value(Range {
                    lo: at + 2,
                    hi: part.hi,
                })
            } else if source.is(at + 1, "(") && source.partner(at + 1) == part.hi - 1 {
                Given::Call(Range {
                    lo: at + 2,
                    hi: part.hi - 1,
                })
            } else {
                let text = collapse(source.range_text(part));
                let what = format!("#[{}({text})]", kind.name());
                return refuse(source, source.offset(at), &what);
            };
            if source.kind(at) != Some(Kind::Ident) {
                let what = format!("#[{}(…)] with an entry that has no name", kind.name());
                return refuse(source, source.offset(at), &what);
            }
            found.push(Entry {
                kind: *kind,
                key: source.text(at).to_owned(),
                at,
                given,
            });
        }
    }
    Ok(found)
}

/// The string an entry gives its key, if its value is one string literal.
fn literal(source: &Source<'_>, given: Given) -> Option<String> {
    match given {
        Given::Value(range) if range.hi == range.lo + 1 => {
            let one = source.kind(range.lo) == Some(Kind::Str);
            unquote(source.text(range.lo)).filter(|_| one)
        }
        _ => None,
    }
}

/// The value of an attribute entry, as the generated code writes it.
enum Expr {
    /// An expression that goes on one line.
    Plain(String),
    /// A string literal: its value.
    Text(String),
    /// An array: its items.
    Array(Vec<String>),
    /// A chain of two or more method calls: what it starts from, and the calls.
    Chain(String, Vec<String>),
}

/// The shape of a field's type, which decides how clap reads the argument.
#[derive(Clone, Copy)]
enum Shape {
    /// `bool`: a flag.
    Flag,
    /// `Option<T>`: the tokens of `T`.
    Optional(Range),
    /// `Vec<T>`: the tokens of `T`.
    Many(Range),
    /// Any other type: one value.
    Plain,
}

/// The one type argument of the type at `ty` if the type is `name<…>` with one argument.
fn argument_of(source: &Source<'_>, ty: Range, name: &str) -> Option<Range> {
    if !source.is(ty.lo, name) || !source.is(ty.lo + 1, "<") {
        return None;
    }
    let close = source.angle_close(ty.lo + 1).ok()?;
    let inner = Range {
        lo: ty.lo + 2,
        hi: close,
    };
    (close + 1 == ty.hi && source.split(inner, true).len() == 1).then_some(inner)
}

/// The shape of the field type at `ty`.
fn shape(source: &Source<'_>, ty: Range) -> Result<Shape, Error> {
    let nested = |inner: Range| {
        argument_of(source, inner, "Option").is_some()
            || argument_of(source, inner, "Vec").is_some()
    };
    let offset = source.offset(ty.lo);
    if source.is(ty.lo, "(") && source.partner(ty.lo) == ty.lo + 1 {
        let what = "a field of type `()` in an item with a derive of clap";
        return refuse(source, offset, what);
    }
    if let Some(inner) = argument_of(source, ty, "Vec") {
        if nested(inner) {
            return refuse(
                source,
                offset,
                "an argument that is a `Vec` of `Vec` or `Option`",
            );
        }
        return Ok(Shape::Many(inner));
    }
    if let Some(inner) = argument_of(source, ty, "Option") {
        if nested(inner) {
            let what = "an argument that is an `Option` of `Vec` or `Option`";
            return refuse(source, offset, what);
        }
        return Ok(Shape::Optional(inner));
    }
    if ty.hi == ty.lo + 1 && source.is(ty.lo, "bool") {
        return Ok(Shape::Flag);
    }
    Ok(Shape::Plain)
}

/// What a statement of a function that builds a command computes.
enum Value {
    /// A call: the function, and its arguments.
    Call(String, Vec<String>),
    /// A method chain: what it starts from, and its calls.
    Chain(String, Vec<Link>),
    /// An array: its items.
    Array(Vec<String>),
}

/// One step of building a command: the locals it sets first, and the command it gives.
struct Step {
    /// The locals, by name.
    lets: Vec<(String, Value)>,
    /// The command after the step.
    last: Value,
    /// Whether the step asks if the command updates a value.
    update: bool,
}

impl Step {
    /// A step that is one call.
    fn call(callee: &str, args: &[&str]) -> Self {
        Self {
            lets: Vec::new(),
            last: Value::Call(
                callee.to_owned(),
                args.iter().map(|arg| (*arg).to_owned()).collect(),
            ),
            update: args.contains(&"update"),
        }
    }

    /// A step that is a method chain.
    fn chain(receiver: String, links: Vec<Link>) -> Self {
        Self {
            lets: Vec::new(),
            last: Value::Chain(receiver, links),
            update: false,
        }
    }
}

/// How a field gets its value from the parsed command line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// An argument with one value, which the parser has seen to.
    Required,
    /// An argument with one value or none.
    Optional,
    /// An argument with any number of values.
    Many,
    /// The arguments of another type, flattened into this command.
    Flattened,
    /// A subcommand.
    Subcommand,
    /// A subcommand that may be left out.
    MaybeSubcommand,
}

impl Read {
    /// Whether the field is an argument of its own.
    fn is_arg(self) -> bool {
        matches!(self, Self::Required | Self::Optional | Self::Many)
    }

    /// Whether the field is a subcommand.
    fn is_subcommand(self) -> bool {
        matches!(self, Self::Subcommand | Self::MaybeSubcommand)
    }

    /// Whether reading the field can fail.
    fn fallible(self) -> bool {
        !matches!(self, Self::Optional | Self::Many)
    }
}

/// A field of a struct or of a variant, as the impls read it.
struct Member {
    /// Its name as written.
    name: String,
    /// The id of its argument.
    id: String,
    /// How it gets its value.
    read: Read,
}

/// What the attributes and the doc comment of a struct, an enum or a variant say of its
/// command.
struct Top {
    /// The name `#[command(name = "…")]` gives it.
    name: Option<String>,
    /// Whether it is `#[command(subcommand)]`.
    subcommand: bool,
    /// The locals the calls name.
    lets: Vec<(String, Value)>,
    /// The calls that end the building of the command.
    links: Vec<Link>,
}

impl Top {
    /// The step that makes the calls on `command`, if there are any.
    fn step(self) -> Option<Step> {
        (!self.links.is_empty()).then(|| Step {
            lets: self.lets,
            last: Value::Chain("command".to_owned(), self.links),
            update: false,
        })
    }
}

/// The names of the things generated for one struct or variant: `snake` starts the names
/// of its functions and `shout` ends the names of its constants.
struct Prefix {
    snake: String,
    shout: String,
}

impl Prefix {
    /// The prefix of a struct, which is the only thing its block is for.
    fn none() -> Self {
        Self {
            snake: String::new(),
            shout: String::new(),
        }
    }

    /// The prefix of the variant `name`.
    fn of(name: &str) -> Self {
        Self {
            snake: format!("{}_", Casing::Snake.apply(name)),
            shout: format!("_{}", Casing::ScreamingSnake.apply(name)),
        }
    }
}

/// What a variant of an enum of subcommands holds.
enum Holds {
    /// Nothing.
    Unit,
    /// Named fields: the functions that read and update them, and whether those can fail.
    Fields {
        from: String,
        update: String,
        fallible: bool,
    },
    /// One value of the type named, which reads and updates itself.
    Value(String),
}

/// A variant of an enum of subcommands, as the impls read it.
struct Arm {
    /// The variant's name.
    variant: String,
    /// The subcommand's name.
    name: String,
    /// What the variant holds.
    holds: Holds,
    /// The function that builds its command.
    command: String,
    /// Whether that function takes `update`.
    update: bool,
}

/// The calls that make a command ask for a subcommand.
fn required_subcommand() -> Vec<Link> {
    vec![
        Link::Call(".subcommand_required(true)".to_owned()),
        Link::Call(".arg_required_else_help(true)".to_owned()),
    ]
}

/// The impls of one item under construction.
struct Writer<'a, 's> {
    source: &'a Source<'s>,
    item: &'a Item,
    needs: &'a mut BTreeSet<Piece>,
    /// An empty buffer at the depth of the block's items.
    base: Code,
    /// The text constants of the block, by name.
    consts: Vec<(String, String)>,
    /// The functions and impls of the block, in order.
    items: Vec<Code>,
    /// The identifiers the values of the attributes name.
    used: BTreeSet<String>,
    /// The names the block defines.
    defined: BTreeSet<String>,
}

impl Writer<'_, '_> {
    /// An error at the item.
    fn refuse<T>(&self, what: &str) -> Result<T, Error> {
        refuse(self.source, self.item.start, what)
    }

    /// Notes that the block defines `name`; a name it has already is refused.
    fn define(&mut self, name: String) -> Result<String, Error> {
        if !self.defined.insert(name.clone()) {
            let item = &self.item.name;
            return self.refuse(&format!("two generated things of {item} named `{name}`"));
        }
        Ok(name)
    }

    /// An empty buffer at the depth of a function's statements.
    fn body(&self) -> Code {
        let mut body = self.base.nested();
        body.enter();
        body
    }

    /// The text `value` as generated code names it: a literal if one fits after `lead`
    /// columns of a statement's line with two more after it, and else a constant called
    /// `name`.
    fn text(&mut self, lead: usize, value: &str, name: String) -> Result<String, Error> {
        let literal = quote(value);
        if self.body().fits(lead + literal.chars().count() + 2) {
            return Ok(literal);
        }
        let name = self.define(name)?;
        self.consts.push((name.clone(), value.to_owned()));
        Ok(name)
    }

    /// Reads the value of an attribute entry at `range`.
    fn expr(&mut self, range: Range) -> Result<Expr, Error> {
        let source = self.source;
        for index in range.lo..range.hi {
            if source.kind(index) == Some(Kind::Ident) {
                self.used.insert(source.text(index).to_owned());
            }
        }
        let one = range.hi == range.lo + 1 && source.kind(range.lo) == Some(Kind::Str);
        if let Some(value) = unquote(source.text(range.lo)).filter(|_| one) {
            return Ok(Expr::Text(value));
        }
        if source.is(range.lo, "[") && source.partner(range.lo) == range.hi - 1 {
            let inner = Range {
                lo: range.lo + 1,
                hi: range.hi - 1,
            };
            let items = source
                .split(inner, false)
                .into_iter()
                .map(|part| collapse(source.range_text(part)))
                .collect();
            return Ok(Expr::Array(items));
        }
        let text = source.range_text(range);
        let start = source.offset(range.lo);
        if text.contains('\n') {
            let what = "an attribute value laid out over several lines that is no array";
            return refuse(source, start, what);
        }
        let mut dots = Vec::new();
        let mut index = range.lo;
        while index < range.hi {
            if matches!(source.text(index), "(" | "[" | "{") {
                index = source.partner(index) + 1;
                continue;
            }
            let call = source.is(index, ".")
                && source.kind(index + 1) == Some(Kind::Ident)
                && source.is(index + 2, "(")
                && !(index > range.lo && source.is(index - 1, "."));
            if call {
                dots.push(source.offset(index));
            }
            index += 1;
        }
        if dots.len() < 2 {
            return Ok(Expr::Plain(collapse(text)));
        }
        let end = start + text.len();
        let calls = dots
            .iter()
            .enumerate()
            .map(|(at, dot)| {
                let stop = dots.get(at + 1).copied().unwrap_or(end);
                collapse(&source.src[*dot..stop])
            })
            .collect();
        Ok(Expr::Chain(collapse(&source.src[start..dots[0]]), calls))
    }

    /// Reads the value of an entry at `range` whose key is `key`. A string too long for the
    /// line of its call becomes a constant, named after the key with `shout` at its end.
    fn value(&mut self, key: &str, range: Range, shout: &str) -> Result<Expr, Error> {
        match self.expr(range)? {
            Expr::Text(value) => {
                let name = format!("{}{shout}", key.to_uppercase());
                Ok(Expr::Plain(self.text(key.len() + 6, &value, name)?))
            }
            other => Ok(other),
        }
    }

    /// The call of the builder method `name` with `value`. A value that is a method chain
    /// goes into a local first, added to `lets`: rustfmt lays a chain inside a chain out in
    /// ways of its own.
    fn link(name: &str, value: Expr, lets: &mut Vec<(String, Value)>) -> Link {
        match value {
            Expr::Plain(text) => Link::Call(format!(".{name}({text})")),
            Expr::Text(value) => Link::Call(format!(".{name}({})", quote(&value))),
            Expr::Array(items) => Link::List(name.to_owned(), items),
            Expr::Chain(receiver, calls) => {
                let taken = lets
                    .iter()
                    .filter(|(local, _)| local.starts_with(name))
                    .count();
                let local = if taken == 0 {
                    name.to_owned()
                } else {
                    format!("{name}{}", taken + 1)
                };
                let calls = calls.into_iter().map(Link::Call).collect();
                lets.push((local.clone(), Value::Chain(receiver, calls)));
                Link::Call(format!(".{name}({local})"))
            }
        }
    }

    /// Reads what the attributes and the doc comment at `attrs` say of a command. `shout` ends
    /// the names of the constants its texts may need; `variant` says that the command is a
    /// variant's.
    fn top(&mut self, attrs: &[Attr], shout: &str, variant: bool) -> Result<Top, Error> {
        let source = self.source;
        let mut top = Top {
            name: None,
            subcommand: false,
            lets: Vec::new(),
            links: Vec::new(),
        };
        if let Some(help) = help(source, attrs)? {
            let about = self.text(11, &help.short, format!("ABOUT{shout}"))?;
            top.links.push(Link::Call(format!(".about({about})")));
            let long = match &help.long {
                Some(long) => self.text(16, long, format!("LONG_ABOUT{shout}"))?,
                None => "None".to_owned(),
            };
            top.links.push(Link::Call(format!(".long_about({long})")));
        }
        for entry in entries(source, attrs, &[ClapAttr::Command])? {
            let offset = source.offset(entry.at);
            let key = entry.key.as_str();
            match entry.given {
                Given::Bare if key == "subcommand" && variant => top.subcommand = true,
                _ if COMMAND_REFUSED.contains(&key) => {
                    return refuse(source, offset, &format!("#[command({key} …)]"));
                }
                Given::Bare => {
                    return refuse(source, offset, &format!("#[command({key})]"));
                }
                Given::Value(_) if key == "name" => {
                    let Some(name) = literal(source, entry.given) else {
                        let what = "#[command(name = …)] with no string literal";
                        return refuse(source, offset, what);
                    };
                    top.name = Some(name);
                }
                Given::Value(range) | Given::Call(range) => {
                    let value = self.value(key, range, shout)?;
                    top.links.push(Self::link(key, value, &mut top.lets));
                }
            }
        }
        Ok(top)
    }

    /// Writes the function `name` that gives a field its default: the text clap shows and
    /// parses, made once from the value `#[arg(default_value_t)]` names. `named` says that
    /// the text is the name the value has as one of an enum's.
    fn default(
        &mut self,
        name: &str,
        field: &Field,
        value: Option<&str>,
        named: bool,
    ) -> Result<(), Error> {
        let ty = collapse(self.source.range_text(field.ty));
        let path = ty
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == ':');
        let ty = if path { ty } else { format!("<{ty}>") };
        let value = value.map_or_else(|| format!("{ty}::default()"), str::to_owned);
        let text = if named {
            self.needs.insert(Piece::ClapNameOf);
            format!("__clap_support::name_of::<{ty}>(&{value})")
        } else {
            format!("{ty}::to_string(&{value})")
        };
        let mut code = self.base.nested();
        code.function(&format!("fn {name}"), &[], "&'static str", None);
        code.line("static TEXT: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();");
        let line = format!("TEXT.get_or_init(|| {text})");
        if !code.fits(line.chars().count()) {
            let what = "#[arg(default_value_t = …)] with a value too long for one line";
            return refuse(self.source, field.start, what);
        }
        code.line(&line);
        code.close("}");
        self.items.push(code);
        Ok(())
    }

    /// Reads the entries of the `#[arg(…)]` attributes of `field`: the calls they make on the
    /// argument, in order, with the locals those name added to `lets`; the value parser if
    /// one is given; and whether the argument has a default.
    fn methods(
        &mut self,
        field: &Field,
        found: Vec<Entry>,
        prefix: &Prefix,
        lets: &mut Vec<(String, Value)>,
    ) -> Result<(Vec<Link>, Option<Expr>, bool), Error> {
        let source = self.source;
        let id = unraw(field.name.as_deref().unwrap_or_default());
        let kebab = Casing::Kebab.apply(id);
        let named = found.iter().any(|entry| entry.key == "value_enum");
        let mut parser = None;
        let mut methods = Vec::new();
        let mut has_default = false;
        for entry in found {
            let offset = source.offset(entry.at);
            let key = entry.key.as_str();
            match entry.given {
                Given::Bare if key == "long" => {
                    methods.push(Link::Call(format!(".long({})", quote(&kebab))));
                }
                Given::Bare if key == "short" => {
                    let first = kebab.chars().next().unwrap_or('-');
                    methods.push(Link::Call(format!(".short('{first}')")));
                }
                Given::Bare if key == "value_enum" => {}
                Given::Bare | Given::Value(_) if key == "default_value_t" => {
                    let value = match entry.given {
                        Given::Value(range) => {
                            let Expr::Plain(text) = self.expr(range)? else {
                                let what = "#[arg(default_value_t = …)] with an array or a chain";
                                return refuse(source, offset, what);
                            };
                            Some(text)
                        }
                        _ => None,
                    };
                    let name = format!("default_{}{}", prefix.snake, Casing::Snake.apply(id));
                    let name = self.define(name)?;
                    self.default(&name, field, value.as_deref(), named)?;
                    methods.push(Link::Call(format!(".default_value({name}())")));
                    has_default = true;
                }
                Given::Value(range) if key == "value_parser" => parser = Some(self.expr(range)?),
                Given::Bare => return refuse(source, offset, &format!("#[arg({key})]")),
                _ if ARG_REFUSED.contains(&key) => {
                    return refuse(source, offset, &format!("#[arg({key} …)]"));
                }
                Given::Value(range) | Given::Call(range) => {
                    has_default |= key == "default_value" || key == "default_value_os";
                    let shout = format!("{}_{}", prefix.shout, Casing::ScreamingSnake.apply(id));
                    let value = self.value(key, range, &shout)?;
                    methods.push(Self::link(key, value, lets));
                }
            }
        }
        Ok((methods, parser, has_default))
    }

    /// Reads the field `field` as an argument and adds the step that builds it to `steps`.
    fn argument(
        &mut self,
        field: &Field,
        found: Vec<Entry>,
        prefix: &Prefix,
        steps: &mut Vec<Step>,
    ) -> Result<Read, Error> {
        let source = self.source;
        let id = unraw(field.name.as_deref().unwrap_or_default()).to_owned();
        let shape = shape(source, field.ty)?;
        let named = |key: &str| found.iter().any(|entry| entry.key == key);
        let positional = !named("short") && !named("long");
        let mut lets = Vec::new();
        let (methods, parser, has_default) = self.methods(field, found, prefix, &mut lets)?;
        let value_name = Casing::ScreamingSnake.apply(&id);
        let mut links = vec![Link::Call(format!(".value_name({})", quote(&value_name)))];
        let (inner, action, read) = match shape {
            Shape::Flag => (field.ty, "SetTrue", Read::Required),
            Shape::Optional(inner) => (inner, "Set", Read::Optional),
            Shape::Many(inner) => (inner, "Append", Read::Many),
            Shape::Plain => (field.ty, "Set", Read::Required),
        };
        match shape {
            Shape::Many(_) if positional => links.push(Link::Call(".num_args(1..)".to_owned())),
            Shape::Flag => links.push(Link::Call(".required(false)".to_owned())),
            Shape::Plain => links.push(Link::Call(format!(".required({})", !has_default))),
            _ => {}
        }
        let inferred = || {
            let ty = collapse(source.range_text(inner));
            Expr::Plain(format!("::clap::value_parser!({ty})"))
        };
        let parser = parser.unwrap_or_else(inferred);
        links.push(Self::link("value_parser", parser, &mut lets));
        links.push(Link::Call(format!(".action(::clap::ArgAction::{action})")));
        if let Some(help) = help(source, &field.attrs)? {
            let end = format!("{}_{value_name}", prefix.shout);
            let short = self.text(10, &help.short, format!("HELP{end}"))?;
            links.push(Link::Call(format!(".help({short})")));
            if let Some(long) = &help.long {
                let long = self.text(15, long, format!("LONG_HELP{end}"))?;
                links.push(Link::Call(format!(".long_help({long})")));
            }
        }
        links.extend(methods);
        let receiver = format!("::clap::Arg::new({})", quote(&id));
        lets.push(("arg".to_owned(), Value::Chain(receiver, links)));
        self.needs.insert(Piece::ClapArg);
        let mut step = Step::call("__clap_support::arg", &["command", "arg", "update"]);
        step.lets = lets;
        steps.push(step);
        Ok(read)
    }

    /// Reads a field that is `#[command(flatten)]` or `#[command(subcommand)]`, by its one
    /// entry, and adds the steps that put it into a command to `steps`.
    fn nested(
        &mut self,
        field: &Field,
        entry: &Entry,
        steps: &mut Vec<Step>,
    ) -> Result<Read, Error> {
        let source = self.source;
        let ty = collapse(source.range_text(field.ty));
        let shape = shape(source, field.ty)?;
        let bare = matches!(entry.given, Given::Bare);
        match (entry.key.as_str(), shape) {
            ("flatten", Shape::Plain) if bare => {
                self.needs.insert(Piece::ClapArgs);
                let callee = format!("__clap_support::args::<{ty}>");
                steps.push(Step::call(&callee, &["command", "update"]));
                Ok(Read::Flattened)
            }
            ("subcommand", Shape::Plain | Shape::Optional(_)) if bare => {
                let (ty, read) = match shape {
                    Shape::Optional(inner) => {
                        (collapse(source.range_text(inner)), Read::MaybeSubcommand)
                    }
                    _ => (ty, Read::Subcommand),
                };
                // The derive adds the subcommands as for a fresh value here, also to a command
                // that updates one.
                self.needs.insert(Piece::ClapRelaxed);
                let callee = format!("<{ty} as ::clap::Subcommand>::augment_subcommands");
                steps.push(Step::call(&callee, &["command"]));
                if read == Read::Subcommand {
                    steps.push(Step::chain("command".to_owned(), required_subcommand()));
                }
                steps.push(Step::call(
                    "__clap_support::relaxed",
                    &["command", "update"],
                ));
                Ok(read)
            }
            _ => {
                let text = collapse(&source.src[field.start..source.offset(field.ty.hi)]);
                refuse(source, field.start, &format!("the field `{text}`"))
            }
        }
    }

    /// Reads the fields of a struct or of a variant and gives the steps that add them to a
    /// command: the group they are, then each argument, flattened type and subcommand.
    fn members(
        &mut self,
        fields: &[Field],
        group: &str,
        prefix: &Prefix,
    ) -> Result<(Vec<Step>, Vec<Member>), Error> {
        let source = self.source;
        let mut steps = Vec::new();
        let mut members: Vec<Member> = Vec::new();
        for field in fields {
            let name = field.name.clone().unwrap_or_default();
            if name == "matches" {
                let what = "a field named `matches`, which generated code names a local";
                return refuse(source, field.start, what);
            }
            let found = entries(source, &field.attrs, &[ClapAttr::Arg, ClapAttr::Command])?;
            let command = found
                .iter()
                .position(|entry| entry.kind == ClapAttr::Command);
            let read = match command {
                None => self.argument(field, found, prefix, &mut steps)?,
                Some(_) if found.len() > 1 => {
                    let what = "a field with #[command(…)] and more attributes of clap";
                    return refuse(source, field.start, what);
                }
                Some(at) => self.nested(field, &found[at], &mut steps)?,
            };
            if read.is_subcommand() && members.iter().any(|member| member.read.is_subcommand()) {
                return refuse(source, field.start, "two #[command(subcommand)] fields");
            }
            members.push(Member {
                id: unraw(&name).to_owned(),
                name,
                read,
            });
        }
        let flattened = members.iter().any(|member| member.read == Read::Flattened);
        let ids: Vec<String> = members
            .iter()
            .filter(|member| member.read.is_arg() && !flattened)
            .map(|member| quote(&member.id))
            .collect();
        let receiver = format!("::clap::ArgGroup::new({})", quote(group));
        let mut first = Step::call("command.group", &["group"]);
        let mut links = vec![Link::Call(".multiple(true)".to_owned())];
        let inline = format!("{receiver}.multiple(true).args([{}])", ids.join(", "));
        if ids.is_empty() {
            // The derive hands the group an empty list here, which adds nothing.
        } else if inline.chars().count() <= CHAIN {
            links.push(Link::List("args".to_owned(), ids));
        } else {
            // rustfmt lets a list that ends a short chain run over; a local keeps it apart.
            first.lets.push(("members".to_owned(), Value::Array(ids)));
            links.push(Link::Call(".args(members)".to_owned()));
        }
        first
            .lets
            .push(("group".to_owned(), Value::Chain(receiver, links)));
        steps.insert(0, first);
        Ok((steps, members))
    }

    /// Writes one step into `code`: as a statement that sets `command`, or as the value of
    /// the function when `tail` is set.
    fn step(&self, code: &mut Code, step: &Step, tail: bool) -> Result<(), Error> {
        let mut write = |prefix: &str, value: &Value, suffix: &str| match value {
            Value::Call(callee, args) => {
                code.call(prefix, callee, args, suffix);
                Ok(())
            }
            Value::Chain(receiver, links) => code.links(prefix, receiver, links, suffix),
            Value::Array(items) => {
                code.array(&format!("{prefix}["), items, &format!("]{suffix}"));
                Ok(())
            }
        };
        let mut all = Ok(());
        for (name, value) in &step.lets {
            all = all.and(write(&format!("let {name} = "), value, ";"));
        }
        let last = if tail {
            write("", &step.last, "")
        } else {
            write("let command = ", &step.last, ";")
        };
        all.and(last).or_else(|text| {
            let item = &self.item.name;
            self.refuse(&format!(
                "{item}: generated code with a line that fits in no layout: `{text}`"
            ))
        })
    }

    /// Writes the function `name` that builds a command by `steps`, and more functions for the
    /// steps that would make it too long. It takes the command to add to when `takes` is set.
    /// The answer is whether it takes `update`, the flag of a command that updates a value.
    fn function(&mut self, name: &str, takes: bool, steps: &[Step]) -> Result<bool, Error> {
        let mut groups: Vec<&[Step]> = Vec::new();
        let (mut start, mut lines) = (0, 0);
        for (index, step) in steps.iter().enumerate() {
            let mut scratch = self.body();
            self.step(&mut scratch, step, false)?;
            if lines + scratch.lines() > BODY && index > start {
                groups.push(&steps[start..index]);
                (start, lines) = (index, 0);
            }
            lines += scratch.lines();
        }
        groups.push(&steps[start..]);
        let updates = |group: &[Step]| group.iter().any(|step| step.update);
        let params = |command: bool, update: bool| {
            let mut params = Vec::new();
            if command {
                params.push("command: ::clap::Command");
            }
            if update {
                params.push("update: bool");
            }
            params
        };
        let any = updates(steps);
        let mut code = self.base.nested();
        let head = format!("fn {name}");
        code.function(&head, &params(takes, any), "::clap::Command", None);
        let single = groups.len() == 1;
        let mut parts = Vec::new();
        for (index, group) in groups.iter().enumerate() {
            let last = group.len() - 1;
            if index == 0 {
                for (at, step) in group.iter().enumerate() {
                    self.step(&mut code, step, single && at == last)?;
                }
                continue;
            }
            let part = self.define(format!("{name}_{}", index + 1))?;
            let args = if updates(group) {
                "command, update"
            } else {
                "command"
            };
            if index + 1 == groups.len() {
                code.line(&format!("{part}({args})"));
            } else {
                code.line(&format!("let command = {part}({args});"));
            }
            let mut body = self.base.nested();
            let head = format!("fn {part}");
            body.function(
                &head,
                &params(true, updates(group)),
                "::clap::Command",
                None,
            );
            for (at, step) in group.iter().enumerate() {
                self.step(&mut body, step, at == last)?;
            }
            body.close("}");
            parts.push(body);
        }
        code.close("}");
        self.items.push(code);
        self.items.extend(parts);
        Ok(any)
    }

    /// The expression that reads the member from `matches`.
    fn reading(&mut self, member: &Member) -> String {
        let id = quote(&member.id);
        match member.read {
            Read::Required => {
                self.needs.insert(Piece::ClapRequired);
                format!("__clap_support::required(matches, {id})?")
            }
            Read::Optional => format!("matches.remove_one({id})"),
            Read::Many => {
                self.needs.insert(Piece::ClapMany);
                format!("__clap_support::many(matches, {id})")
            }
            Read::Flattened | Read::Subcommand => {
                "::clap::FromArgMatches::from_arg_matches_mut(matches)?".to_owned()
            }
            Read::MaybeSubcommand => {
                self.needs.insert(Piece::ClapOptional);
                "__clap_support::optional(matches)?".to_owned()
            }
        }
    }

    /// Writes the value built from `members`: `path { field: read, … }`, in `Ok(…)` when
    /// `wrapped` is set.
    fn construct(
        &mut self,
        code: &mut Code,
        path: &str,
        members: &[Member],
        wrapped: bool,
    ) -> Result<(), Error> {
        let mut fields = Vec::new();
        let mut inner = code.nested();
        inner.enter();
        for member in members {
            let field = format!("{}: {}", member.name, self.reading(member));
            if !inner.fits(field.chars().count() + 1) {
                let (item, name) = (&self.item.name, &member.name);
                return self.refuse(&format!("{item}: the field `{name}` has too long a name"));
            }
            fields.push(field);
        }
        if wrapped {
            code.braced("Ok(", path, &fields, ")");
        } else {
            code.braced("", path, &fields, "");
        }
        Ok(())
    }

    /// Writes the statements that update the members from `matches`. A member is at
    /// `self.name` when `owned` is set, and else behind a reference called by its name.
    fn update(&mut self, code: &mut Code, members: &[Member], owned: bool) -> Result<(), Error> {
        for member in members {
            let name = &member.name;
            let (place, borrow) = if owned {
                (format!("self.{name}"), format!("&mut self.{name}"))
            } else {
                (format!("*{name}"), name.clone())
            };
            let args = [borrow, "matches".to_owned()];
            match member.read {
                Read::Required | Read::Optional | Read::Many => {
                    let id = quote(&member.id);
                    code.open(&format!("if matches.contains_id({id}) {{"));
                    let line = format!("{place} = {};", self.reading(member));
                    if !code.fits(line.chars().count()) {
                        let item = &self.item.name;
                        return self
                            .refuse(&format!("{item}: the field `{name}` has too long a name"));
                    }
                    code.line(&line);
                    code.close("}");
                }
                Read::Flattened | Read::Subcommand => {
                    let callee = "::clap::FromArgMatches::update_from_arg_matches_mut";
                    code.call("", callee, &args, "?;");
                }
                Read::MaybeSubcommand => {
                    self.needs.insert(Piece::ClapRefresh);
                    code.call("", "__clap_support::refresh", &args, "?;");
                }
            }
        }
        Ok(())
    }

    /// Opens the impl of the trait `name` of clap for the item.
    fn open_impl(&self, name: &str) -> Code {
        let mut code = self.base.nested();
        code.line("#[automatically_derived]");
        code.open(&format!("impl ::clap::{name} for {} {{", self.item.name));
        code
    }

    /// Writes the two functions of `FromArgMatches` that take the parsed command line by
    /// shared reference, and opens the one between them, which reads a value.
    fn readers(code: &mut Code) {
        let result = format!("{RESULT}<Self, ::clap::Error>");
        let shared = ["matches: &::clap::ArgMatches"];
        code.function("fn from_arg_matches", &shared, &result, None);
        code.line("Self::from_arg_matches_mut(&mut matches.clone())");
        code.close("}");
        code.blank();
        code.function("fn from_arg_matches_mut", &[MATCHES], &result, None);
    }

    /// Closes the function that reads a value, writes the function of `FromArgMatches` that
    /// updates one by shared reference, and opens the one that does the work.
    fn updaters(code: &mut Code) {
        let result = format!("{RESULT}<(), ::clap::Error>");
        code.close("}");
        code.blank();
        let shared = ["&mut self", "matches: &::clap::ArgMatches"];
        code.function("fn update_from_arg_matches", &shared, &result, None);
        code.line("self.update_from_arg_matches_mut(&mut matches.clone())");
        code.close("}");
        code.blank();
        let own = ["&mut self", MATCHES];
        code.function("fn update_from_arg_matches_mut", &own, &result, None);
    }

    /// Writes the two trait functions, named in `names`, that add to a command: the first
    /// for a command that reads a value and the second for one that updates it. Both call
    /// `augment`, which takes the flag when `update` is set.
    fn augmenters(code: &mut Code, names: [&str; 2], augment: &str, update: bool) {
        for (name, flag) in names.into_iter().zip(["false", "true"]) {
            let head = format!("fn {name}");
            code.function(
                &head,
                &["command: ::clap::Command"],
                "::clap::Command",
                None,
            );
            if update {
                code.line(&format!("{augment}(command, {flag})"));
            } else {
                code.line(&format!("{augment}(command)"));
            }
            code.close("}");
            if flag == "false" {
                code.blank();
            }
        }
    }

    /// Writes the impls of a struct: `Args` and `FromArgMatches`, and for a parser also
    /// `Parser` and `CommandFactory`.
    fn structure(&mut self, fields: &[Field], parser: bool) -> Result<(), Error> {
        if fields.is_empty() {
            return self.refuse("a struct without fields with a derive of clap");
        }
        let item = self.item;
        let top = self.top(&item.attrs, "", false)?;
        let name = match (&top.name, parser) {
            (Some(name), true) => quote(name),
            (None, true) => "env!(\"CARGO_PKG_NAME\")".to_owned(),
            (Some(_), false) => {
                return self.refuse("#[command(name = …)] on a struct that derives Args");
            }
            (None, false) => String::new(),
        };
        let (mut steps, members) = self.members(fields, &item.name, &Prefix::none())?;
        steps.extend(top.step());
        let augment = self.define("augment".to_owned())?;
        let update = self.function(&augment, true, &steps)?;
        if parser {
            let mut code = self.base.nested();
            code.line("#[automatically_derived]");
            code.line(&format!("impl ::clap::Parser for {} {{}}", item.name));
            self.items.push(code);
            let mut code = self.open_impl("CommandFactory");
            let new = [format!("::clap::Command::new({name})")];
            code.function("fn command", &[], "::clap::Command", None);
            code.call("", "<Self as ::clap::Args>::augment_args", &new, "");
            code.close("}");
            code.blank();
            code.function("fn command_for_update", &[], "::clap::Command", None);
            let callee = "<Self as ::clap::Args>::augment_args_for_update";
            code.call("", callee, &new, "");
            code.close("}");
            code.close("}");
            self.items.push(code);
        }
        let mut code = self.open_impl("FromArgMatches");
        Self::readers(&mut code);
        self.construct(&mut code, "Self", &members, true)?;
        Self::updaters(&mut code);
        self.update(&mut code, &members, true)?;
        code.line("Ok(())");
        code.close("}");
        code.close("}");
        self.items.push(code);
        let mut code = self.open_impl("Args");
        code.function("fn group_id", &[], "Option<::clap::Id>", None);
        code.line(&format!("Some(::clap::Id::from({}))", quote(&item.name)));
        code.close("}");
        code.blank();
        let names = ["augment_args", "augment_args_for_update"];
        Self::augmenters(&mut code, names, &augment, update);
        code.close("}");
        self.items.push(code);
        Ok(())
    }

    /// Writes the functions that read and update the named fields of `variant`. `only` says
    /// that the enum has no other variant, so that a value of it is this one for sure.
    fn variant_fields(
        &mut self,
        variant: &Variant,
        prefix: &Prefix,
        members: &[Member],
        only: bool,
    ) -> Result<Holds, Error> {
        let item = &self.item.name;
        let path = format!("{item}::{}", variant.name);
        let fallible = members.iter().any(|member| member.read.fallible());
        let from = self.define(format!("{}from", prefix.snake))?;
        let mut code = self.base.nested();
        let ret = if fallible {
            format!("{RESULT}<{item}, ::clap::Error>")
        } else {
            item.clone()
        };
        code.function(&format!("fn {from}"), &[MATCHES], &ret, None);
        self.construct(&mut code, &path, members, fallible)?;
        code.close("}");
        self.items.push(code);
        let update = self.define(format!("{}update", prefix.snake))?;
        let mut code = self.base.nested();
        let target = format!("command: &mut {item}");
        let ret = if fallible {
            format!("{RESULT}<(), ::clap::Error>")
        } else {
            String::new()
        };
        code.function(&format!("fn {update}"), &[&target, MATCHES], &ret, None);
        let names: Vec<String> = members.iter().map(|member| member.name.clone()).collect();
        code.destructure(&path, &names, "command", !only);
        if !only {
            let leave = if fallible {
                "return Ok(());"
            } else {
                "return;"
            };
            code.line(leave);
            code.close("};");
        }
        self.update(&mut code, members, false)?;
        if fallible {
            code.line("Ok(())");
        }
        code.close("}");
        self.items.push(code);
        Ok(Holds::Fields {
            from,
            update,
            fallible,
        })
    }

    /// Reads one variant of an enum of subcommands and writes the functions that build its
    /// command and read its fields.
    fn variant(&mut self, variant: &Variant, only: bool) -> Result<Arm, Error> {
        let source = self.source;
        let prefix = Prefix::of(&variant.name);
        let mut top = self.top(&variant.attrs, &prefix.shout, true)?;
        let name = top
            .name
            .take()
            .unwrap_or_else(|| Casing::Kebab.apply(unraw(&variant.name)));
        let subcommand = top.subcommand;
        let mut first = if subcommand {
            required_subcommand()
        } else {
            Vec::new()
        };
        let mut steps = Vec::new();
        let mut more = Vec::new();
        let holds = match &variant.fields {
            Fields::Unit => Holds::Unit,
            Fields::Named(fields) if !subcommand && !fields.is_empty() => {
                let (steps, members) = self.members(fields, &variant.name, &prefix)?;
                more = steps;
                self.variant_fields(variant, &prefix, &members, only)?
            }
            Fields::Tuple(fields) if fields.len() == 1 && fields[0].attrs.is_empty() => {
                let ty = collapse(source.range_text(fields[0].ty));
                let callee = if subcommand {
                    self.needs.insert(Piece::ClapSubcommands);
                    format!("__clap_support::subcommands::<{ty}>")
                } else {
                    self.needs.insert(Piece::ClapArgs);
                    format!("__clap_support::args::<{ty}>")
                };
                more.push(Step::call(&callee, &["command", "update"]));
                Holds::Value(ty)
            }
            _ => {
                let what = format!("the shape of the variant `{}`", variant.name);
                return refuse(source, variant.start, &what);
            }
        };
        let new = format!("::clap::Command::new({})", quote(&name));
        if more.is_empty() {
            first.append(&mut top.links);
            let mut step = Step::chain(new, first);
            step.lets = std::mem::take(&mut top.lets);
            steps.push(step);
        } else {
            steps.push(Step::chain(new, first));
            steps.append(&mut more);
            steps.extend(top.step());
        }
        if subcommand {
            self.needs.insert(Piece::ClapRelaxed);
            steps.push(Step::call(
                "__clap_support::relaxed",
                &["command", "update"],
            ));
        }
        let command = self.define(format!("{}command", prefix.snake))?;
        let update = self.function(&command, false, &steps)?;
        Ok(Arm {
            variant: variant.name.clone(),
            name,
            holds,
            command,
            update,
        })
    }

    /// Writes the body of the function that reads one of the subcommands `arms`.
    fn read_arms(&mut self, code: &mut Code, arms: &[Arm], mutable: bool) {
        self.needs.insert(Piece::ClapMissing);
        self.needs.insert(Piece::ClapUnrecognized);
        let binding = if mutable { "mut matches" } else { "matches" };
        code.open(&format!(
            "let Some((name, {binding})) = matches.remove_subcommand() else {{"
        ));
        code.line("return Err(__clap_support::missing());");
        code.close("};");
        if mutable {
            code.line("let matches = &mut matches;");
        }
        code.open("if matches.contains_id(\"\") {");
        code.line("return Err(__clap_support::unrecognized(&name));");
        code.close("}");
        code.open("match name.as_str() {");
        for arm in arms {
            let pattern = quote(&arm.name);
            let variant = &arm.variant;
            match &arm.holds {
                Holds::Unit => code.line(&format!("{pattern} => Ok(Self::{variant}),")),
                Holds::Fields { from, fallible, .. } => {
                    if *fallible {
                        code.line(&format!("{pattern} => {from}(matches),"));
                    } else {
                        code.line(&format!("{pattern} => Ok({from}(matches)),"));
                    }
                }
                Holds::Value(_) => {
                    let callee = "::clap::FromArgMatches::from_arg_matches_mut";
                    let tail = format!(".map(Self::{variant})");
                    code.arm_call(&pattern, callee, &["matches".to_owned()], &tail);
                }
            }
        }
        code.line("_ => Err(__clap_support::unrecognized(&name)),");
        code.close("}");
    }

    /// Writes the body of the function that updates a value from one of the subcommands
    /// `arms`.
    fn update_arms(code: &mut Code, arms: &[Arm], mutable: bool) {
        code.open("let Some(name) = matches.subcommand_name() else {");
        code.line("return Ok(());");
        code.close("};");
        code.open("if name != own_name(self) {");
        code.line("*self = Self::from_arg_matches_mut(matches)?;");
        code.line("return Ok(());");
        code.close("}");
        if !mutable {
            code.line("drop(matches.remove_subcommand());");
            code.line("Ok(())");
            return;
        }
        code.open("let Some((_, mut matches)) = matches.remove_subcommand() else {");
        code.line("return Ok(());");
        code.close("};");
        code.line("let matches = &mut matches;");
        code.open("match self {");
        let mut types: Vec<&String> = Vec::new();
        for arm in arms {
            let variant = &arm.variant;
            match &arm.holds {
                Holds::Unit => {}
                Holds::Fields {
                    update, fallible, ..
                } => {
                    let tail = if *fallible { "?" } else { "" };
                    code.line(&format!(
                        "Self::{variant} {{ .. }} => {update}(self, matches){tail},"
                    ));
                }
                Holds::Value(ty) if types.contains(&ty) => {}
                Holds::Value(ty) => {
                    types.push(ty);
                    let same: Vec<String> = arms
                        .iter()
                        .filter(|arm| matches!(&arm.holds, Holds::Value(other) if other == ty))
                        .map(|arm| format!("Self::{}(inner)", arm.variant))
                        .collect();
                    let callee = "::clap::FromArgMatches::update_from_arg_matches_mut";
                    let args = ["inner".to_owned(), "matches".to_owned()];
                    code.arm_call(&same.join(" | "), callee, &args, "?");
                }
            }
        }
        let units: Vec<&Arm> = arms
            .iter()
            .filter(|arm| matches!(arm.holds, Holds::Unit))
            .collect();
        match units.as_slice() {
            [] => {}
            [one] => code.line(&format!("Self::{} => {{}}", one.variant)),
            _ => code.line("_ => {}"),
        }
        code.close("}");
        code.line("Ok(())");
    }

    /// Writes the impls of an enum of subcommands: `FromArgMatches` and `Subcommand`.
    fn subcommands(&mut self, variants: &[Variant]) -> Result<(), Error> {
        let item = self.item;
        let top = self.top(&item.attrs, "", false)?;
        if variants.is_empty() || top.name.is_some() {
            return self.refuse("an enum of subcommands with no variant, or with a name");
        }
        let names = self.define("SUBCOMMANDS".to_owned())?;
        let mut list = self.base.nested();
        self.items.push(self.base.nested());
        let mut arms = Vec::new();
        for variant in variants {
            arms.push(self.variant(variant, variants.len() == 1)?);
        }
        let literals: Vec<String> = arms.iter().map(|arm| quote(&arm.name)).collect();
        let head = format!("const {names}: [&str; {}] = [", literals.len());
        list.array(&head, &literals, "];");
        self.items[0] = list;
        let mut links: Vec<Link> = arms
            .iter()
            .map(|arm| {
                let flag = if arm.update { "update" } else { "" };
                Link::Call(format!(".subcommand({}({flag}))", arm.command))
            })
            .collect();
        links.extend(top.links);
        let mut step = Step::chain("command".to_owned(), links);
        step.lets = top.lets;
        step.update = arms.iter().any(|arm| arm.update);
        let augment = self.define("augment".to_owned())?;
        let update = self.function(&augment, true, &[step])?;
        let own = self.define("own_name".to_owned())?;
        let mut code = self.base.nested();
        let target = format!("command: &{}", item.name);
        code.function(&format!("fn {own}"), &[&target], "&'static str", None);
        code.open("match command {");
        for arm in &arms {
            let rest = match arm.holds {
                Holds::Unit => "",
                Holds::Fields { .. } => " { .. }",
                Holds::Value(_) => "(_)",
            };
            let (variant, name) = (&arm.variant, quote(&arm.name));
            code.line(&format!("{}::{variant}{rest} => {name},", item.name));
        }
        code.close("}");
        code.close("}");
        self.items.push(code);
        let mutable = arms.iter().any(|arm| !matches!(arm.holds, Holds::Unit));
        let mut code = self.open_impl("FromArgMatches");
        Self::readers(&mut code);
        self.read_arms(&mut code, &arms, mutable);
        Self::updaters(&mut code);
        Self::update_arms(&mut code, &arms, mutable);
        code.close("}");
        code.close("}");
        self.items.push(code);
        let mut code = self.open_impl("Subcommand");
        let both = ["augment_subcommands", "augment_subcommands_for_update"];
        Self::augmenters(&mut code, both, &augment, update);
        code.blank();
        code.function("fn has_subcommand", &["name: &str"], "bool", None);
        code.line(&format!("{names}.contains(&name)"));
        code.close("}");
        code.close("}");
        self.items.push(code);
        Ok(())
    }

    /// Writes the impl of `ValueEnum` for an enum of unit variants.
    fn values(&mut self, variants: &[Variant]) -> Result<(), Error> {
        let source = self.source;
        let item = self.item;
        let mut casing = Casing::Kebab;
        for entry in entries(source, &item.attrs, &[ClapAttr::Value])? {
            let rule = literal(source, entry.given).and_then(|name| Casing::from_name(&name));
            match rule {
                Some(rule) if entry.key == "rename_all" => casing = rule,
                _ => {
                    let what = format!("#[value({} …)] on an enum", entry.key);
                    return refuse(source, source.offset(entry.at), &what);
                }
            }
        }
        let mut rows = Vec::new();
        for variant in variants {
            if variant.fields != Fields::Unit {
                let what = "a variant with fields in an enum that derives ValueEnum";
                return refuse(source, variant.start, what);
            }
            let mut name = casing.apply(unraw(&variant.name));
            for entry in entries(source, &variant.attrs, &[ClapAttr::Value])? {
                match literal(source, entry.given) {
                    Some(given) if entry.key == "name" => name = given,
                    _ => {
                        let what = format!("#[value({} …)] on a variant", entry.key);
                        return refuse(source, source.offset(entry.at), &what);
                    }
                }
            }
            let help = help(source, &variant.attrs)?.map(|help| help.short);
            rows.push((variant.name.as_str(), name, help));
        }
        let documented = rows.iter().filter(|row| row.2.is_some()).count();
        let mut code = self.open_impl("ValueEnum");
        code.function("fn value_variants<'a>", &[], "&'a [Self]", None);
        let paths: Vec<String> = rows.iter().map(|row| format!("Self::{}", row.0)).collect();
        code.array("&[", &paths, "]");
        code.close("}");
        code.blank();
        let ret = "Option<::clap::builder::PossibleValue>";
        code.function("fn to_possible_value", &["&self"], ret, None);
        let binding = if documented == 0 {
            "name"
        } else {
            "(name, help)"
        };
        code.open(&format!("let {binding} = match self {{"));
        for (variant, name, help) in &rows {
            let name = quote(name);
            let arm = format!("Self::{variant} => ");
            let value = match help {
                None if documented == 0 => name,
                None => format!("({name}, None)"),
                Some(help) => {
                    // rustfmt keeps a tuple on one line up to the width it keeps a call's
                    // arguments on one, so a longer text goes into a constant.
                    let all = documented == rows.len();
                    let lead = name.len() + if all { 2 } else { 8 };
                    let shout = Casing::ScreamingSnake.apply(variant);
                    let literal = quote(help);
                    let text = if lead + literal.chars().count() <= CHAIN {
                        literal
                    } else {
                        let name = self.define(format!("HELP_{shout}"))?;
                        self.consts.push((name.clone(), help.clone()));
                        name
                    };
                    if all {
                        format!("({name}, {text})")
                    } else {
                        format!("({name}, Some({text}))")
                    }
                }
            };
            code.line(&format!("{arm}{value},"));
        }
        code.close("};");
        let new = "::clap::builder::PossibleValue::new(name)";
        if documented == 0 {
            code.line(&format!("Some({new})"));
        } else {
            code.line(&format!("Some({new}.help(help))"));
        }
        code.close("}");
        code.close("}");
        self.items.push(code);
        Ok(())
    }
}

/// Writes the impls of the derive of clap that `item` has into `code`, the block of the item,
/// and notes the helpers they call in `needs`.
pub(crate) fn implement(
    source: &Source<'_>,
    item: &Item,
    derive: ClapDerive,
    code: &mut Code,
    needs: &mut BTreeSet<Piece>,
) -> Result<(), Error> {
    let mut writer = Writer {
        source,
        item,
        needs,
        base: code.nested(),
        consts: Vec::new(),
        items: Vec::new(),
        used: BTreeSet::new(),
        defined: BTreeSet::new(),
    };
    if !item.generics.params.is_empty() || !item.generics.predicates.is_empty() {
        return writer.refuse("generics on an item with a derive of clap");
    }
    // Other crates have derives of these names too.
    if !(0..source.tokens.len()).any(|index| source.is(index, "clap")) {
        let what = format!(
            "derive({}) in a file that does not name clap",
            derive.name()
        );
        return writer.refuse(&what);
    }
    match (derive, &item.data) {
        (ClapDerive::Parser | ClapDerive::Args, Data::Struct(Fields::Named(fields))) => {
            writer.structure(fields, derive == ClapDerive::Parser)?;
        }
        (ClapDerive::Subcommand, Data::Enum(variants)) => writer.subcommands(variants)?,
        (ClapDerive::ValueEnum, Data::Enum(variants)) => writer.values(variants)?,
        _ => {
            let what = format!("derive({}) on an item of this shape", derive.name());
            return writer.refuse(&what);
        }
    }
    let taken = writer
        .defined
        .iter()
        .map(String::as_str)
        .chain(LOCALS)
        .find(|name| writer.used.contains(*name));
    if let Some(name) = taken {
        let what = format!("an attribute value that names `{name}`, which generated code defines");
        return writer.refuse(&what);
    }
    for (name, text) in &writer.consts {
        code.text_constant(name, text);
    }
    let mut first = writer.consts.is_empty();
    for part in &writer.items {
        if !first {
            code.blank();
        }
        first = false;
        code.append(part);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expand::expand;

    #[test]
    fn names_are_cased_as_the_derive_cases_them() {
        assert_eq!(Casing::Kebab.apply("LandCheck"), "land-check");
        assert_eq!(Casing::Kebab.apply("HTTPServer2Go"), "http-server2-go");
        assert_eq!(
            Casing::Kebab.apply("max_conflict_bytes"),
            "max-conflict-bytes"
        );
        assert_eq!(Casing::Snake.apply("GitHub"), "git_hub");
        assert_eq!(Casing::ScreamingSnake.apply("dry_run"), "DRY_RUN");
        assert!(Casing::from_name("snake_case").is_some());
        assert!(Casing::from_name("no_such_case").is_none());
    }

    #[test]
    fn a_struct_of_arguments_gets_its_impls() {
        let src = "use clap::Args;\n\n/// Where to look.\n///\n/// More of it.\n#[derive(Args, Debug)]\npub struct At {\n    \
                   /// The place.\n    #[arg(long, short = 'p', value_name = \"DIR\")]\n    place: Option<String>,\n    \
                   /// How many.\n    #[arg(long, default_value_t = 3)]\n    count: u32,\n    names: Vec<String>,\n    \
                   #[arg(long)]\n    force: bool,\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.contains(
            "#[derive(Debug)]\npub struct At {\n    /// The place.\n    place: Option<String>,\n"
        ));
        assert!(!out.contains("use clap::Args;"));
        assert!(out.contains("let members = [\"place\", \"count\", \"names\", \"force\"];"));
        assert!(out.contains("::clap::ArgGroup::new(\"At\").multiple(true).args(members)"));
        assert!(out.contains(
            ".help(\"The place\")\n            .long(\"place\")\n            .short('p')"
        ));
        assert!(out.contains(".default_value(default_count())"));
        assert!(out.contains("TEXT.get_or_init(|| u32::to_string(&3))"));
        assert!(out.contains(".num_args(1..)"));
        assert!(out.contains(".action(::clap::ArgAction::SetTrue)"));
        assert!(out.contains(".about(\"Where to look\")"));
        assert!(out.contains(".long_about(\"Where to look.\\n\\nMore of it.\")"));
        assert!(out.contains("count: __clap_support::required(matches, \"count\")?,"));
        assert!(out.contains("names: __clap_support::many(matches, \"names\"),"));
        assert!(out.contains("\nmod __clap_support {\n"));
        assert_eq!(expand(&out).expect("it expands again"), out);
    }

    #[test]
    fn an_enum_of_subcommands_gets_its_impls() {
        let src = "#[derive(clap::Subcommand)]\nenum Do {\n    /// Starts.\n    Start {\n        #[arg(long)]\n        \
                   fast: bool,\n    },\n    #[command(name = \"halt\")]\n    Stop,\n    #[command(subcommand)]\n    \
                   More(More),\n    Plain(At),\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.starts_with(
            "enum Do {\n    /// Starts.\n    Start { fast: bool },\n    Stop,\n    More(More),\n"
        ));
        assert!(out.contains(
            "const SUBCOMMANDS: [&str; 4] = [\"start\", \"halt\", \"more\", \"plain\"];"
        ));
        assert!(out.contains("\"halt\" => Ok(Self::Stop),"));
        assert!(out.contains("__clap_support::subcommands::<More>(command, update)"));
        assert!(out.contains("__clap_support::args::<At>(command, update)"));
        assert!(out.contains("let Do::Start { fast } = command else {"));
        assert!(out.contains("Self::Stop => {}"));
    }

    #[test]
    fn an_enum_of_values_gets_its_impl() {
        let src = "#[derive(clap::ValueEnum, Clone)]\n#[value(rename_all = \"snake_case\")]\nenum Kind {\n    \
                   /// The hub.\n    GitHub,\n    #[value(name = \"lab\")]\n    GitLab,\n}\n";
        let out = expand(src).expect("it expands");
        assert!(out.starts_with(
            "#[derive(Clone)]\nenum Kind {\n    /// The hub.\n    GitHub,\n    GitLab,\n}\n"
        ));
        assert!(out.contains("&[Self::GitHub, Self::GitLab]"));
        assert!(out.contains("Self::GitHub => (\"git_hub\", Some(\"The hub\")),"));
        assert!(out.contains("Self::GitLab => (\"lab\", None),"));
    }

    #[test]
    fn what_is_not_supported_is_refused() {
        let cases = [
            (
                "#[derive(clap::Args)]\nstruct A<T> {\n    a: T,\n}\n",
                "generics",
            ),
            (
                "#[derive(clap::Args)]\nstruct A {\n    #[arg(skip)]\n    a: u8,\n}\n",
                "#[arg(skip",
            ),
            (
                "#[derive(clap::Args)]\n#[group(skip)]\nstruct A {\n    a: u8,\n}\n",
                "#[group(",
            ),
            (
                "#[derive(clap::Args)]\nstruct A {\n    a: Option<Option<u8>>,\n}\n",
                "Option",
            ),
            (
                "#[derive(clap::Args)]\nstruct A {\n    #[arg(long = arg)]\n    a: u8,\n}\n",
                "names `arg`",
            ),
            (
                "#[derive(clap::Subcommand)]\nenum A {\n    #[command(external_subcommand)]\n    B(Vec<String>),\n}\n",
                "external_subcommand",
            ),
            (
                "#[derive(clap::ValueEnum)]\nenum A {\n    B(u8),\n}\n",
                "a variant with fields",
            ),
            (
                "#[derive(Parser)]\nstruct A {\n    a: u8,\n}\n",
                "does not name clap",
            ),
        ];
        for (src, what) in cases {
            let error = expand(src).expect_err(src).to_string();
            assert!(error.contains("unsupported"), "{error}");
            assert!(error.contains(what), "{error}");
        }
    }
}
