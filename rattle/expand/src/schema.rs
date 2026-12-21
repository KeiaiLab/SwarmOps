//! The `JsonSchema` impl.
//!
//! The impl builds the schema that schemars' derive builds: the same keywords with the same
//! values, set in the same order, under the same name and id. Doc comments become
//! descriptions, serde's attributes decide which properties are required and what their
//! defaults are, and `#[schemars(…)]` adds validation keywords and transforms.
//!
//! What the derive reads, and in which order it writes, follows schemars' derive (MIT); see
//! `NOTICE.md`.

use std::collections::BTreeSet;

use crate::emit::{Code, quote};
use crate::error::Error;
use crate::generate::Target;
use crate::lex::Kind;
use crate::model::{Body, FieldModel, Missing, Style, VariantModel, unquote};
use crate::parse::{Source, collapse};
use crate::support::{Piece, SCHEMA_MODULE};
use crate::syntax::{Attr, AttrKind, Data, Field, Fields, MacroEnum, ParamKind, Range, Variant};

/// The type of the generator a schema is built with.
const GENERATOR: &str = "::schemars::SchemaGenerator";

/// The type of a schema.
const SCHEMA: &str = "::schemars::Schema";

/// The longest body, in lines, that `json_schema` is given before its properties move to
/// functions of their own; `clippy::too_many_lines` accepts a hundred.
const MAX_BODY: usize = 96;

/// The most lines of properties one such function holds.
const MAX_PART: usize = 90;

/// The names the body of `json_schema` binds; a path taken from an attribute must not start
/// with one, or the binding would hide what the path names.
const LOCALS: [&str; 8] = [
    "field",
    "fields",
    "generator",
    "id",
    "reading",
    "schema",
    "value",
    "variants",
];

/// A validation keyword from a `#[schemars(…)]` attribute.
struct Check {
    /// The JSON type the keyword applies to.
    ty: &'static str,
    /// The keyword.
    key: &'static str,
    /// The expression of its value; of a pattern, the expression of what displays as it.
    value: String,
}

/// What the schema of a container takes from its doc comment and `#[schemars(…)]`.
struct Container {
    /// The doc comment, trimmed; empty when the comment holds no text.
    doc: Option<String>,
    /// The name from `rename`.
    rename: Option<String>,
    /// The paths of the transforms, in order.
    transforms: Vec<String>,
}

/// One property of an object schema.
struct Property<'a> {
    /// The field with its serde attributes.
    model: &'a FieldModel,
    /// The constant that holds its description.
    doc: Option<String>,
    /// Its validation keywords, in the order the derive sets them.
    checks: Vec<Check>,
}

/// The doc comments of an item, each under the name of the constant that holds it.
#[derive(Default)]
struct Docs {
    constants: Vec<(String, String)>,
}

impl Docs {
    /// Notes the text of a doc comment under `name` and returns the name; a comment without
    /// text gets no constant.
    fn add(
        &mut self,
        target: &Target<'_, '_>,
        name: String,
        text: Option<String>,
    ) -> Result<Option<String>, Error> {
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return Ok(None);
        };
        if self.constants.iter().any(|(known, _)| *known == name) {
            let what = format!("two doc comments that both need the constant `{name}`");
            return Err(target.refuse(&what));
        }
        self.constants.push((name.clone(), text));
        Ok(Some(name))
    }

    /// Writes the constants.
    fn write(&self, code: &mut Code) {
        for (name, text) in &self.constants {
            code.text_constant(name, text);
        }
        if !self.constants.is_empty() {
            code.blank();
        }
    }
}

/// An error at `offset` for something the expander does not support.
fn refuse<T>(source: &Source<'_>, offset: usize, what: &str) -> Result<T, Error> {
    Err(Error::at(
        source.src,
        offset,
        format!("unsupported: {what}"),
    ))
}

/// The text of the doc comments among `attrs` as schemars reads it: the lines joined, each
/// without the one space after its slashes, and the whole trimmed. None without a comment.
fn doc(source: &Source<'_>, attrs: &[Attr]) -> Result<Option<String>, Error> {
    let mut lines = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.kind == AttrKind::Doc) {
        let text = &source.src[attr.start..attr.end];
        let Some(line) = text.strip_prefix("///") else {
            let what = "a doc attribute or a block doc comment on an item that derives JsonSchema";
            return refuse(source, attr.start, what);
        };
        lines.push(line.strip_prefix(' ').unwrap_or(line));
    }
    let Some(first) = attrs.iter().find(|attr| attr.kind == AttrKind::Doc) else {
        return Ok(None);
    };
    let text = lines.join("\n");
    let text = text.trim_matches(|ch: char| ch.is_ascii_whitespace());
    if text.starts_with('#') {
        let what = "a doc comment that opens with a `#` heading, which schemars makes a title";
        return refuse(source, first.start, what);
    }
    Ok(Some(text.to_owned()))
}

