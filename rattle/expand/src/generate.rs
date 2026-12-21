//! What the two generators share, and the `Serialize` impl.
//!
//! The impls make the calls serde's derive makes, in the same order and with the same names,
//! indices and lengths, so that every serializer sees what it saw before.

use std::collections::BTreeSet;

use crate::emit::{Code, quote};
use crate::error::Error;
use crate::lex::Kind;
use crate::model::{Body, FieldModel, Model, Style, VariantModel};
use crate::parse::{Source, collapse};
use crate::support::{MODULE, Piece};
use crate::syntax::{Item, Range};

/// The return type of `serialize`.
const SERIALIZE_RESULT: &str = "::core::result::Result<__S::Ok, __S::Error>";

/// The widest argument list rustfmt keeps on the line of its call.
const ARGUMENT_WIDTH: usize = 60;

/// The names generated function bodies bind; a path taken from a serde attribute must not
/// start with one, or the binding would hide what the path names.
const LOCALS: [&str; 18] = [
    "content",
    "data",
    "deserializer",
    "flattened",
    "formatter",
    "index",
    "key",
    "len",
    "map",
    "read",
    "required",
    "rest",
    "seq",
    "serializer",
    "slots",
    "state",
    "value",
    "variant",
];

/// One item being expanded, with what its impls need from the helper module.
pub(crate) struct Target<'a, 's> {
    /// The parsed file.
    pub(crate) source: &'a Source<'s>,
    /// The item as parsed.
    pub(crate) item: &'a Item,
    /// The item with its attributes resolved.
    pub(crate) model: &'a Model,
    /// The helper pieces the impls written so far call.
    pub(crate) needs: BTreeSet<Piece>,
}

impl Target<'_, '_> {
    /// An error at the item, for something the expander does not support.
    pub(crate) fn refuse(&self, what: &str) -> Error {
        Error::at(
            self.source.src,
            self.item.start,
            format!("unsupported: {what}"),
        )
    }

    /// The item's type with its generic arguments, such as `Envelope<T>`.
    pub(crate) fn self_ty(&self) -> String {
        let model = self.model;
        if model.param_names.is_empty() {
            model.ident.clone()
        } else {
            format!("{}<{}>", model.ident, model.param_names.join(", "))
        }
    }

    /// The generics of an impl for the item: the parameter declarations, and the item's type
    /// with its arguments. A lifetime that the impl names nowhere else is left out and
    /// written `'_` in the type, as clippy asks; `named` lists the lifetimes the impl does name.
    pub(crate) fn impl_generics(&self, named: &[&str]) -> (Vec<String>, String) {
        let model = self.model;
        let mut decls = Vec::new();
        let mut args = Vec::new();
        for (decl, name) in model.param_decls.iter().zip(&model.param_names) {
            if name.starts_with('\'') && decl == name && !named.contains(&name.as_str()) {
                args.push("'_");
            } else {
                decls.push(decl.clone());
                args.push(name);
            }
        }
        let ty = if args.is_empty() {
            model.ident.clone()
        } else {
            format!("{}<{}>", model.ident, args.join(", "))
        };
        (decls, ty)
    }

    /// The text of a field's type on one line.
    pub(crate) fn ty(&self, range: Range) -> String {
        collapse(self.source.range_text(range))
    }

    /// Whether the type parameter `param` occurs in the type at `range`, the way serde
    /// looks for it when it infers a bound: anywhere but inside a `PhantomData`.
    pub(crate) fn names_param(&self, range: Range, param: &str) -> Result<bool, Error> {
        let source = self.source;
        let mut index = range.lo;
        while index < range.hi {
            if source.is(index, "PhantomData") && source.is(index + 1, "<") {
                index = source.angle_close(index + 1)? + 1;
                continue;
            }
            let is_param = source.kind(index) == Some(Kind::Ident)
                && source.is(index, param)
                && !(index > range.lo && source.is(index - 1, ":"));
            if is_param {
                if source.is(index + 1, ":") {
                    let message = "unsupported: an associated type of a type parameter in a field";
                    return Err(source.error(index, message));
                }
                return Ok(true);
            }
            index += 1;
        }
        Ok(false)
    }

