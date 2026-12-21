//! An item as the derive sees it: names after renaming, and each serde attribute resolved.
//!
//! This is where the expander decides what it supports. Every attribute, shape or combination
//! that the workspace does not use is refused here with an error that names it, so that
//! nothing is expanded by guesswork.
//!
//! The `rename_all` rules follow serde_derive's (MIT OR Apache-2.0); see `NOTICE.md`.

use crate::error::Error;
use crate::lex::Kind;
use crate::parse::{Source, collapse};
use crate::syntax::{Attr, AttrKind, Data, Fields, Item, MacroEnum, ParamKind, Range, Variant};

/// A rule of `rename_all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameRule {
    /// `lowercase`.
    Lower,
    /// `UPPERCASE`.
    Upper,
    /// `PascalCase`.
    Pascal,
    /// `camelCase`.
    Camel,
    /// `snake_case`.
    Snake,
    /// `SCREAMING_SNAKE_CASE`.
    ScreamingSnake,
    /// `kebab-case`.
    Kebab,
    /// `SCREAMING-KEBAB-CASE`.
    ScreamingKebab,
}

impl RenameRule {
    /// The rule that `rename_all = "name"` names.
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "lowercase" => Self::Lower,
            "UPPERCASE" => Self::Upper,
            "PascalCase" => Self::Pascal,
            "camelCase" => Self::Camel,
            "snake_case" => Self::Snake,
            "SCREAMING_SNAKE_CASE" => Self::ScreamingSnake,
            "kebab-case" => Self::Kebab,
            "SCREAMING-KEBAB-CASE" => Self::ScreamingKebab,
            _ => return None,
        })
    }

    /// The serde name of a variant written `variant`, which is in `PascalCase`.
    pub(crate) fn apply_to_variant(self, variant: &str) -> String {
        let snake = || {
            let mut snake = String::new();
            for (index, ch) in variant.char_indices() {
                if index > 0 && ch.is_uppercase() {
                    snake.push('_');
                }
                snake.push(ch.to_ascii_lowercase());
            }
            snake
        };
        match self {
            Self::Pascal => variant.to_owned(),
            Self::Lower => variant.to_ascii_lowercase(),
            Self::Upper => variant.to_ascii_uppercase(),
            Self::Camel => lower_first(variant),
            Self::Snake => snake(),
            Self::ScreamingSnake => snake().to_ascii_uppercase(),
            Self::Kebab => snake().replace('_', "-"),
            Self::ScreamingKebab => snake().to_ascii_uppercase().replace('_', "-"),
        }
    }

    /// The serde name of a field written `field`, which is in `snake_case`.
    pub(crate) fn apply_to_field(self, field: &str) -> String {
        let pascal = || {
            let mut pascal = String::new();
            let mut capitalize = true;
            for ch in field.chars() {
                if ch == '_' {
                    capitalize = true;
                } else if capitalize {
                    pascal.push(ch.to_ascii_uppercase());
                    capitalize = false;
                } else {
                    pascal.push(ch);
                }
            }
            pascal
        };
        match self {
            Self::Lower | Self::Snake => field.to_owned(),
            Self::Upper | Self::ScreamingSnake => field.to_ascii_uppercase(),
            Self::Pascal => pascal(),
            Self::Camel => lower_first(&pascal()),
            Self::Kebab => field.replace('_', "-"),
            Self::ScreamingKebab => field.to_ascii_uppercase().replace('_', "-"),
        }
    }
}

/// `text` with its first character in ASCII lower case.
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// What a field takes when the input does not hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Missing {
    /// No `default` attribute: an error, unless the field's type reads from nothing.
    Required,
    /// `#[serde(default)]`: `Default::default()`.
    Default,
    /// `#[serde(default = "path")]`: what the function at the path returns.
    Path(String),
}

/// A field with its serde attributes resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldModel {
    /// How the field is accessed: its name as written, or its index in a tuple.
    pub(crate) member: String,
    /// Its serde name.
    pub(crate) key: String,
    /// The tokens of its type.
    pub(crate) ty: Range,
    /// What it takes when the input does not hold it.
    pub(crate) missing: Missing,
    /// The path of `skip_serializing_if`.
    pub(crate) skip_if: Option<String>,
    /// The function that serializes it, from `with`.
    pub(crate) serialize_with: Option<String>,
    /// The function that deserializes it, from `with` or `deserialize_with`.
    pub(crate) deserialize_with: Option<String>,
    /// Whether it is `#[serde(flatten)]`.
    pub(crate) flatten: bool,
    /// The lifetimes its value borrows from the input.
    pub(crate) borrowed: Vec<String>,
}