/// The entries of the `#[schemars(…)]` attributes among `attrs`. Attributes of the other
/// crates whose rules schemars reads are refused.
fn entries(source: &Source<'_>, attrs: &[Attr]) -> Result<Vec<Range>, Error> {
    let mut parts = Vec::new();
    for attr in attrs {
        match &attr.kind {
            AttrKind::Schemars(arguments) => parts.extend(source.split(*arguments, false)),
            AttrKind::Other(name) if name == "validate" || name == "garde" => {
                let what = format!("#[{name}] on an item that derives JsonSchema");
                return refuse(source, attr.start, &what);
            }
            _ => {}
        }
    }
    Ok(parts)
}

/// Whether the tokens of `range` are a path such as `a::b`.
fn is_path(source: &Source<'_>, range: Range) -> bool {
    range.lo < range.hi
        && source.kind(range.lo) == Some(Kind::Ident)
        && source.kind(range.hi - 1) == Some(Kind::Ident)
        && (range.lo..range.hi)
            .all(|index| source.kind(index) == Some(Kind::Ident) || source.is(index, ":"))
}

/// Refuses the `#[schemars(…)]` entry at `part`.
fn unsupported<T>(source: &Source<'_>, part: Range, place: &str) -> Result<T, Error> {
    let text = collapse(source.range_text(part));
    refuse(
        source,
        source.offset(part.lo),
        &format!("#[schemars({text})] on a {place}"),
    )
}

/// Reads the doc comment and the `#[schemars(…)]` attributes of a container.
fn container(source: &Source<'_>, attrs: &[Attr]) -> Result<Container, Error> {
    let mut found = Container {
        doc: doc(source, attrs)?,
        rename: None,
        transforms: Vec::new(),
    };
    for part in entries(source, attrs)? {
        let value = Range {
            lo: part.lo + 2,
            hi: part.hi,
        };
        let assigned = source.is(part.lo + 1, "=");
        match source.text(part.lo) {
            "rename" if assigned && found.rename.is_none() && value.hi == value.lo + 1 => {
                let name = unquote(source.text(value.lo)).filter(|name| !name.contains(['{', '}']));
                let Some(name) = name else {
                    return unsupported(source, part, "container");
                };
                found.rename = Some(name);
            }
            "transform" if assigned && is_path(source, value) => {
                found.transforms.push(collapse(source.range_text(value)));
            }
            _ => return unsupported(source, part, "container"),
        }
    }
    Ok(found)
}

/// The bounds of a `range(…)` or `length(…)` entry: what `min` and `max` are set to, where
/// `equal` sets both. Each value is a number or a path.
fn bounds(source: &Source<'_>, part: Range) -> Result<(Option<String>, Option<String>), Error> {
    let inner = Range {
        lo: part.lo + 2,
        hi: part.hi - 1,
    };
    let (mut min, mut max) = (None, None);
    for bound in source.split(inner, false) {
        let value = Range {
            lo: bound.lo + 2,
            hi: bound.hi,
        };
        let number = value.hi == value.lo + 1 && source.kind(value.lo) == Some(Kind::Number);
        if !source.is(bound.lo + 1, "=") || !(number || is_path(source, value)) {
            return unsupported(source, part, "field");
        }
        let text = collapse(source.range_text(value));
        let length = source.is(part.lo, "length");
        match source.text(bound.lo) {
            "min" if min.is_none() => min = Some(text),
            "max" if max.is_none() => max = Some(text),
            "equal" if length && min.is_none() && max.is_none() => {
                min = Some(text.clone());
                max = Some(text);
            }
            _ => return unsupported(source, part, "field"),
        }
    }
    Ok((min, max))
}

