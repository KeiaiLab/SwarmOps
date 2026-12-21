//! The `Deserialize` impl.
//!
//! A struct is read by a visitor that accepts a sequence or a map, an enum by one that accepts
//! serde's enum form; an internally tagged enum buffers its input until the tag is known. The
//! names, indices, lengths and messages are the ones serde's derive uses.

use crate::emit::{Code, quote};
use crate::error::Error;
use crate::generate::Target;
use crate::model::{Body, FieldModel, Missing, Style, VariantModel};
use crate::support::{MODULE, Piece};
use crate::syntax::MacroEnum;

/// What the unreachable arm of a match on a field's index says.
const NO_OTHER_KEY: &str = "unreachable!(\"the seed reads no other key\")";
/// What the unreachable arm of a match on a variant's index says.
const NO_OTHER_VARIANT: &str = "unreachable!(\"the seed reads no other variant\")";

/// The generics of the impls of one item.
struct Generics {
    /// The parameter list of the visitor's impl, the input's lifetime first, with its angle
    /// brackets.
    of_impl: String,
    /// The head of the `Deserialize` impl.
    head: String,
    /// The parameter list of the visitor struct, or nothing.
    of_visitor: String,
    /// The visitor's type with its arguments.
    visitor_ty: String,
    /// The expression that makes a visitor.
    visitor: String,
    /// The where clause of the impls.
    predicates: Vec<String>,
}

/// One struct-shaped thing to read: a struct, or a variant with named fields.
struct Shape<'a> {
    /// What tells this shape's helpers from another's: nothing, or the variant's index.
    suffix: String,
    /// The path that constructs the value, such as `Name` or `Name::Variant`.
    path: String,
    /// The type the visitor produces.
    value: String,
    /// What the visitor says it expects.
    expecting: String,
    /// What a sequence that ends early was expected to be.
    elements: String,
    /// The fields.
    fields: &'a [FieldModel],
    /// Whether an unknown field is an error.
    deny: bool,
}

impl Shape<'_> {
    /// The fields that are read by name.
    fn named(&self) -> impl Iterator<Item = (usize, &FieldModel)> {
        self.fields
            .iter()
            .enumerate()
            .filter(|(_, field)| !field.flatten)
    }

    /// Whether a field is flattened.
    fn flat(&self) -> bool {
        self.fields.iter().any(|field| field.flatten)
    }

    /// The name of the seed type of the field at `index`, which has a `deserialize_with`.
    fn seed(&self, index: usize) -> String {
        if self.suffix.is_empty() {
            format!("__DeserializeWith{index}")
        } else {
            format!("__DeserializeWith{}_{index}", self.suffix)
        }
    }
}

/// Works out the generics of the item's impls.
fn generics(target: &Target<'_, '_>) -> Result<Generics, Error> {
    let model = target.model;
    let mut borrowed: Vec<&str> = Vec::new();
    if let Body::Struct(fields) | Body::Tuple(fields) = &model.body {
        for lifetime in fields.iter().flat_map(|field| &field.borrowed) {
            if lifetime == "'static" {
                return Err(target.refuse("a field that borrows for 'static"));
            }
            if !borrowed.contains(&lifetime.as_str()) {
                borrowed.push(lifetime);
            }
        }
    }
    let input = if borrowed.is_empty() {
        "'de".to_owned()
    } else {
        format!("'de: {}", borrowed.join(" + "))
    };
    let mut params = vec![input.clone()];
    params.extend(model.param_decls.iter().cloned());
    let (decls, ty) = target.impl_generics(&borrowed);
    let mut own = vec![input];
    own.extend(decls);
    let mut predicates = target.bounds("::serde::Deserialize<'de>", |field| {
        field.deserialize_with.is_none()
    })?;
    predicates.extend(target.bounds("::core::default::Default", |field| {
        field.missing == Missing::Default
    })?);
    let generic = !model.param_names.is_empty();
    Ok(Generics {
        of_impl: format!("<{}>", params.join(", ")),
        head: format!(
            "impl<{}> ::serde::Deserialize<'de> for {ty}",
            own.join(", ")
        ),
        of_visitor: if generic {
            format!("<{}>", model.param_decls.join(", "))
        } else {
            String::new()
        },
        visitor_ty: if generic {
            format!("__Visitor<{}>", model.param_names.join(", "))
        } else {
            "__Visitor".to_owned()
        },
        visitor: if generic {
            "__Visitor(::core::marker::PhantomData)".to_owned()
        } else {
            "__Visitor".to_owned()
        },
        predicates,
    })
}