    /// The where-clause predicates `param: bound` for every type parameter that occurs in
    /// the type of a field `wanted` accepts.
    pub(crate) fn bounds(
        &self,
        bound: &str,
        wanted: impl Fn(&FieldModel) -> bool,
    ) -> Result<Vec<String>, Error> {
        let fields: Vec<&FieldModel> = match &self.model.body {
            Body::Struct(fields) | Body::Tuple(fields) => fields.iter().collect(),
            Body::Transparent(field) => vec![field],
            Body::Enum { variants, .. } => variants.iter().flat_map(|v| &v.fields).collect(),
            Body::MacroEnum(_) => Vec::new(),
        };
        let mut predicates = Vec::new();
        for param in &self.model.type_params {
            for field in fields.iter().filter(|field| wanted(field)) {
                if self.names_param(field.ty, param)? {
                    predicates.push(format!("{param}: {bound}"));
                    break;
                }
            }
        }
        Ok(predicates)
    }

    /// Refuses a path from a serde attribute that a generated binding would hide.
    pub(crate) fn check_path(&self, path: &str) -> Result<(), Error> {
        let first = path
            .trim_start_matches(':')
            .split("::")
            .next()
            .unwrap_or_default()
            .trim();
        if LOCALS.contains(&first) {
            let what =
                format!("the path `{path}` in a serde attribute starts with a name the impl binds");
            return Err(self.refuse(&what));
        }
        Ok(())
    }

    /// Refuses a serde attribute path on a generic item, whose helper types would have to
    /// repeat the item's parameters.
    pub(crate) fn check_with(&self, field: &FieldModel) -> Result<(), Error> {
        let with = field.serialize_with.is_some() || field.deserialize_with.is_some();
        if with && !self.model.param_names.is_empty() {
            return Err(self.refuse("with or deserialize_with on a field of a generic item"));
        }
        Ok(())
    }
}

/// The binding for the field `member` in a pattern: itself, unless the impl binds that name.
fn binding(member: &str) -> String {
    let plain = member.strip_prefix("r#").unwrap_or(member);
    if LOCALS.contains(&plain) {
        format!("{plain}_field")
    } else {
        member.to_owned()
    }
}

/// Writes the signature of `serialize` and opens its body.
fn open_serialize(code: &mut Code) {
    let head = "fn serialize<__S>";
    let bound = Some("__S: ::serde::Serializer");
    code.function(head, &["&self", "serializer: __S"], SERIALIZE_RESULT, bound);
}

/// Writes the wrapper types that serialize the fields with a `with` module.
fn wrappers(target: &Target<'_, '_>, fields: &[FieldModel], code: &mut Code) -> Result<(), Error> {
    for (index, field) in fields.iter().enumerate() {
        let Some(path) = &field.serialize_with else {
            continue;
        };
        target.check_with(field)?;
        target.check_path(path)?;
        code.line(&format!(
            "struct __SerializeWith{index}<'a>(&'a {});",
            target.ty(field.ty)
        ));
        code.blank();
        code.line("#[automatically_derived]");
        code.open(&format!(
            "impl ::serde::Serialize for __SerializeWith{index}<'_> {{"
        ));
        open_serialize(code);
        code.line(&format!("{path}(self.0, serializer)"));
        code.close("}");
        code.close("}");
        code.blank();
    }
    Ok(())
}

/// The expression that serializes the field at `index`, whose value is at `place`.
fn field_value(index: usize, field: &FieldModel, place: &str) -> String {
    if field.serialize_with.is_some() {
        format!("&__SerializeWith{index}({place})")
    } else {
        place.to_owned()
    }
}