/// Reads the `#[schemars(…)]` attributes of a field into the validation keywords they set,
/// in the derive's order: lengths, then the range, then the pattern.
fn checks(source: &Source<'_>, attrs: &[Attr]) -> Result<Vec<Check>, Error> {
    let (mut length, mut range, mut pattern) = (None, None, None);
    for part in entries(source, attrs)? {
        let listed = source.is(part.lo + 1, "(") && source.partner(part.lo + 1) + 1 == part.hi;
        match source.text(part.lo) {
            "length" if listed && length.is_none() => length = Some(bounds(source, part)?),
            "range" if listed && range.is_none() => range = Some(bounds(source, part)?),
            "pattern" if listed && pattern.is_none() => {
                let call = Range {
                    lo: part.lo + 2,
                    hi: part.hi - 3,
                };
                let called = source.is(part.hi - 3, "(") && source.is(part.hi - 2, ")");
                if !called || !is_path(source, call) {
                    return unsupported(source, part, "field");
                }
                pattern = Some(format!("&{}()", collapse(source.range_text(call))));
            }
            _ => return unsupported(source, part, "field"),
        }
    }
    let mut found = Vec::new();
    let mut add = |ty, key, value: Option<String>| {
        found.extend(value.map(|value| Check { ty, key, value }));
    };
    if let Some((min, max)) = length {
        add("string", "minLength", min.clone());
        add("string", "maxLength", max.clone());
        add("array", "minItems", min);
        add("array", "maxItems", max);
    }
    if let Some((min, max)) = range {
        add("number", "minimum", min);
        add("number", "maximum", max);
    }
    add("string", "pattern", pattern);
    Ok(found)
}

/// Refuses a doc comment or a `#[schemars(…)]` attribute where the expander reads none.
fn bare(source: &Source<'_>, attrs: &[Attr], place: &str) -> Result<(), Error> {
    if let Some(part) = entries(source, attrs)?.first() {
        return unsupported(source, *part, place);
    }
    match attrs.iter().find(|attr| attr.kind == AttrKind::Doc) {
        Some(attr) => refuse(source, attr.start, &format!("a doc comment on a {place}")),
        None => Ok(()),
    }
}

/// `name`, a field or a variant, in the upper case of a constant.
fn constant(name: &str) -> String {
    let name = name.strip_prefix("r#").unwrap_or(name);
    let mut out = String::new();
    for (index, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() && index > 0 && !out.ends_with('_') {
            out.push('_');
        }
        out.push(ch.to_ascii_uppercase());
    }
    out
}

/// A call of the helper `name`.
fn helper(name: &str) -> String {
    format!("{SCHEMA_MODULE}::{name}")
}

/// What the writers of one impl share.
struct Writer<'t, 'a, 's> {
    target: &'t mut Target<'a, 's>,
    /// The names the function binds, beyond `LOCALS`.
    locals: BTreeSet<String>,
}