/// Writes the signature of a function generic over one serde trait and opens its body.
fn open_function(
    code: &mut Code,
    name: &str,
    param: &str,
    bound: &str,
    args: &[&str],
    value: &str,
) {
    let head = format!("fn {name}<{param}>");
    let ret = format!("::core::result::Result<{value}, {param}::Error>");
    code.function(&head, args, &ret, Some(&format!("{param}: {bound}")));
}

/// Writes `expecting`, which every visitor has.
fn expecting(code: &mut Code, text: &str) {
    let args = ["&self", "formatter: &mut ::core::fmt::Formatter<'_>"];
    code.function("fn expecting", &args, "::core::fmt::Result", None);
    code.line(&format!("formatter.write_str({text})"));
    code.close("}");
}

/// Writes the `Deserialize` impl's head and the signature of `deserialize`.
fn open_impl(generics: &Generics, code: &mut Code) {
    code.line("#[automatically_derived]");
    code.header(&generics.head, &generics.predicates);
    let bound = "::serde::Deserializer<'de>";
    open_function(
        code,
        "deserialize",
        "__D",
        bound,
        &["deserializer: __D"],
        "Self",
    );
}

/// Writes the seed types that read the fields with a `deserialize_with` function.
fn seeds(target: &Target<'_, '_>, shape: &Shape<'_>, code: &mut Code) -> Result<(), Error> {
    for (index, field) in shape.fields.iter().enumerate() {
        if let Missing::Path(path) = &field.missing {
            target.check_path(path)?;
        }
        let Some(path) = &field.deserialize_with else {
            continue;
        };
        target.check_with(field)?;
        target.check_path(path)?;
        let seed = shape.seed(index);
        let ty = target.ty(field.ty);
        code.line(&format!("struct {seed};"));
        code.blank();
        code.line("#[automatically_derived]");
        code.open(&format!(
            "impl<'de> ::serde::de::DeserializeSeed<'de> for {seed} {{"
        ));
        code.line(&format!("type Value = {ty};"));
        code.blank();
        let bound = "::serde::Deserializer<'de>";
        open_function(
            code,
            "deserialize",
            "__D",
            bound,
            &["self", "deserializer: __D"],
            &ty,
        );
        code.line(&format!("{path}(deserializer)"));
        code.close("}");
        code.close("}");
        code.blank();
    }
    Ok(())
}