/// Writes the body of `serialize` for a struct with named fields.
fn struct_body(
    target: &mut Target<'_, '_>,
    fields: &[FieldModel],
    code: &mut Code,
) -> Result<(), Error> {
    let name = quote(&target.model.name);
    for path in fields.iter().filter_map(|field| field.skip_if.as_ref()) {
        target.check_path(path)?;
    }
    if fields.iter().any(|field| field.flatten) {
        target.needs.insert(Piece::FlatSer);
        code.line("use ::serde::ser::SerializeMap as _;");
        code.line("let mut state = serializer.serialize_map(None)?;");
        for (index, field) in fields.iter().enumerate() {
            let place = format!("&self.{}", field.member);
            if field.flatten {
                code.line(&format!("{MODULE}::flatten({place}, &mut state)?;"));
                continue;
            }
            // The key is a reference to the literal: Rattle takes no `str` for a type parameter.
            let key = format!("&{}", quote(&field.key));
            let args = [key, field_value(index, field, &place)];
            if let Some(skip) = &field.skip_if {
                code.open(&format!("if !{skip}({place}) {{"));
                code.call("", "state.serialize_entry", &args, "?;");
                code.close("}");
            } else {
                code.call("", "state.serialize_entry", &args, "?;");
            }
        }
        code.line("state.end()");
        return Ok(());
    }
    let skippable = fields
        .iter()
        .filter(|field| field.skip_if.is_some())
        .count();
    let helper = fields
        .iter()
        .any(|field| field.skip_if.is_some() && field.serialize_with.is_none());
    if helper {
        target.needs.insert(Piece::Skip);
        code.line(&format!("use {MODULE}::SkipField as _;"));
    }
    code.line("use ::serde::ser::SerializeStruct as _;");
    let binding = if fields.is_empty() {
        "let state"
    } else {
        "let mut state"
    };
    if skippable == 0 {
        let args = [name, fields.len().to_string()];
        code.call(
            &format!("{binding} = "),
            "serializer.serialize_struct",
            &args,
            "?;",
        );
    } else {
        code.line(&format!("let mut len = {};", fields.len() - skippable));
        for field in fields {
            if let Some(skip) = &field.skip_if {
                let place = format!("&self.{}", field.member);
                let test = format!("!{skip}({place})");
                if test.len() <= ARGUMENT_WIDTH {
                    code.call("len += ", "usize::from", &[test], ";");
                } else {
                    code.open(&format!("len += usize::from(!{skip}("));
                    code.line(&format!("{place},"));
                    code.close("));");
                }
            }
        }
        let args = [name, "len".to_owned()];
        code.call(
            &format!("{binding} = "),
            "serializer.serialize_struct",
            &args,
            "?;",
        );
    }
    for (index, field) in fields.iter().enumerate() {
        let key = quote(&field.key);
        let place = format!("&self.{}", field.member);
        let value = field_value(index, field, &place);
        match &field.skip_if {
            None => code.call("", "state.serialize_field", &[key, value], "?;"),
            Some(skip) if field.serialize_with.is_none() => {
                code.call("", "state.field", &[key, value, skip.clone()], "?;");
            }
            Some(skip) => {
                code.open(&format!("if {skip}({place}) {{"));
                code.call("", "state.skip_field", std::slice::from_ref(&key), "?;");
                code.reopen("} else {");
                code.call("", "state.serialize_field", &[key, value], "?;");
                code.close("}");
            }
        }
    }
    code.line("state.end()");
    Ok(())
}

/// Writes the body of `serialize` for a struct with unnamed fields: a newtype struct writes
/// its one field as a newtype struct, a tuple struct each of its fields in order.
fn tuple_body(model: &Model, fields: &[FieldModel], code: &mut Code) {
    let name = quote(&model.name);
    if let [field] = fields {
        let args = [name, format!("&self.{}", field.member)];
        code.call("", "serializer.serialize_newtype_struct", &args, "");
        return;
    }
    code.line("use ::serde::ser::SerializeTupleStruct as _;");
    let args = [name, fields.len().to_string()];
    code.call(
        "let mut state = ",
        "serializer.serialize_tuple_struct",
        &args,
        "?;",
    );
    for field in fields {
        let value = format!("&self.{}", field.member);
        code.call("", "state.serialize_field", &[value], "?;");
    }
    code.line("state.end()");
}

/// Writes the pattern of a variant with named fields and opens the arm's block; returns the
/// bindings of the fields.
fn open_variant_arm(model: &Model, variant: &VariantModel, code: &mut Code) -> Vec<String> {
    let bindings: Vec<String> = variant
        .fields
        .iter()
        .map(|field| binding(&field.member))
        .collect();
    let patterns: Vec<String> = variant
        .fields
        .iter()
        .zip(&bindings)
        .map(|(field, bound)| {
            if *bound == field.member {
                bound.clone()
            } else {
                format!("{}: {bound}", field.member)
            }
        })
        .collect();
    let path = format!("{}::{}", model.ident, variant.ident);
    code.braced("", &path, &patterns, " => {");
    code.enter();
    bindings
}

/// The value written under an internally tagged enum's tag: a reference to the variant's quoted
/// `key`. A reference to the literal is a sized `&str`, where the literal alone would make
/// `str` the type that `serialize_field` is generic over, which Rattle cannot state. Both write
/// the same string.
fn tag_value(key: &str) -> String {
    format!("&{key}")
}