impl Writer<'_, '_, '_> {
    /// Refuses a path from an attribute that a binding of the function would hide.
    fn check_path(&self, path: &str) -> Result<(), Error> {
        let first = path
            .trim_start_matches(':')
            .split("::")
            .next()
            .unwrap_or_default()
            .trim();
        if LOCALS.contains(&first) || self.locals.contains(first) {
            let what =
                format!("the path `{path}` in an attribute starts with a name the impl binds");
            return Err(self.target.refuse(&what));
        }
        Ok(())
    }

    /// Resolves the fields of a struct or of a variant into properties; `prefix` starts the
    /// names of the constants of their doc comments.
    fn properties<'m>(
        &self,
        fields: &[Field],
        models: &'m [FieldModel],
        prefix: &str,
        docs: &mut Docs,
    ) -> Result<Vec<Property<'m>>, Error> {
        let source = self.target.source;
        let mut properties = Vec::new();
        for (field, model) in fields.iter().zip(models) {
            if model.flatten {
                return refuse(
                    source,
                    field.start,
                    "flatten on an item that derives JsonSchema",
                );
            }
            let name = format!("{prefix}{}", constant(&model.member));
            properties.push(Property {
                model,
                doc: docs.add(self.target, name, doc(source, &field.attrs)?)?,
                checks: checks(source, &field.attrs)?,
            });
        }
        Ok(properties)
    }

    /// Writes the statements that add `property` to the object schema at `object`.
    fn property(
        &mut self,
        property: &Property<'_>,
        object: &str,
        code: &mut Code,
    ) -> Result<(), Error> {
        let field = property.model;
        let ty = self.target.ty(field.ty);
        let defaulted = field.missing != Missing::Required;
        let changed = property.doc.is_some() || !property.checks.is_empty() || defaulted;
        let binding = if changed {
            "let mut field = "
        } else {
            "let field = "
        };
        code.call(
            binding,
            &format!("generator.subschema_for::<{ty}>"),
            &[],
            ";",
        );
        let place = "&mut field".to_owned();
        if let Some(name) = &property.doc {
            self.target.needs.insert(Piece::SchemaDescribe);
            code.call("", &helper("describe"), &[place.clone(), name.clone()], ";");
        }
        for check in &property.checks {
            self.check_path(check.value.trim_start_matches('&'))?;
            if check.key == "pattern" {
                self.target.needs.insert(Piece::SchemaPattern);
                let args = [place.clone(), check.value.clone()];
                code.call("", &helper("pattern"), &args, ";");
                continue;
            }
            self.target.needs.insert(Piece::SchemaValidate);
            let args = [
                place.clone(),
                quote(check.ty),
                quote(check.key),
                check.value.clone(),
            ];
            code.call("", &helper("validate"), &args, ";");
        }
        let value = match &field.missing {
            Missing::Required => None,
            Missing::Default => Some(format!("<{ty}>::default()")),
            Missing::Path(path) => {
                self.check_path(path)?;
                Some(format!("{path}()"))
            }
        };
        if let Some(value) = value {
            if field.serialize_with.is_some() {
                let what = "a default beside `with` on a field of an item that derives JsonSchema";
                return Err(self.target.refuse(what));
            }
            self.target.needs.insert(Piece::SchemaDefault);
            if let Some(skip) = &field.skip_if {
                self.check_path(skip)?;
                code.line(&format!("let value = {value};"));
                code.open(&format!("if !{skip}(&value) {{"));
                code.call("", &helper("default"), &[place, "value".to_owned()], ";");
                code.close("}");
            } else {
                code.call("", &helper("default"), &[place, value], ";");
            }
        }
        let key = quote(&field.key);
        let (name, presence, piece) = match (field.skip_if.is_some(), defaulted) {
            (true, true) => ("insert".to_owned(), "true", Piece::SchemaInsert),
            (false, true) => ("insert".to_owned(), "reading", Piece::SchemaInsert),
            (false, false) => (
                format!("insert_plain::<{ty}>"),
                "reading",
                Piece::SchemaInsertPlain,
            ),
            (true, false) => (
                format!("insert_skipped::<{ty}>"),
                "reading",
                Piece::SchemaInsertSkipped,
            ),
        };
        self.target.needs.insert(piece);
        let args = [
            object.to_owned(),
            key,
            presence.to_owned(),
            "field".to_owned(),
        ];
        code.call("", &helper(&name), &args, ";");
        Ok(())
    }

    /// Writes the statement that binds `reading`, if the code in `body` asks for it.
    fn reading(body: &Code, code: &mut Code) {
        if body.contains("reading") {
            code.line("let reading = generator.contract().is_deserialize();");
        }
    }

    /// Writes the functions that each add a run of `properties` to a schema, for an object
    /// with more of them than one function may hold, and returns their names.
    fn parts(
        &mut self,
        properties: &[Property<'_>],
        code: &mut Code,
    ) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        let mut next = 0;
        while next < properties.len() {
            let name = format!("properties{}", names.len() + 1);
            let one = format!("fn {name}(generator: &mut {GENERATOR}, schema: &mut {SCHEMA}) {{");
            let mut body = code.nested();
            body.enter();
            let mut lines = 0;
            while next < properties.len() {
                let mut one = body.nested();
                self.property(&properties[next], "schema", &mut one)?;
                if lines > 0 && lines + one.lines() > MAX_PART {
                    break;
                }
                lines += one.lines();
                body.append(&one);
                next += 1;
            }
            if code.fits(one.len()) {
                code.open(&one);
            } else {
                code.open(&format!("fn {name}("));
                code.line(&format!("generator: &mut {GENERATOR},"));
                code.line(&format!("schema: &mut {SCHEMA},"));
                code.reopen(") {");
            }
            Self::reading(&body, code);
            code.append(&body);
            code.close("}");
            code.blank();
            names.push(name);
        }
        Ok(names)
    }

    /// Writes the statements that end `json_schema`: the description and the transforms of
    /// the container, then the schema as the function's value.
    fn tail(
        &mut self,
        container: &Container,
        doc: Option<&str>,
        code: &mut Code,
    ) -> Result<(), Error> {
        let place = "&mut schema".to_owned();
        if let Some(name) = doc {
            self.target.needs.insert(Piece::SchemaDescribe);
            code.call(
                "",
                &helper("describe"),
                &[place.clone(), name.to_owned()],
                ";",
            );
        }
        for transform in &container.transforms {
            self.check_path(transform)?;
            let args = [format!("&mut {transform}"), place.clone()];
            code.call(
                "",
                "::schemars::transform::Transform::transform",
                &args,
                ";",
            );
        }
        code.line("schema");
        Ok(())
    }

    /// Writes the impl around `body`, the statements of `json_schema`, under the schema
    /// name `name`.
    fn implement(&self, name: &str, body: &Code, code: &mut Code) -> Result<(), Error> {
        let predicates = self.target.bounds("::schemars::JsonSchema", |_| true)?;
        let (decls, ty) = self.target.impl_generics(&[]);
        let generics = if decls.is_empty() {
            String::new()
        } else {
            format!("<{}>", decls.join(", "))
        };
        code.line("#[automatically_derived]");
        code.header(
            &format!("impl{generics} ::schemars::JsonSchema for {ty}"),
            &predicates,
        );
        let cow = "::std::borrow::Cow";
        let text = format!("{cow}<'static, str>");
        code.function("fn schema_name", &[], &text, None);
        code.line(&format!("{cow}::Borrowed({})", quote(name)));
        code.close("}");
        code.blank();
        code.function("fn schema_id", &[], &text, None);
        let mut params: Vec<&str> = predicates
            .iter()
            .filter_map(|predicate| predicate.split(':').next())
            .collect();
        params.sort_unstable();
        let escaped = name.replace('{', "{{").replace('}', "}}");
        if params.is_empty() {
            let path = format!("concat!(module_path!(), {})", quote(&format!("::{name}")));
            code.call("", &format!("{cow}::Borrowed"), &[path], "");
        } else {
            let holes = "{}".repeat(params.len());
            let path = quote(&format!("::{escaped}<{holes}>"));
            let mut args = vec![format!("concat!(module_path!(), {path})")];
            args.extend(params.iter().map(|param| format!("{param}::schema_id()")));
            code.call("let id = ", "format!", &args, ";");
            code.line(&format!("{cow}::Owned(id)"));
        }
        code.close("}");
        code.blank();
        let generator = if body.contains("generator") {
            "generator"
        } else {
            "_"
        };
        let param = format!("{generator}: &mut {GENERATOR}");
        code.function("fn json_schema", &[&param], SCHEMA, None);
        code.append(body);
        code.close("}");
        code.close("}");
        Ok(())
    }
}