/// Writes `visit_seq` of a struct's visitor.
fn visit_seq(target: &mut Target<'_, '_>, shape: &Shape<'_>, code: &mut Code) {
    let bound = "::serde::de::SeqAccess<'de>";
    let seq = if shape.fields.is_empty() {
        "_: __A"
    } else {
        "mut seq: __A"
    };
    open_function(
        code,
        "visit_seq",
        "__A",
        bound,
        &["self", seq],
        &shape.value,
    );
    if shape.fields.is_empty() {
        code.line(&format!("Ok({} {{}})", shape.path));
        code.close("}");
        return;
    }
    let elements = format!("ELEMENTS{}", shape.suffix);
    code.open(&format!("Ok({} {{", shape.path));
    for (index, field) in shape.fields.iter().enumerate() {
        let prefix = format!("{}: ", field.member);
        let next = match &field.deserialize_with {
            Some(_) => format!(".next_element_seed({})?", shape.seed(index)),
            None => ".next_element()?".to_owned(),
        };
        match &field.missing {
            Missing::Required if field.deserialize_with.is_none() => {
                target.needs.insert(Piece::Element);
                let args = ["&mut seq".to_owned(), index.to_string(), elements.clone()];
                code.call(&prefix, &format!("{MODULE}::element"), &args, "?,");
            }
            Missing::Required => {
                code.open(&format!("{prefix}match seq{next} {{"));
                code.line("Some(value) => value,");
                let args = [index.to_string(), format!("&{elements}")];
                code.arm_call(
                    "None",
                    "return Err(::serde::de::Error::invalid_length",
                    &args,
                    ")",
                );
                code.close("},");
            }
            Missing::Default => code.chain(&prefix, "seq", &[&next, ".unwrap_or_default()"], ","),
            Missing::Path(path) => {
                code.chain(
                    &prefix,
                    "seq",
                    &[&next, &format!(".unwrap_or_else({path})")],
                    ",",
                );
            }
        }
    }
    code.close("})");
    code.close("}");
}

/// Writes `visit_map` of a struct's visitor.
fn visit_map(target: &mut Target<'_, '_>, shape: &Shape<'_>, code: &mut Code) {
    let bound = "::serde::de::MapAccess<'de>";
    open_function(
        code,
        "visit_map",
        "__A",
        bound,
        &["self", "mut map: __A"],
        &shape.value,
    );
    map_imports(target, shape, code);
    map_loop(shape, code);
    map_value(shape, code);
    code.close("}");
}

/// Writes the imports of the helpers `visit_map` calls.
fn map_imports(target: &mut Target<'_, '_>, shape: &Shape<'_>, code: &mut Code) {
    let plain = |field: &FieldModel| field.deserialize_with.is_none();
    let mut helpers = Vec::new();
    if shape.flat() {
        target.needs.insert(Piece::FlatDe);
        helpers.push("flattened");
    }
    if shape.named().any(|(_, field)| plain(field)) {
        target.needs.insert(Piece::Read);
        helpers.push("read");
    }
    if shape
        .named()
        .any(|(_, field)| plain(field) && field.missing == Missing::Required)
    {
        target.needs.insert(Piece::Required);
        helpers.push("required");
    }
    match helpers.as_slice() {
        [] => {}
        [helper] => code.line(&format!("use {MODULE}::{helper};")),
        _ => code.line(&format!("use {MODULE}::{{{}}};", helpers.join(", "))),
    }
}

/// Writes the slots of `visit_map` and the loop that fills them from the map's entries.
fn map_loop(shape: &Shape<'_>, code: &mut Code) {
    let key = format!("FIELD{}", shape.suffix);
    let flat = shape.flat();
    let count = shape.named().count();
    if count == 1 {
        code.line("let mut slots = (None,);");
    } else if count > 1 {
        code.call("let mut slots = ", "", &vec!["None".to_owned(); count], ";");
    }
    if flat {
        code.line("let mut rest = Vec::new();");
    }
    if count == 0 && !flat {
        code.open(&format!("while map.next_key_seed({key})?.is_some() {{"));
        code.line("map.next_value::<::serde::de::IgnoredAny>()?;");
        code.close("}");
    } else {
        code.open(&format!(
            "while let Some(key) = map.next_key_seed({key})? {{"
        ));
        code.open("match key {");
        for (position, (index, field)) in shape.named().enumerate() {
            let pattern = if flat {
                format!("Ok({position})")
            } else {
                format!("Some({position})")
            };
            let slot = format!("slots.{position}");
            let name = quote(&field.key);
            if field.deserialize_with.is_some() {
                code.open(&format!("{pattern} => {{"));
                code.open(&format!("if {slot}.is_some() {{"));
                code.call(
                    "return Err",
                    "(::serde::de::Error::duplicate_field",
                    &[name],
                    ");",
                );
                code.close("}");
                code.line(&format!(
                    "{slot} = Some(map.next_value_seed({})?);",
                    shape.seed(index)
                ));
                code.close("}");
            } else {
                let args = [format!("&mut {slot}"), name, "&mut map".to_owned()];
                code.arm_call(&pattern, "read", &args, "?");
            }
        }
        if flat {
            code.line(&format!("Ok(_) => {NO_OTHER_KEY},"));
            code.line("Err(key) => rest.push(Some((key, map.next_value()?))),");
        } else if shape.deny {
            code.line(&format!("_ => {NO_OTHER_KEY},"));
        } else {
            code.open("_ => {");
            code.line("map.next_value::<::serde::de::IgnoredAny>()?;");
            code.close("}");
        }
        code.close("}");
        code.close("}");
    }
}