/// A variant's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// No fields.
    Unit,
    /// One unnamed field.
    Newtype,
    /// Named fields.
    Named,
}

/// A variant with its serde name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VariantModel {
    /// Its name as written.
    pub(crate) ident: String,
    /// Its serde name.
    pub(crate) key: String,
    /// Its shape.
    pub(crate) style: Style,
    /// Its fields.
    pub(crate) fields: Vec<FieldModel>,
}

/// The body of an item the expander supports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Body {
    /// A struct with named fields.
    Struct(Vec<FieldModel>),
    /// `#[serde(transparent)]` on a struct with one unnamed field.
    Transparent(FieldModel),
    /// A struct with unnamed fields and no `transparent`: a newtype struct with one, a tuple
    /// struct with more. Its fields take no serde attribute.
    Tuple(Vec<FieldModel>),
    /// An enum; `tag` is the key of an internally tagged one.
    Enum {
        /// The variants, in order.
        variants: Vec<VariantModel>,
        /// The tag's key, for `#[serde(tag = "…")]`.
        tag: Option<String>,
    },
    /// The enum of a `macro_rules!` transcriber.
    MacroEnum(MacroEnum),
}

/// An item with everything the generators need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Model {
    /// The item's name as written.
    pub(crate) ident: String,
    /// Its serde name.
    pub(crate) name: String,
    /// The text of `expecting`, if the attribute is there.
    pub(crate) expecting: Option<String>,
    /// Whether an unknown field is an error.
    pub(crate) deny_unknown_fields: bool,
    /// The declarations of its generic parameters, as an impl header repeats them.
    pub(crate) param_decls: Vec<String>,
    /// The names of its generic parameters, as the type's arguments.
    pub(crate) param_names: Vec<String>,
    /// The names of its type parameters.
    pub(crate) type_params: Vec<String>,
    /// Its `#[cfg(…)]` attributes as written, which its impls repeat.
    pub(crate) cfgs: Vec<String>,
    /// Its body.
    pub(crate) body: Body,
}

/// One entry of a `#[serde(...)]` attribute, once its key is known.
enum Entry {
    /// The key alone.
    Flag,
    /// The key with a string value.
    Value(String),
}

/// The serde attributes of one container, variant or field, as key and optional value.
struct Metas<'s, 'a> {
    source: &'s Source<'a>,
    /// Each entry: the key's token index, the key, and the string value if it has one.
    entries: Vec<(usize, &'a str, Option<String>)>,
}

impl<'s, 'a> Metas<'s, 'a> {
    /// Reads the `#[serde(…)]` attributes among `attrs` and refuses the other attributes
    /// that would change what a derive does.
    fn read(source: &'s Source<'a>, attrs: &[Attr], place: &str) -> Result<Self, Error> {
        let mut entries = Vec::new();
        for attr in attrs {
            let refuse = |what: &str| {
                let message = format!("unsupported: {what} on a {place} of a serde derive");
                Err(Error::at(source.src, attr.start, message))
            };
            match &attr.kind {
                AttrKind::Serde(arguments) => {
                    for part in source.split(*arguments, false) {
                        let key = source.text(part.lo);
                        let bare = part.hi == part.lo + 1;
                        let valued = part.hi == part.lo + 3
                            && source.is(part.lo + 1, "=")
                            && source.kind(part.lo + 2) == Some(Kind::Str);
                        let value = if bare {
                            None
                        } else if valued {
                            unquote(source.text(part.lo + 2))
                        } else {
                            None
                        };
                        if !bare && value.is_none() {
                            let text = collapse(source.range_text(part));
                            let message = format!("unsupported: #[serde({text})] on a {place}");
                            return Err(source.error(part.lo, message));
                        }
                        entries.push((part.lo, key, value));
                    }
                }
                AttrKind::Cfg if place != "container" => return refuse("#[cfg]"),
                AttrKind::CfgAttr(true) => return refuse("#[cfg_attr] that names serde"),
                AttrKind::Other(name) if name == "deprecated" => return refuse("#[deprecated]"),
                AttrKind::Other(name) if name == "repr" && place == "container" => {
                    let text = &source.src[attr.start..attr.end];
                    if text.contains("packed") {
                        return refuse("#[repr(packed)]");
                    }
                }
                _ => {}
            }
        }
        Ok(Self { source, entries })
    }