/// Writes the impl of a struct with named fields.
fn structure(
    writer: &mut Writer<'_, '_, '_>,
    fields: &[Field],
    models: &[FieldModel],
    container: &Container,
    code: &mut Code,
) -> Result<(), Error> {
    let mut docs = Docs::default();
    let doc = docs.add(writer.target, "DOC".to_owned(), container.doc.clone())?;
    let properties = writer.properties(fields, models, "DOC_", &mut docs)?;
    docs.write(code);
    let mut inner = code.nested();
    inner.enter();
    inner.enter();
    let mut statements = inner.nested();
    for property in &properties {
        writer.property(property, "&mut schema", &mut statements)?;
    }
    let mut end = inner.nested();
    writer.tail(container, doc.as_deref(), &mut end)?;
    writer.target.needs.insert(Piece::SchemaObject);
    let object = helper("object");
    let mut body = inner.nested();
    if statements.lines() + end.lines() + 2 > MAX_BODY {
        if !writer.target.model.param_names.is_empty() {
            let what = "a generic struct with more properties than one function may hold";
            return Err(writer.target.refuse(what));
        }
        let names = writer.parts(&properties, code)?;
        body.line(&format!("let mut schema = {object}();"));
        for name in names {
            body.line(&format!("{name}(generator, &mut schema);"));
        }
    } else if properties.is_empty() && end.lines() == 1 {
        body.line(&format!("{object}()"));
        return writer.implement(&name_of(writer, container), &body, code);
    } else {
        Writer::reading(&statements, &mut body);
        let binding = if properties.is_empty() && container.transforms.is_empty() && doc.is_none() {
            "let schema"
        } else {
            "let mut schema"
        };
        body.line(&format!("{binding} = {object}();"));
        body.append(&statements);
    }
    body.append(&end);
    writer.implement(&name_of(writer, container), &body, code)
}

/// The schema name of the writer's item.
fn name_of(writer: &Writer<'_, '_, '_>, container: &Container) -> String {
    container
        .rename
        .clone()
        .unwrap_or_else(|| writer.target.model.name.clone())
}