/// Writes the value `visit_map` returns, made from the slots.
fn map_value(shape: &Shape<'_>, code: &mut Code) {
    if shape.fields.is_empty() {
        code.line(&format!("Ok({} {{}})", shape.path));
        return;
    }
    code.open(&format!("Ok({} {{", shape.path));
    for (position, (_, field)) in shape.named().enumerate() {
        let prefix = format!("{}: ", field.member);
        let slot = format!("slots.{position}");
        let name = quote(&field.key);
        match &field.missing {
            Missing::Required if field.deserialize_with.is_none() => {
                code.call(&prefix, "required", &[slot, name], "?,");
            }
            Missing::Required => {
                code.open(&format!("{prefix}match {slot} {{"));
                code.line("Some(value) => value,");
                code.arm_call(
                    "None",
                    "return Err(::serde::de::Error::missing_field",
                    &[name],
                    ")",
                );
                code.close("},");
            }
            Missing::Default => code.line(&format!("{prefix}{slot}.unwrap_or_default(),")),
            Missing::Path(path) => {
                let calls = [&format!(".{position}"), &format!(".unwrap_or_else({path})")];
                code.chain(&prefix, "slots", &calls.map(String::as_str), ",");
            }
        }
    }
    for field in shape.fields.iter().filter(|field| field.flatten) {
        code.line(&format!("{}: flattened(&mut rest)?,", field.member));
    }
    code.close("})");
}

/// Writes the constants, the seed types and the visitor of a struct-shaped value.
fn visitor(
    target: &mut Target<'_, '_>,
    shape: &Shape<'_>,
    generics: &Generics,
    code: &mut Code,
) -> Result<(), Error> {
    let suffix = &shape.suffix;
    let flat = shape.flat();
    code.constant(
        &format!("EXPECTING{suffix}"),
        "&str",
        &quote(&shape.expecting),
    );
    if !flat
        && shape
            .fields
            .iter()
            .any(|field| field.missing == Missing::Required)
    {
        code.constant(
            &format!("ELEMENTS{suffix}"),
            "&str",
            &quote(&shape.elements),
        );
    }
    let names: Vec<String> = shape.named().map(|(_, field)| quote(&field.key)).collect();
    code.str_array(&format!("FIELDS{suffix}"), &names);
    let (key, value) = if flat {
        target.needs.insert(Piece::FlatDe);
        (
            "FlatFieldKey",
            format!("{MODULE}::FlatFieldKey(FIELDS{suffix})"),
        )
    } else {
        target.needs.insert(Piece::FieldKey);
        (
            "FieldKey",
            format!("{MODULE}::FieldKey(FIELDS{suffix}, {})", shape.deny),
        )
    };
    code.constant(
        &format!("FIELD{suffix}"),
        &format!("{MODULE}::{key}"),
        &value,
    );
    code.blank();
    seeds(target, shape, code)?;
    if generics.of_visitor.is_empty() {
        code.line(&format!("struct __Visitor{suffix};"));
    } else {
        let marker = format!("::core::marker::PhantomData<{}>", target.self_ty());
        code.line(&format!(
            "struct __Visitor{}({marker});",
            generics.of_visitor
        ));
    }
    code.blank();
    code.line("#[automatically_derived]");
    let visitor_ty = if suffix.is_empty() {
        generics.visitor_ty.clone()
    } else {
        format!("__Visitor{suffix}")
    };
    let head = format!(
        "impl{} ::serde::de::Visitor<'de> for {visitor_ty}",
        generics.of_impl
    );
    code.header(&head, &generics.predicates);
    code.line(&format!("type Value = {};", shape.value));
    code.blank();
    expecting(code, &format!("EXPECTING{suffix}"));
    if !flat {
        code.blank();
        visit_seq(target, shape, code);
    }
    code.blank();
    visit_map(target, shape, code);
    code.close("}");
    Ok(())
}