    /// Takes the entry for `key` out, if there is one.
    fn take(&mut self, key: &str) -> Result<Option<Entry>, Error> {
        let Some(position) = self.entries.iter().position(|entry| entry.1 == key) else {
            return Ok(None);
        };
        let (at, _, value) = self.entries.remove(position);
        if self.entries.iter().any(|entry| entry.1 == key) {
            let message = format!("unsupported: duplicate serde attribute `{key}`");
            return Err(self.source.error(at, message));
        }
        Ok(Some(value.map_or(Entry::Flag, Entry::Value)))
    }

    /// Takes the bare flag `key` out; an entry with a value is refused.
    fn flag(&mut self, key: &str) -> Result<bool, Error> {
        let at = self
            .entries
            .iter()
            .find(|entry| entry.1 == key)
            .map(|entry| entry.0);
        match self.take(key)? {
            None => Ok(false),
            Some(Entry::Flag) => Ok(true),
            Some(Entry::Value(_)) => {
                let message = format!("unsupported: #[serde({key} = \"…\")]");
                Err(self.source.error(at.unwrap_or(0), message))
            }
        }
    }

    /// Takes the string value of `key` out; a bare entry is refused.
    fn value(&mut self, key: &str) -> Result<Option<String>, Error> {
        let at = self
            .entries
            .iter()
            .find(|entry| entry.1 == key)
            .map(|entry| entry.0);
        match self.take(key)? {
            None => Ok(None),
            Some(Entry::Value(value)) => Ok(Some(value)),
            Some(Entry::Flag) => {
                let message = format!("unsupported: #[serde({key})] without a value");
                Err(self.source.error(at.unwrap_or(0), message))
            }
        }
    }

    /// Refuses whatever has not been taken out.
    fn finish(self, place: &str) -> Result<(), Error> {
        match self.entries.first() {
            None => Ok(()),
            Some((at, key, _)) => {
                let message = format!("unsupported: serde attribute `{key}` on a {place}");
                Err(self.source.error(*at, message))
            }
        }
    }
}

/// The value of a string literal token, or none if it has an escape the expander does not read.
pub(crate) fn unquote(literal: &str) -> Option<String> {
    if let Some(raw) = literal.strip_prefix('r') {
        let body = raw.trim_matches('#');
        return Some(body.strip_prefix('"')?.strip_suffix('"')?.to_owned());
    }
    let body = literal.strip_prefix('"')?.strip_suffix('"')?;
    let mut value = String::new();
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            value.push(ch);
            continue;
        }
        if chars.next_if_eq(&'\n').is_some() {
            // A backslash at the end of a line takes the white space up to the next text along.
            while chars
                .next_if(|next| matches!(next, ' ' | '\t' | '\n' | '\r'))
                .is_some()
            {}
            continue;
        }
        value.push(match chars.next()? {
            '"' => '"',
            '\\' => '\\',
            '\'' => '\'',
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            _ => return None,
        });
    }
    Some(value)
}

/// A field or variant name without the `r#` of a raw identifier.
fn unraw(ident: &str) -> &str {
    ident.strip_prefix("r#").unwrap_or(ident)
}

/// Resolves the variants of an enum; `tag` is the tag of an internally tagged one.
fn resolve_variants(
    source: &Source<'_>,
    variants: &[Variant],
    rule: Option<RenameRule>,
    tag: Option<&str>,
) -> Result<Vec<VariantModel>, Error> {
    let mut models = Vec::new();
    for variant in variants {
        Metas::read(source, &variant.attrs, "variant")?.finish("variant")?;
        let ident = unraw(&variant.name);
        let key = rule.map_or_else(|| ident.to_owned(), |rule| rule.apply_to_variant(ident));
        let (style, fields) = match &variant.fields {
            Fields::Unit => (Style::Unit, Vec::new()),
            Fields::Tuple(fields) if fields.len() == 1 => {
                let field = &fields[0];
                let model = resolve_field(source, &field.attrs, "0", field.ty, None, false)?;
                (Style::Newtype, vec![model])
            }
            Fields::Tuple(_) => {
                let message = "unsupported: a tuple variant";
                return Err(Error::at(source.src, variant.start, message));
            }
            Fields::Named(fields) => {
                let mut models = Vec::new();
                for field in fields {
                    let name = field.name.as_deref().unwrap_or_default();
                    let model = resolve_field(source, &field.attrs, name, field.ty, None, false)?;
                    models.push(model);
                }
                (Style::Named, models)
            }
        };
        if let Some(tag) = tag {
            if style == Style::Newtype {
                let message = "unsupported: a newtype variant in an internally tagged enum";
                return Err(Error::at(source.src, variant.start, message));
            }
            if fields.iter().any(|field| field.key == tag) {
                let message = "unsupported: a field named like the enum's tag";
                return Err(Error::at(source.src, variant.start, message));
            }
        }
        models.push(VariantModel {
            ident: variant.name.clone(),
            key,
            style,
            fields,
        });
    }
    Ok(models)
}