/// Writes the statement that makes the schema from `callee(args)`, as the function's value
/// when nothing more is done to it, and then the end of the function.
fn create(
    writer: &mut Writer<'_, '_, '_>,
    container: &Container,
    doc: Option<&str>,
    (callee, args): (&str, &[String]),
    body: &mut Code,
) -> Result<(), Error> {
    if doc.is_none() && container.transforms.is_empty() {
        body.call("", callee, args, "");
        return Ok(());
    }
    body.call("let mut schema = ", callee, args, ";");
    writer.tail(container, doc, body)
}

/// Writes the impl of a transparent struct: the schema of its one field, under the name of
/// the field's type when the struct adds nothing to it.
fn transparent(
    writer: &mut Writer<'_, '_, '_>,
    field: &FieldModel,
    container: &Container,
    code: &mut Code,
) -> Result<(), Error> {
    let target = &*writer.target;
    let Data::Struct(Fields::Tuple(fields)) = &target.item.data else {
        return Err(target.refuse("transparent on anything but a struct with one unnamed field"));
    };
    bare(
        target.source,
        &fields[0].attrs,
        "field of a transparent struct",
    )?;
    if container.rename.is_some() {
        return Err(target.refuse("a schemars rename on a transparent struct"));
    }
    let ty = target.ty(field.ty);
    if container.doc.is_some() || !container.transforms.is_empty() {
        let mut docs = Docs::default();
        let doc = docs.add(target, "DOC".to_owned(), container.doc.clone())?;
        docs.write(code);
        let mut body = code.nested();
        body.enter();
        body.enter();
        let callee = format!("generator.subschema_for::<{ty}>");
        create(writer, container, doc.as_deref(), (&callee, &[]), &mut body)?;
        return writer.implement(&name_of(writer, container), &body, code);
    }
    if target.source.is(field.ty.lo, "Option") {
        let what =
            "a transparent struct around an Option, whose schema needs schemars' private API";
        return Err(target.refuse(what));
    }
    if !target.model.param_names.is_empty() {
        return Err(target.refuse("a generic transparent struct that derives JsonSchema"));
    }
    let inner = format!("<{ty} as ::schemars::JsonSchema>");
    let text = "::std::borrow::Cow<'static, str>";
    code.line("#[automatically_derived]");
    code.open(&format!(
        "impl ::schemars::JsonSchema for {} {{",
        target.model.ident
    ));
    code.function("fn inline_schema", &[], "bool", None);
    code.line(&format!("{inner}::inline_schema()"));
    code.close("}");
    code.blank();
    code.function("fn schema_name", &[], text, None);
    code.line(&format!("{inner}::schema_name()"));
    code.close("}");
    code.blank();
    code.function("fn schema_id", &[], text, None);
    code.line(&format!("{inner}::schema_id()"));
    code.close("}");
    code.blank();
    let param = format!("generator: &mut {GENERATOR}");
    code.function("fn json_schema", &[&param], SCHEMA, None);
    code.call(
        "",
        &format!("{inner}::json_schema"),
        &["generator".to_owned()],
        "",
    );
    code.close("}");
    code.close("}");
    Ok(())
}

/// Writes the impl of a struct with unnamed fields and no `transparent`: a newtype struct has
/// the schema of its one field, a tuple struct that of an array of exactly its fields.
fn tuple(
    writer: &mut Writer<'_, '_, '_>,
    fields: &[Field],
    models: &[FieldModel],
    container: &Container,
    code: &mut Code,
) -> Result<(), Error> {
    for field in fields {
        bare(
            writer.target.source,
            &field.attrs,
            "field of a tuple struct",
        )?;
    }
    let mut docs = Docs::default();
    let doc = docs.add(writer.target, "DOC".to_owned(), container.doc.clone())?;
    docs.write(code);
    let mut body = code.nested();
    body.enter();
    body.enter();
    let schemas: Vec<String> = models
        .iter()
        .map(|model| {
            format!(
                "generator.subschema_for::<{}>()",
                writer.target.ty(model.ty)
            )
        })
        .collect();
    if let [model] = models {
        let callee = format!("generator.subschema_for::<{}>", writer.target.ty(model.ty));
        create(writer, container, doc.as_deref(), (&callee, &[]), &mut body)?;
    } else {
        writer.target.needs.insert(Piece::SchemaTuple);
        let head = format!("{}(vec![", helper("tuple"));
        if doc.is_none() && container.transforms.is_empty() {
            body.array(&head, &schemas, "])");
        } else {
            body.array(&format!("let mut schema = {head}"), &schemas, "]);");
            writer.tail(container, doc.as_deref(), &mut body)?;
        }
    }
    writer.implement(&name_of(writer, container), &body, code)
}