/// What serde says a sequence was expected to be: the struct with its number of fields.
fn elements(expecting: &str, count: usize) -> String {
    if count == 1 {
        format!("{expecting} with 1 element")
    } else {
        format!("{expecting} with {count} elements")
    }
}

/// Writes the impl for a struct with named fields.
fn structure(
    target: &mut Target<'_, '_>,
    fields: &[FieldModel],
    code: &mut Code,
) -> Result<(), Error> {
    let model = target.model;
    let generics = generics(target)?;
    let natural = format!("struct {}", model.ident);
    let shape = Shape {
        suffix: String::new(),
        path: model.ident.clone(),
        value: target.self_ty(),
        expecting: model.expecting.clone().unwrap_or_else(|| natural.clone()),
        elements: model
            .expecting
            .clone()
            .unwrap_or_else(|| elements(&natural, fields.len())),
        fields,
        deny: model.deny_unknown_fields,
    };
    visitor(target, &shape, &generics, code)?;
    code.blank();
    open_impl(&generics, code);
    if shape.flat() {
        code.line(&format!(
            "deserializer.deserialize_map({})",
            generics.visitor
        ));
    } else {
        let args = [
            quote(&model.name),
            "FIELDS".to_owned(),
            generics.visitor.clone(),
        ];
        code.call("", "deserializer.deserialize_struct", &args, "");
    }
    code.close("}");
    code.close("}");
    Ok(())
}

/// Writes the impl for a struct with unnamed fields. Its visitor reads a sequence of the
/// fields, and a newtype struct's also the value of its one field; it reads no map.
fn tuple(target: &mut Target<'_, '_>, fields: &[FieldModel], code: &mut Code) -> Result<(), Error> {
    let model = target.model;
    let ident = &model.ident;
    let generics = generics(target)?;
    let natural = format!("tuple struct {ident}");
    let expected = model.expecting.clone().unwrap_or_else(|| natural.clone());
    code.constant("EXPECTING", "&str", &quote(&expected));
    let counted = model
        .expecting
        .clone()
        .unwrap_or_else(|| elements(&natural, fields.len()));
    code.constant("ELEMENTS", "&str", &quote(&counted));
    code.blank();
    if generics.of_visitor.is_empty() {
        code.line("struct __Visitor;");
    } else {
        let marker = format!("::core::marker::PhantomData<{}>", target.self_ty());
        code.line(&format!(
            "struct __Visitor{}({marker});",
            generics.of_visitor
        ));
    }
    code.blank();
    code.line("#[automatically_derived]");
    let head = format!(
        "impl{} ::serde::de::Visitor<'de> for {}",
        generics.of_impl, generics.visitor_ty
    );
    code.header(&head, &generics.predicates);
    let value = target.self_ty();
    code.line(&format!("type Value = {value};"));
    code.blank();
    expecting(code, "EXPECTING");
    code.blank();
    if fields.len() == 1 {
        let bound = "::serde::Deserializer<'de>";
        open_function(
            code,
            "visit_newtype_struct",
            "__E",
            bound,
            &["self", "deserializer: __E"],
            &value,
        );
        code.line(&format!(
            "::serde::Deserialize::deserialize(deserializer).map({ident})"
        ));
        code.close("}");
        code.blank();
    }
    let bound = "::serde::de::SeqAccess<'de>";
    open_function(
        code,
        "visit_seq",
        "__A",
        bound,
        &["self", "mut seq: __A"],
        &value,
    );
    target.needs.insert(Piece::Element);
    let mut bindings = Vec::new();
    for index in 0..fields.len() {
        let binding = format!("field{index}");
        let args = [
            "&mut seq".to_owned(),
            index.to_string(),
            "ELEMENTS".to_owned(),
        ];
        let prefix = format!("let {binding} = ");
        code.call(&prefix, &format!("{MODULE}::element"), &args, "?;");
        bindings.push(binding);
    }
    code.call("Ok(", ident, &bindings, ")");
    code.close("}");
    code.close("}");
    code.blank();
    open_impl(&generics, code);
    if fields.len() == 1 {
        let args = [quote(&model.name), generics.visitor.clone()];
        code.call("", "deserializer.deserialize_newtype_struct", &args, "");
    } else {
        let args = [
            quote(&model.name),
            fields.len().to_string(),
            generics.visitor.clone(),
        ];
        code.call("", "deserializer.deserialize_tuple_struct", &args, "");
    }
    code.close("}");
    code.close("}");
    Ok(())
}