/// The serde attributes of a container.
struct Container {
    rename: Option<String>,
    expecting: Option<String>,
    deny_unknown_fields: bool,
    transparent: bool,
    tag: Option<String>,
    rule: Option<RenameRule>,
}

/// Resolves the fields or variants of `item`, or says what is not supported.
fn resolve_body(source: &Source<'_>, item: &Item, container: &Container) -> Result<Body, Error> {
    let refuse = |message: &str| {
        Err(Error::at(
            source.src,
            item.start,
            format!("unsupported: {message}"),
        ))
    };
    let body = match &item.data {
        Data::MacroEnum(shape) => {
            let plain = container.rename.is_none()
                && container.expecting.is_none()
                && container.tag.is_none()
                && container.rule.is_none();
            if !plain || container.deny_unknown_fields || container.transparent {
                return refuse("a serde attribute on an enum in a macro_rules! body");
            }
            Body::MacroEnum(shape.clone())
        }
        Data::Struct(Fields::Named(fields)) => {
            if container.transparent || container.tag.is_some() {
                return refuse("transparent or tag on a struct with named fields");
            }
            let mut models = Vec::new();
            for field in fields {
                let name = field.name.as_deref().unwrap_or_default();
                models.push(resolve_field(
                    source,
                    &field.attrs,
                    name,
                    field.ty,
                    container.rule,
                    true,
                )?);
            }
            check_flatten(source, item, &models, container.deny_unknown_fields)?;
            Body::Struct(models)
        }
        Data::Struct(Fields::Tuple(fields)) if fields.len() == 1 && container.transparent => {
            if container.rename.is_some()
                || container.expecting.is_some()
                || container.deny_unknown_fields
                || container.rule.is_some()
            {
                return refuse("another serde attribute beside transparent");
            }
            let mut model =
                resolve_field(source, &fields[0].attrs, "0", fields[0].ty, None, false)?;
            model.borrowed.clear();
            Body::Transparent(model)
        }
        Data::Struct(Fields::Tuple(fields)) => {
            if container.transparent {
                return refuse("transparent on a struct with more than one unnamed field");
            }
            if container.tag.is_some() || container.deny_unknown_fields || container.rule.is_some()
            {
                return refuse("tag, rename_all or deny_unknown_fields on a tuple struct");
            }
            if fields.is_empty() {
                return refuse("a tuple struct without fields");
            }
            let mut models = Vec::new();
            for (index, field) in fields.iter().enumerate() {
                let member = index.to_string();
                models.push(resolve_field(
                    source,
                    &field.attrs,
                    &member,
                    field.ty,
                    None,
                    false,
                )?);
            }
            Body::Tuple(models)
        }
        Data::Struct(Fields::Unit) => return refuse("a unit struct"),
        Data::Enum(variants) => {
            if container.transparent {
                return refuse("transparent on an enum");
            }
            if variants.is_empty() {
                return refuse("an enum without variants");
            }
            if !item.generics.params.is_empty() {
                return refuse("a generic enum");
            }
            Body::Enum {
                variants: resolve_variants(
                    source,
                    variants,
                    container.rule,
                    container.tag.as_deref(),
                )?,
                tag: container.tag.clone(),
            }
        }
    };
    Ok(body)
}