/// The name `json_schema` binds the schema of the variant `ident` to.
fn local(ident: &str) -> String {
    let name = constant(ident).to_ascii_lowercase();
    if LOCALS.contains(&name.as_str()) {
        format!("{name}_variant")
    } else {
        format!("{name}_schema")
    }
}

/// Writes the statements that make the schema of what a variant with fields holds, and
/// returns the expression of that schema; `name` is the constant of the variant's doc comment.
fn content(
    writer: &mut Writer<'_, '_, '_>,
    variant: &Variant,
    model: &VariantModel,
    name: &str,
    docs: &mut Docs,
    statements: &mut Code,
) -> Result<String, Error> {
    let source = writer.target.source;
    match (&variant.fields, model.style) {
        (Fields::Tuple(fields), Style::Newtype) => {
            bare(source, &fields[0].attrs, "field of a newtype variant")?;
            let ty = writer.target.ty(model.fields[0].ty);
            Ok(format!("generator.subschema_for::<{ty}>()"))
        }
        (Fields::Named(fields), _) => {
            let prefix = format!("{name}_");
            let properties = writer.properties(fields, &model.fields, &prefix, docs)?;
            writer.target.needs.insert(Piece::SchemaObject);
            let binding = if properties.is_empty() {
                "let fields"
            } else {
                "let mut fields"
            };
            statements.line(&format!("{binding} = {}();", helper("object")));
            for property in &properties {
                writer.property(property, "&mut fields", statements)?;
            }
            Ok("fields".to_owned())
        }
        _ => {
            let what = "a variant of this shape on an item that derives JsonSchema";
            refuse(source, variant.start, what)
        }
    }
}

/// The schemas of an enum's variants as the derive sorts them.
#[derive(Default)]
struct Variants {
    /// The names of the unit variants without a doc comment, which share one schema.
    units: Vec<String>,
    /// The expressions of the schemas of the other variants, in order.
    items: Vec<String>,
}

/// Writes the statements that make the schemas of the variants with fields, and sorts the
/// variants.
fn variants(
    writer: &mut Writer<'_, '_, '_>,
    models: &[VariantModel],
    docs: &mut Docs,
    statements: &mut Code,
) -> Result<Variants, Error> {
    let source = writer.target.source;
    let Data::Enum(variants) = &writer.target.item.data else {
        return Err(writer.target.refuse("an enum of a macro outside its macro"));
    };
    let mut sorted = Variants::default();
    writer.locals = models.iter().map(|model| local(&model.ident)).collect();
    for (variant, model) in variants.iter().zip(models) {
        if let Some(part) = entries(source, &variant.attrs)?.first() {
            return unsupported(source, *part, "variant");
        }
        let text = doc(source, &variant.attrs)?;
        let key = quote(&model.key);
        let name = format!("DOC_{}", constant(&model.ident));
        let described = text.is_some();
        let doc = docs.add(writer.target, name.clone(), text)?;
        if model.style == Style::Unit {
            if described {
                writer.target.needs.insert(Piece::SchemaUnit);
                let description = doc.unwrap_or_else(|| "\"\"".to_owned());
                let item = format!("{}({key}, {description})", helper("unit"));
                sorted.items.push(item);
            } else {
                sorted.units.push(key);
            }
            continue;
        }
        let content = content(writer, variant, model, &name, docs, statements)?;
        writer.target.needs.insert(Piece::SchemaTagged);
        let bound = local(&model.ident);
        let binding = if doc.is_some() { "let mut" } else { "let" };
        let prefix = format!("{binding} {bound} = ");
        statements.call(&prefix, &helper("tagged"), &[key, content], ";");
        if let Some(name) = doc {
            writer.target.needs.insert(Piece::SchemaDescribe);
            let args = [format!("&mut {bound}"), name];
            statements.call("", &helper("describe"), &args, ";");
        }
        sorted.items.push(bound);
    }
    Ok(sorted)
}