/// Writes the visitors of the variants with named fields.
fn variant_visitors(
    target: &mut Target<'_, '_>,
    variants: &[VariantModel],
    generics: &Generics,
    code: &mut Code,
) -> Result<(), Error> {
    let model = target.model;
    for (index, variant) in variants.iter().enumerate() {
        if variant.style != Style::Named {
            continue;
        }
        let path = format!("{}::{}", model.ident, variant.ident);
        let natural = format!("struct variant {path}");
        let shape = Shape {
            suffix: index.to_string(),
            path,
            value: model.ident.clone(),
            expecting: model.expecting.clone().unwrap_or_else(|| natural.clone()),
            elements: model
                .expecting
                .clone()
                .unwrap_or_else(|| elements(&natural, variant.fields.len())),
            fields: &variant.fields,
            deny: model.deny_unknown_fields,
        };
        visitor(target, &shape, generics, code)?;
        code.blank();
    }
    Ok(())
}

/// Writes the constant with the names of the variants.
fn variant_names(variants: &[VariantModel], code: &mut Code) {
    let names: Vec<String> = variants.iter().map(|variant| quote(&variant.key)).collect();
    code.str_array("VARIANTS", &names);
}

/// Writes the constant with the seed that reads a variant's name.
fn variant_seed(code: &mut Code) {
    let ty = format!("{MODULE}::VariantKey");
    code.constant("VARIANT", &ty, &format!("{ty}(VARIANTS)"));
}