/// Resolves `item` into what the generators need, or says what is not supported.
pub(crate) fn resolve(source: &Source<'_>, item: &Item) -> Result<Model, Error> {
    let refuse = |message: &str| {
        Err(Error::at(
            source.src,
            item.start,
            format!("unsupported: {message}"),
        ))
    };
    let mut metas = Metas::read(source, &item.attrs, "container")?;
    let container = Container {
        rename: metas.value("rename")?,
        expecting: metas.value("expecting")?,
        deny_unknown_fields: metas.flag("deny_unknown_fields")?,
        transparent: metas.flag("transparent")?,
        tag: metas.value("tag")?,
        rule: match metas.value("rename_all")? {
            None => None,
            Some(name) => match RenameRule::from_name(&name) {
                Some(rule) => Some(rule),
                None => return refuse(&format!("rename_all = {name:?}")),
            },
        },
    };
    metas.finish("container")?;
    if !item.generics.predicates.is_empty() {
        return refuse("a where clause on an item that derives a serde trait");
    }
    if item
        .generics
        .params
        .iter()
        .any(|param| param.kind == ParamKind::Const)
    {
        return refuse("a const parameter on an item that derives a serde trait");
    }
    let body = resolve_body(source, item, &container)?;
    let borrows = match &body {
        Body::Struct(fields) | Body::Tuple(fields) => {
            fields.iter().any(|field| !field.borrowed.is_empty())
        }
        Body::Enum { variants, .. } => variants
            .iter()
            .flat_map(|variant| &variant.fields)
            .any(|field| !field.borrowed.is_empty()),
        Body::Transparent(_) | Body::MacroEnum(_) => false,
    };
    if item.deserialize
        && borrows
        && item
            .generics
            .params
            .iter()
            .any(|p| p.kind == ParamKind::Type)
    {
        return refuse("a borrowed field in a struct with type parameters");
    }
    let params = &item.generics.params;
    let cfgs = item
        .attrs
        .iter()
        .filter(|attr| attr.kind == AttrKind::Cfg)
        .map(|attr| collapse(&source.src[attr.start..attr.end]))
        .collect();
    Ok(Model {
        ident: item.name.clone(),
        name: container
            .rename
            .unwrap_or_else(|| unraw(&item.name).to_owned()),
        expecting: container.expecting,
        deny_unknown_fields: container.deny_unknown_fields,
        param_decls: params.iter().map(|param| param.decl.clone()).collect(),
        param_names: params.iter().map(|param| param.name.clone()).collect(),
        type_params: params
            .iter()
            .filter(|param| param.kind == ParamKind::Type)
            .map(|param| param.name.clone())
            .collect(),
        cfgs,
        body,
    })
}

/// Resolves one field. `full` says that it is a field of a struct, where every supported field
/// attribute may stand; a field of a variant takes none.
fn resolve_field(
    source: &Source<'_>,
    attrs: &[Attr],
    name: &str,
    ty: Range,
    rule: Option<RenameRule>,
    full: bool,
) -> Result<FieldModel, Error> {
    let place = if full {
        "field"
    } else {
        "field of a variant or of a tuple"
    };
    let mut metas = Metas::read(source, attrs, place)?;
    let mut model = FieldModel {
        member: name.to_owned(),
        key: rule.map_or_else(
            || unraw(name).to_owned(),
            |rule| rule.apply_to_field(unraw(name)),
        ),
        ty,
        missing: Missing::Required,
        skip_if: None,
        serialize_with: None,
        deserialize_with: None,
        flatten: false,
        borrowed: Vec::new(),
    };
    let mut explicit_borrow = false;
    if full {
        if let Some(key) = metas.value("rename")? {
            model.key = key;
        }
        match metas.take("default")? {
            None => {}
            Some(Entry::Flag) => model.missing = Missing::Default,
            Some(Entry::Value(path)) => model.missing = Missing::Path(path),
        }
        model.skip_if = metas.value("skip_serializing_if")?;
        model.deserialize_with = metas.value("deserialize_with")?;
        if let Some(module) = metas.value("with")? {
            if model.deserialize_with.is_some() {
                return Err(source.error(ty.lo, "unsupported: with beside deserialize_with"));
            }
            model.serialize_with = Some(format!("{module}::serialize"));
            model.deserialize_with = Some(format!("{module}::deserialize"));
        }
        model.flatten = metas.flag("flatten")?;
        explicit_borrow = metas.flag("borrow")?;
    }
    metas.finish(place)?;
    let lifetimes = lifetimes_of(source, ty);
    if explicit_borrow {
        if lifetimes.is_empty() {
            return Err(source.error(ty.lo, "unsupported: borrow on a field without a lifetime"));
        }
        if (ty.lo..ty.hi).any(|index| matches!(source.text(index), "Cow" | "dyn" | "fn" | "impl")) {
            let message = "unsupported: borrow on a Cow, a trait object or a function pointer";
            return Err(source.error(ty.lo, message));
        }
        model.borrowed = lifetimes;
    } else if is_implicitly_borrowed(source, ty) {
        model.borrowed = lifetimes;
    }
    Ok(model)
}