/// Writes the impl of an enum. The unit variants without a doc comment share one list of
/// names; each other variant gets a schema of its own, and the value matches one of them.
fn enumeration(
    writer: &mut Writer<'_, '_, '_>,
    models: &[VariantModel],
    container: &Container,
    code: &mut Code,
) -> Result<(), Error> {
    let mut docs = Docs::default();
    let doc = docs.add(writer.target, "DOC".to_owned(), container.doc.clone())?;
    let mut inner = code.nested();
    inner.enter();
    inner.enter();
    let mut statements = inner.nested();
    let Variants { units, mut items } = variants(writer, models, &mut docs, &mut statements)?;
    if !units.is_empty() {
        writer.target.needs.insert(Piece::SchemaStrings);
        code.str_array("UNITS", &units);
        code.blank();
    }
    docs.write(code);
    let mut body = inner.nested();
    Writer::reading(&statements, &mut body);
    body.append(&statements);
    let strings = helper("strings");
    if items.is_empty() {
        let args = ["UNITS".to_owned()];
        create(
            writer,
            container,
            doc.as_deref(),
            (&strings, &args),
            &mut body,
        )?;
    } else {
        if !units.is_empty() {
            items.insert(0, format!("{strings}(UNITS)"));
        }
        writer.target.needs.insert(Piece::SchemaOneOf);
        body.array("let variants = vec![", &items, "];");
        let args = ["variants".to_owned()];
        let one_of = helper("one_of");
        create(
            writer,
            container,
            doc.as_deref(),
            (&one_of, &args),
            &mut body,
        )?;
    }
    if body.lines() > MAX_BODY {
        let what = "an enum whose variants hold more properties than one function may";
        return Err(writer.target.refuse(what));
    }
    writer.implement(&name_of(writer, container), &body, code)
}

/// Checks what holds for every item whose `JsonSchema` impl the expander writes.
fn check(target: &Target<'_, '_>) -> Result<(), Error> {
    let plain = target
        .item
        .generics
        .params
        .iter()
        .all(|param| param.kind == ParamKind::Type);
    if !plain {
        return Err(
            target.refuse("a lifetime or const parameter on an item that derives JsonSchema")
        );
    }
    if target.model.deny_unknown_fields {
        return Err(target.refuse("deny_unknown_fields on an item that derives JsonSchema"));
    }
    Ok(())
}

/// Writes the `JsonSchema` impl of the target's item, with the constants it reads.
pub(crate) fn json_schema(target: &mut Target<'_, '_>, code: &mut Code) -> Result<(), Error> {
    check(target)?;
    let found = container(target.source, &target.item.attrs)?;
    let model = target.model;
    let mut writer = Writer {
        target,
        locals: BTreeSet::new(),
    };
    match (&model.body, &writer.target.item.data) {
        (Body::Struct(models), Data::Struct(Fields::Named(fields))) => {
            structure(&mut writer, fields, models, &found, code)
        }
        (Body::Transparent(field), _) => transparent(&mut writer, field, &found, code),
        (Body::Tuple(models), Data::Struct(Fields::Tuple(fields))) => {
            tuple(&mut writer, fields, models, &found, code)
        }
        (
            Body::Enum {
                variants,
                tag: None,
            },
            _,
        ) => enumeration(&mut writer, variants, &found, code),
        (Body::Enum { .. }, _) => Err(writer
            .target
            .refuse("an internally tagged enum that derives JsonSchema")),
        _ => Err(writer
            .target
            .refuse("an item of this shape that derives JsonSchema")),
    }
}

/// Writes the `JsonSchema` impl of the enum of a `macro_rules!` transcriber. The variants and
/// their doc comments are the macro's repetition, so the impl hands them to a helper that
/// sorts them when the schema is asked for.
pub(crate) fn macro_enum(
    target: &mut Target<'_, '_>,
    shape: &MacroEnum,
    code: &mut Code,
) -> Result<(), Error> {
    check(target)?;
    if shape.fixed_doc {
        let what =
            "a doc comment written in the repetition of a macro's enum that derives JsonSchema";
        return Err(target.refuse(what));
    }
    let found = container(target.source, &target.item.attrs)?;
    let mut writer = Writer {
        target,
        locals: BTreeSet::new(),
    };
    let mut docs = Docs::default();
    let doc = docs.add(writer.target, "DOC".to_owned(), found.doc.clone())?;
    docs.write(code);
    let mut body = code.nested();
    body.enter();
    body.enter();
    let attributes = match &shape.doc {
        Some(doc) => format!("$(stringify!({doc})),*"),
        None => String::new(),
    };
    let rows = format!("&[$(({}, &[{attributes}])),{}]", shape.rename, shape.repeat);
    writer.target.needs.insert(Piece::SchemaListed);
    create(
        &mut writer,
        &found,
        doc.as_deref(),
        (&helper("listed"), &[rows]),
        &mut body,
    )?;
    writer.implement(&name_of(&writer, &found), &body, code)
}