/// Writes the impl for an externally tagged enum.
fn external(
    target: &mut Target<'_, '_>,
    variants: &[VariantModel],
    code: &mut Code,
) -> Result<(), Error> {
    let model = target.model;
    let ident = &model.ident;
    let generics = generics(target)?;
    target.needs.insert(Piece::VariantKey);
    let natural = format!("enum {ident}");
    let expected = model.expecting.as_ref().unwrap_or(&natural);
    code.constant("EXPECTING", "&str", &quote(expected));
    variant_names(variants, code);
    variant_seed(code);
    code.blank();
    variant_visitors(target, variants, &generics, code)?;
    code.line("struct __Visitor;");
    code.blank();
    code.line("#[automatically_derived]");
    code.open("impl<'de> ::serde::de::Visitor<'de> for __Visitor {");
    code.line(&format!("type Value = {ident};"));
    code.blank();
    expecting(code, "EXPECTING");
    code.blank();
    let bound = "::serde::de::EnumAccess<'de>";
    open_function(
        code,
        "visit_enum",
        "__A",
        bound,
        &["self", "data: __A"],
        ident,
    );
    code.line("use ::serde::de::VariantAccess as _;");
    code.line("let (index, variant) = data.variant_seed(VARIANT)?;");
    let units = variants.iter().all(|variant| variant.style == Style::Unit);
    if units {
        code.line("variant.unit_variant()?;");
    }
    code.open("match index {");
    for (index, variant) in variants.iter().enumerate() {
        let path = format!("{ident}::{}", variant.ident);
        match variant.style {
            Style::Unit if units => code.line(&format!("{index} => Ok({path}),")),
            Style::Unit => {
                code.open(&format!("{index} => {{"));
                code.line("variant.unit_variant()?;");
                code.line(&format!("Ok({path})"));
                code.close("}");
            }
            Style::Newtype => code.line(&format!(
                "{index} => variant.newtype_variant().map({path}),"
            )),
            Style::Named => {
                let args = [format!("FIELDS{index}"), format!("__Visitor{index}")];
                code.arm_call(&index.to_string(), "variant.struct_variant", &args, "");
            }
        }
    }
    code.line(&format!("_ => {NO_OTHER_VARIANT},"));
    code.close("}");
    code.close("}");
    code.close("}");
    code.blank();
    open_impl(&generics, code);
    let args = [
        quote(&model.name),
        "VARIANTS".to_owned(),
        "__Visitor".to_owned(),
    ];
    code.call("", "deserializer.deserialize_enum", &args, "");
    code.close("}");
    code.close("}");
    Ok(())
}

/// Writes the impl for an internally tagged enum.
fn internal(
    target: &mut Target<'_, '_>,
    variants: &[VariantModel],
    tag: &str,
    code: &mut Code,
) -> Result<(), Error> {
    let model = target.model;
    let ident = &model.ident;
    let generics = generics(target)?;
    target.needs.insert(Piece::Tagged);
    let natural = format!("internally tagged enum {ident}");
    let expected = model.expecting.as_ref().unwrap_or(&natural);
    code.constant("EXPECTING", "&str", &quote(expected));
    variant_names(variants, code);
    for (index, variant) in variants.iter().enumerate() {
        if variant.style == Style::Unit {
            let text = format!("unit variant {ident}::{}", variant.ident);
            code.constant(&format!("EXPECTING{index}"), "&str", &quote(&text));
        }
    }
    code.blank();
    variant_visitors(target, variants, &generics, code)?;
    open_impl(&generics, code);
    let args = [
        "deserializer".to_owned(),
        quote(tag),
        "VARIANTS".to_owned(),
        "EXPECTING".to_owned(),
    ];
    code.call(
        "let (index, content) = ",
        &format!("{MODULE}::tagged"),
        &args,
        "?;",
    );
    code.open("match index {");
    for (index, variant) in variants.iter().enumerate() {
        let pattern = index.to_string();
        if variant.style == Style::Unit {
            let path = format!("{ident}::{}", variant.ident);
            let args = ["&content".to_owned(), format!("EXPECTING{index}"), path];
            code.arm_call(&pattern, &format!("{MODULE}::tagged_unit"), &args, "");
        } else {
            let args = ["&content".to_owned(), format!("__Visitor{index}")];
            code.arm_call(&pattern, &format!("{MODULE}::tagged_struct"), &args, "");
        }
    }
    code.line(&format!("_ => {NO_OTHER_VARIANT},"));
    code.close("}");
    code.close("}");
    code.close("}");
    Ok(())
}