/// The distinct lifetimes named in the type `ty`, in order of first use.
fn lifetimes_of(source: &Source<'_>, ty: Range) -> Vec<String> {
    let mut lifetimes: Vec<String> = Vec::new();
    for index in ty.lo..ty.hi {
        let text = source.text(index);
        if source.kind(index) == Some(Kind::Lifetime)
            && !lifetimes.iter().any(|known| known == text)
        {
            lifetimes.push(text.to_owned());
        }
    }
    lifetimes
}

/// Whether serde borrows a field of type `ty` without being asked: `&str` and `&[u8]`,
/// bare or in an `Option`.
fn is_implicitly_borrowed(source: &Source<'_>, ty: Range) -> bool {
    let text: Vec<&str> = (ty.lo..ty.hi).map(|index| source.text(index)).collect();
    let reference = |tokens: &[&str]| match tokens {
        ["&", rest @ ..] | ["&", _, rest @ ..] if rest == ["str"] || rest == ["[", "u8", "]"] => {
            tokens.len() == rest.len() + 1 || tokens[1].starts_with('\'')
        }
        _ => false,
    };
    if reference(&text) {
        return true;
    }
    let Some(close) = text.len().checked_sub(1) else {
        return false;
    };
    let Some(open) = text.iter().position(|token| *token == "<") else {
        return false;
    };
    open > 0
        && text[open - 1] == "Option"
        && text[close] == ">"
        && reference(&text[open + 1..close])
}

/// Checks the rules of `flatten` that the expander relies on.
fn check_flatten(
    source: &Source<'_>,
    item: &Item,
    fields: &[FieldModel],
    deny_unknown_fields: bool,
) -> Result<(), Error> {
    for field in fields.iter().filter(|field| field.flatten) {
        let refuse =
            |message: &str| Err(source.error(field.ty.lo, format!("unsupported: {message}")));
        let plain = field.missing == Missing::Required
            && field.skip_if.is_none()
            && field.deserialize_with.is_none();
        if !plain {
            return refuse("another serde attribute beside flatten");
        }
        if item.deserialize && deny_unknown_fields {
            return refuse("flatten in a struct that denies unknown fields");
        }
        if item.deserialize && source.is(field.ty.lo, "Option") {
            return refuse("flatten of an Option, which needs serde's private API");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{RenameRule, unquote};

    #[test]
    fn rename_rules_match_serde() {
        let variant = "VeryTasty";
        assert_eq!(RenameRule::Lower.apply_to_variant(variant), "verytasty");
        assert_eq!(RenameRule::Upper.apply_to_variant(variant), "VERYTASTY");
        assert_eq!(RenameRule::Pascal.apply_to_variant(variant), "VeryTasty");
        assert_eq!(RenameRule::Camel.apply_to_variant(variant), "veryTasty");
        assert_eq!(RenameRule::Snake.apply_to_variant(variant), "very_tasty");
        assert_eq!(
            RenameRule::ScreamingSnake.apply_to_variant(variant),
            "VERY_TASTY"
        );
        assert_eq!(RenameRule::Kebab.apply_to_variant(variant), "very-tasty");
        assert_eq!(
            RenameRule::ScreamingKebab.apply_to_variant(variant),
            "VERY-TASTY"
        );
        assert_eq!(RenameRule::Snake.apply_to_variant("Z42"), "z42");
        let field = "very_tasty";
        assert_eq!(RenameRule::Lower.apply_to_field(field), "very_tasty");
        assert_eq!(RenameRule::Upper.apply_to_field(field), "VERY_TASTY");
        assert_eq!(RenameRule::Pascal.apply_to_field(field), "VeryTasty");
        assert_eq!(RenameRule::Camel.apply_to_field(field), "veryTasty");
        assert_eq!(RenameRule::Snake.apply_to_field(field), "very_tasty");
        assert_eq!(
            RenameRule::ScreamingSnake.apply_to_field(field),
            "VERY_TASTY"
        );
        assert_eq!(RenameRule::Kebab.apply_to_field(field), "very-tasty");
        assert_eq!(
            RenameRule::ScreamingKebab.apply_to_field(field),
            "VERY-TASTY"
        );
    }

    #[test]
    fn string_literals_are_unquoted() {
        assert_eq!(unquote(r#""a\"b\\c""#).as_deref(), Some("a\"b\\c"));
        assert_eq!(unquote("r#\"a\"b\"#").as_deref(), Some("a\"b"));
        assert_eq!(unquote(r#""\u{1}""#), None);
    }
}