/// Writes the body of `serialize` for an enum.
fn enum_body(model: &Model, variants: &[VariantModel], tag: Option<&str>, code: &mut Code) {
    let name = quote(&model.name);
    let ident = &model.ident;
    if tag.is_none() && variants.iter().all(|variant| variant.style == Style::Unit) {
        code.open("let (index, name) = match self {");
        for (index, variant) in variants.iter().enumerate() {
            let key = quote(&variant.key);
            code.line(&format!("{ident}::{} => ({index}, {key}),", variant.ident));
        }
        code.close("};");
        code.call(
            "",
            "serializer.serialize_unit_variant",
            &[name, "index".into(), "name".into()],
            "",
        );
        return;
    }
    let structs = variants.iter().any(|variant| variant.style == Style::Named);
    if tag.is_some() {
        code.line("use ::serde::ser::SerializeStruct as _;");
    } else if structs {
        code.line("use ::serde::ser::SerializeStructVariant as _;");
    }
    code.open("match self {");
    for (index, variant) in variants.iter().enumerate() {
        let key = quote(&variant.key);
        let path = format!("{ident}::{}", variant.ident);
        let place = [name.clone(), index.to_string(), key.clone()];
        match (variant.style, tag) {
            (Style::Unit, None) => {
                code.arm_call(&path, "serializer.serialize_unit_variant", &place, "");
            }
            (Style::Newtype, _) => {
                let mut args = place.to_vec();
                args.push("value".to_owned());
                let pattern = format!("{path}(value)");
                code.arm_call(&pattern, "serializer.serialize_newtype_variant", &args, "");
            }
            (Style::Unit, Some(tag)) => {
                code.open(&format!("{path} => {{"));
                let args = [name.clone(), "1".to_owned()];
                code.call(
                    "let mut state = ",
                    "serializer.serialize_struct",
                    &args,
                    "?;",
                );
                code.call(
                    "",
                    "state.serialize_field",
                    &[quote(tag), tag_value(&key)],
                    "?;",
                );
                code.line("state.end()");
                code.close("}");
            }
            (Style::Named, _) => {
                let bindings = open_variant_arm(model, variant, code);
                let count = variant.fields.len();
                let binding = if count == 0 && tag.is_none() {
                    "let state = "
                } else {
                    "let mut state = "
                };
                if let Some(tag) = tag {
                    let args = [name.clone(), (count + 1).to_string()];
                    code.call(binding, "serializer.serialize_struct", &args, "?;");
                    code.call(
                        "",
                        "state.serialize_field",
                        &[quote(tag), tag_value(&key)],
                        "?;",
                    );
                } else {
                    let mut args = place.to_vec();
                    args.push(count.to_string());
                    code.call(binding, "serializer.serialize_struct_variant", &args, "?;");
                }
                for (field, bound) in variant.fields.iter().zip(bindings) {
                    code.call(
                        "",
                        "state.serialize_field",
                        &[quote(&field.key), bound],
                        "?;",
                    );
                }
                code.line("state.end()");
                code.close("}");
            }
        }
    }
    code.close("}");
}

/// Writes the `Serialize` impl of the target's item.
pub(crate) fn serialize(target: &mut Target<'_, '_>, code: &mut Code) -> Result<(), Error> {
    let model = target.model;
    if let Body::Struct(fields) = &model.body {
        wrappers(target, fields, code)?;
    }
    let predicates = target.bounds("::serde::Serialize", |field| field.serialize_with.is_none())?;
    let (decls, ty) = target.impl_generics(&[]);
    let generics = if decls.is_empty() {
        String::new()
    } else {
        format!("<{}>", decls.join(", "))
    };
    code.line("#[automatically_derived]");
    let head = format!("impl{generics} ::serde::Serialize for {ty}");
    code.header(&head, &predicates);
    open_serialize(code);
    match &model.body {
        Body::Struct(fields) => struct_body(target, fields, code)?,
        Body::Transparent(field) => {
            let args = [format!("&self.{}", field.member), "serializer".to_owned()];
            code.call("", "::serde::Serialize::serialize", &args, "");
        }
        Body::Tuple(fields) => tuple_body(model, fields, code),
        Body::Enum { variants, tag } => enum_body(model, variants, tag.as_deref(), code),
        Body::MacroEnum(_) => return Err(target.refuse("an enum of a macro outside its macro")),
    }
    code.close("}");
    code.close("}");
    Ok(())
}