/// Writes the `Deserialize` impl of the target's item, with the types it needs.
pub(crate) fn deserialize(target: &mut Target<'_, '_>, code: &mut Code) -> Result<(), Error> {
    let model = target.model;
    match &model.body {
        Body::Struct(fields) => structure(target, fields, code),
        Body::Transparent(_) => {
            let generics = generics(target)?;
            open_impl(&generics, code);
            code.line(&format!(
                "::serde::Deserialize::deserialize(deserializer).map({})",
                model.ident
            ));
            code.close("}");
            code.close("}");
            Ok(())
        }
        Body::Tuple(fields) => tuple(target, fields, code),
        Body::Enum {
            variants,
            tag: None,
        } => external(target, variants, code),
        Body::Enum {
            variants,
            tag: Some(tag),
        } => internal(target, variants, tag, code),
        Body::MacroEnum(_) => Err(target.refuse("an enum of a macro outside its macro")),
    }
}

/// Writes both impls of the enum of a `macro_rules!` transcriber, whose variants and names
/// are the macro's repetition. The impls name the helper module of the module the macro is
/// defined in, so the macro has to be invoked there.
pub(crate) fn macro_enum(target: &mut Target<'_, '_>, shape: &MacroEnum, code: &mut Code) {
    let ident = &target.model.ident;
    let name = quote(ident);
    let MacroEnum {
        variant,
        rename,
        repeat,
        ..
    } = shape;
    if target.item.serialize {
        code.line("#[automatically_derived]");
        code.open(&format!("impl ::serde::Serialize for {ident} {{"));
        let ret = "::core::result::Result<__S::Ok, __S::Error>";
        let bound = Some("__S: ::serde::Serializer");
        code.function(
            "fn serialize<__S>",
            &["&self", "serializer: __S"],
            ret,
            bound,
        );
        code.open("match self {");
        code.open(&format!("$({ident}::{variant} => {{"));
        code.line(&format!("let index = {ident}::{variant} as u32;"));
        code.line(&format!(
            "serializer.serialize_unit_variant({name}, index, {rename})"
        ));
        code.close(&format!("}}){repeat}"));
        code.close("}");
        code.close("}");
        code.close("}");
    }
    if !target.item.deserialize {
        return;
    }
    if target.item.serialize {
        code.blank();
    }
    target.needs.insert(Piece::VariantKey);
    code.constant("EXPECTING", "&str", &quote(&format!("enum {ident}")));
    code.line(&format!(
        "const VARIANTS: &[&str] = &[$({rename}),{repeat}];"
    ));
    variant_seed(code);
    code.blank();
    code.line("struct __Visitor;");
    code.blank();
    code.line("#[automatically_derived]");
    code.open("impl<'de> ::serde::de::Visitor<'de> for __Visitor {");
    code.line(&format!("type Value = {ident};"));
    code.blank();
    expecting(code, "EXPECTING");
    code.blank();
    let bound = "::serde::de::EnumAccess<'de>";
    open_function(
        code,
        "visit_enum",
        "__A",
        bound,
        &["self", "data: __A"],
        ident,
    );
    code.line("use ::serde::de::VariantAccess as _;");
    code.line("let (index, variant) = data.variant_seed(VARIANT)?;");
    code.line("variant.unit_variant()?;");
    code.open("$(");
    code.open(&format!("if index == {ident}::{variant} as usize {{"));
    code.line(&format!("return Ok({ident}::{variant});"));
    code.close("}");
    code.close(&format!("){repeat}"));
    code.line(NO_OTHER_VARIANT);
    code.close("}");
    code.close("}");
    code.blank();
    code.line("#[automatically_derived]");
    code.open(&format!(
        "impl<'de> ::serde::Deserialize<'de> for {ident} {{"
    ));
    open_function(
        code,
        "deserialize",
        "__D",
        "::serde::Deserializer<'de>",
        &["deserializer: __D"],
        "Self",
    );
    code.line(&format!(
        "deserializer.deserialize_enum({name}, VARIANTS, __Visitor)"
    ));
    code.close("}");
    code.close("}");
}
