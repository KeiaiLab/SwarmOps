//! The helper code that generated impls share, and the module that holds it.
//!
//! serde's derives lean on helpers in `serde::__private`, and schemars' on helpers in
//! `schemars::_private`; neither is public. The expander brings its own instead: each module
//! with an expanded item gets private child modules, `__serde_support` and
//! `__schemars_support`, holding the pieces its impls call and no others.
//!
//! Several pieces follow serde's own helpers (MIT OR Apache-2.0) or schemars' (MIT); see
//! `NOTICE.md`.

use std::collections::BTreeSet;

use crate::emit::Code;

/// The name of the module the helpers of the serde impls go in.
pub(crate) const MODULE: &str = "__serde_support";

/// The name of the module the helpers of the `JsonSchema` impls go in.
pub(crate) const SCHEMA_MODULE: &str = "__schemars_support";

/// The name of the module the helpers of the clap impls go in.
pub(crate) const CLAP_MODULE: &str = "__clap_support";

/// One self-contained part of the helper code, in the order the module lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Piece {
    /// `SkipField`: writes a struct field that may be skipped.
    Skip,
    /// `flatten`: writes a flattened field into the map around it.
    FlatSer,
    /// `FieldKey`: reads a field's name as an index.
    FieldKey,
    /// `VariantKey`: reads a variant's name as an index.
    VariantKey,
    /// `read`: reads a field's value from a map.
    Read,
    /// `required`: the value of a field after the map is read.
    Required,
    /// `element`: reads a field from a sequence.
    Element,
    /// `Content`: a buffered value and its deserializer.
    Content,
    /// `tagged` and its companions: reads an internally tagged enum.
    Tagged,
    /// `flattened` and `FlatFieldKey`: reads a flattened field.
    FlatDe,
    /// `object`: an object schema without properties.
    SchemaObject,
    /// `insert`: adds a property to an object schema.
    SchemaInsert,
    /// `is_option`: whether a type takes its schema from an `Option`.
    SchemaOption,
    /// `insert_plain`: adds a property with no default and no rule to skip it.
    SchemaInsertPlain,
    /// `insert_skipped`: adds a property with a rule to skip it and no default.
    SchemaInsertSkipped,
    /// `describe`: sets a schema's description.
    SchemaDescribe,
    /// `validate`: sets a validation keyword.
    SchemaValidate,
    /// `pattern`: sets the pattern a string must match.
    SchemaPattern,
    /// `default`: sets a schema's default.
    SchemaDefault,
    /// `strings`: the schema of a string that is one of a few.
    SchemaStrings,
    /// `unit`: the schema of one fixed string.
    SchemaUnit,
    /// `tagged`: the schema of an object with one fixed key.
    SchemaTagged,
    /// `one_of`: the schema of a value that matches one of several.
    SchemaOneOf,
    /// `listed`: the schema of an enum whose variants a macro lists.
    SchemaListed,
    /// `tuple`: the schema of a tuple struct.
    SchemaTuple,
    /// `arg`: adds an argument to a command.
    ClapArg,
    /// `args`: adds the arguments of a type to a command.
    ClapArgs,
    /// `subcommands`: adds the subcommands of a type to a command.
    ClapSubcommands,
    /// `relaxed`: lets a command that updates a value go without a subcommand.
    ClapRelaxed,
    /// `required`: takes the value of an argument that has one.
    ClapRequired,
    /// `many`: takes the values of an argument that may have several.
    ClapMany,
    /// `optional`: reads a subcommand that may be left out.
    ClapOptional,
    /// `refresh`: updates a subcommand that may be left out.
    ClapRefresh,
    /// `unrecognized`: the error for a subcommand no variant has.
    ClapUnrecognized,
    /// `missing`: the error for a subcommand that was not given.
    ClapMissing,
    /// `name_of`: the name a value of an enum has on the command line.
    ClapNameOf,
}

/// The module a piece goes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Home {
    /// `__serde_support`.
    Serde,
    /// `__schemars_support`.
    Schema,
    /// `__clap_support`.
    Clap,
}

impl Piece {
    /// The piece's code, laid out for column 0, without the header of its file.
    fn text(self) -> &'static str {
        let file = match self {
            Self::Skip => include_str!("support/skip.rs"),
            Self::FlatSer => include_str!("support/flat_ser.rs"),
            Self::FieldKey => include_str!("support/field_key.rs"),
            Self::VariantKey => include_str!("support/variant_key.rs"),
            Self::Read => include_str!("support/read.rs"),
            Self::Required => include_str!("support/required.rs"),
            Self::Element => include_str!("support/element.rs"),
            Self::Content => include_str!("support/content.rs"),
            Self::Tagged => include_str!("support/tagged.rs"),
            Self::FlatDe => include_str!("support/flat_de.rs"),
            Self::SchemaObject => include_str!("support/schema_object.rs"),
            Self::SchemaInsert => include_str!("support/schema_insert.rs"),
            Self::SchemaOption => include_str!("support/schema_option.rs"),
            Self::SchemaInsertPlain => include_str!("support/schema_insert_plain.rs"),
            Self::SchemaInsertSkipped => include_str!("support/schema_insert_skipped.rs"),
            Self::SchemaDescribe => include_str!("support/schema_describe.rs"),
            Self::SchemaValidate => include_str!("support/schema_validate.rs"),
            Self::SchemaPattern => include_str!("support/schema_pattern.rs"),
            Self::SchemaDefault => include_str!("support/schema_default.rs"),
            Self::SchemaStrings => include_str!("support/schema_strings.rs"),
            Self::SchemaUnit => include_str!("support/schema_unit.rs"),
            Self::SchemaTagged => include_str!("support/schema_tagged.rs"),
            Self::SchemaOneOf => include_str!("support/schema_one_of.rs"),
            Self::SchemaListed => include_str!("support/schema_listed.rs"),
            Self::SchemaTuple => include_str!("support/schema_tuple.rs"),
            Self::ClapArg => include_str!("support/clap_arg.rs"),
            Self::ClapArgs => include_str!("support/clap_args.rs"),
            Self::ClapSubcommands => include_str!("support/clap_subcommands.rs"),
            Self::ClapRelaxed => include_str!("support/clap_relaxed.rs"),
            Self::ClapRequired => include_str!("support/clap_required.rs"),
            Self::ClapMany => include_str!("support/clap_many.rs"),
            Self::ClapOptional => include_str!("support/clap_optional.rs"),
            Self::ClapRefresh => include_str!("support/clap_refresh.rs"),
            Self::ClapUnrecognized => include_str!("support/clap_unrecognized.rs"),
            Self::ClapMissing => include_str!("support/clap_missing.rs"),
            Self::ClapNameOf => include_str!("support/clap_name_of.rs"),
        };
        let header: usize = file
            .split_inclusive('\n')
            .take_while(|line| line.starts_with("//!"))
            .map(str::len)
            .sum();
        file[header..].trim_start_matches('\n')
    }

    /// The module the piece goes in.
    fn home(self) -> Home {
        if self >= Self::ClapArg {
            Home::Clap
        } else if self >= Self::SchemaObject {
            Home::Schema
        } else {
            Home::Serde
        }
    }

    /// The pieces this one calls.
    fn needs(self) -> &'static [Self] {
        match self {
            Self::Tagged => &[Self::Content, Self::VariantKey],
            Self::FlatDe => &[Self::Content],
            Self::SchemaInsertPlain | Self::SchemaInsertSkipped => {
                &[Self::SchemaInsert, Self::SchemaOption]
            }
            Self::SchemaPattern => &[Self::SchemaValidate],
            Self::SchemaUnit => &[Self::SchemaDescribe],
            Self::SchemaListed => &[Self::SchemaStrings, Self::SchemaUnit, Self::SchemaOneOf],
            _ => &[],
        }
    }
}

/// The `use` lines of the module, each with the text that shows a piece needs it.
const IMPORTS: [(&str, &str); 4] = [
    ("use ::core::fmt;", "fmt::"),
    ("use ::core::marker::PhantomData;", "PhantomData"),
    ("use ::serde::de;", "de::"),
    ("use ::serde::ser;", "ser::"),
];

/// The comment that opens the module: where its code comes from.
const NOTICE: &str = "// Parts of this module follow serde's own helpers (MIT OR Apache-2.0); \
                      see swarmops-expand's NOTICE.md.";

/// The alias every piece that names a field or a variant uses.
const NAME_ALIAS: &str =
    "/// The name of a type, a variant or a field.\ntype Name = &'static str;\n";

/// The comment that opens the module of the schema helpers: where its code comes from.
const SCHEMA_NOTICE: &str = "// Parts of this module follow schemars' own helpers (MIT); see \
                             swarmops-expand's NOTICE.md.";

/// The names the schema helpers import, by the path they come from.
const SCHEMA_IMPORTS: [(&str, [&str; 2]); 2] = [
    ("::schemars", ["JsonSchema", "Schema"]),
    ("::serde_json", ["Map", "Value"]),
];

/// The comment that opens the module of the clap helpers: where its code comes from.
const CLAP_NOTICE: &str = "// Parts of this module follow clap's derive (MIT OR Apache-2.0); see \
                           swarmops-expand's NOTICE.md.";

/// Whether `text` holds `word` as a whole identifier.
fn names(text: &str, word: &str) -> bool {
    let inner = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    text.match_indices(word)
        .any(|(at, _)| !text[..at].ends_with(inner) && !text[at + word.len()..].starts_with(inner))
}

/// Writes the module of the serde helpers `pieces`.
fn serde_module(pieces: &[Piece], code: &mut Code) {
    code.line("/// What the serde impls of this module share. Generated by swarmops-expand.");
    code.open(&format!("mod {MODULE} {{"));
    code.line(NOTICE);
    code.blank();
    for (import, sign) in IMPORTS {
        if pieces.iter().any(|piece| piece.text().contains(sign)) {
            code.line(import);
        }
    }
    if pieces.iter().any(|piece| piece.text().contains("Name")) {
        code.blank();
        code.block(NAME_ALIAS);
    }
    for piece in pieces {
        code.blank();
        code.block(piece.text());
    }
    code.close("}");
}

/// Writes the module of the schema helpers `pieces`.
fn schema_module(pieces: &[Piece], code: &mut Code) {
    code.line("/// What the JsonSchema impls of this module share. Generated by swarmops-expand.");
    code.open(&format!("mod {SCHEMA_MODULE} {{"));
    code.line(SCHEMA_NOTICE);
    code.blank();
    for (path, items) in SCHEMA_IMPORTS {
        let used: Vec<&str> = items
            .into_iter()
            .filter(|item| pieces.iter().any(|piece| names(piece.text(), item)))
            .collect();
        match used.as_slice() {
            [] => {}
            [one] => code.line(&format!("use {path}::{one};")),
            several => code.line(&format!("use {path}::{{{}}};", several.join(", "))),
        }
    }
    for piece in pieces {
        code.blank();
        code.block(piece.text());
    }
    code.close("}");
}

/// Writes the module of the clap helpers `pieces`.
fn clap_module(pieces: &[Piece], code: &mut Code) {
    code.line("/// What the clap impls of this module share. Generated by swarmops-expand.");
    code.open(&format!("mod {CLAP_MODULE} {{"));
    code.line(CLAP_NOTICE);
    for piece in pieces {
        code.blank();
        code.block(piece.text());
    }
    code.close("}");
}

/// Writes the helper modules holding `pieces` and what they call, starting at column `base`:
/// the module of the serde helpers, then the one of the schema helpers, then the one of the
/// clap helpers.
pub(crate) fn modules(pieces: &BTreeSet<Piece>, base: usize) -> String {
    let mut all = pieces.clone();
    loop {
        let before = all.len();
        for piece in all.clone() {
            all.extend(piece.needs().iter().copied());
        }
        if all.len() == before {
            break;
        }
    }
    let of = |home: Home| -> Vec<Piece> {
        all.iter()
            .copied()
            .filter(|piece| piece.home() == home)
            .collect()
    };
    let mut code = Code::new(base);
    let mut first = true;
    for home in [Home::Serde, Home::Schema, Home::Clap] {
        let pieces = of(home);
        if pieces.is_empty() {
            continue;
        }
        if !first {
            code.blank();
        }
        first = false;
        match home {
            Home::Serde => serde_module(&pieces, &mut code),
            Home::Schema => schema_module(&pieces, &mut code),
            Home::Clap => clap_module(&pieces, &mut code),
        }
    }
    code.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_brings_what_it_calls() {
        let text = modules(&BTreeSet::from([Piece::Tagged]), 0);
        assert!(text.contains("pub(super) enum Content<'de>"));
        assert!(text.contains("pub(super) struct VariantKey"));
        assert!(!text.contains("pub(super) struct FieldKey"));
        assert!(!text.contains("use ::serde::ser;"));
    }

    #[test]
    fn the_module_is_indented_to_its_place() {
        let text = modules(&BTreeSet::from([Piece::Read]), 4);
        assert!(text.starts_with("    /// What the serde impls"));
        assert!(text.contains("\n        // Parts of this module follow serde's own helpers"));
        assert!(text.contains("\n\n        use ::serde::de;\n"));
        assert!(!text.contains("//!"));
        assert!(text.ends_with("    }\n"));
    }

    #[test]
    fn the_schema_helpers_get_a_module_of_their_own() {
        let pieces = BTreeSet::from([Piece::Read, Piece::SchemaInsertPlain]);
        let text = modules(&pieces, 0);
        let schema = text
            .find("mod __schemars_support {")
            .expect("the schema module");
        assert!(text[..schema].contains("mod __serde_support {"));
        assert!(text[schema..].contains("use ::schemars::{JsonSchema, Schema};\n"));
        assert!(text[schema..].contains("use ::serde_json::{Map, Value};\n"));
        assert!(text[schema..].contains("fn is_option<T: JsonSchema>() -> bool"));
        assert!(!text[schema..].contains("fn describe"));
    }

    #[test]
    fn a_schema_piece_imports_only_what_it_names() {
        let text = modules(&BTreeSet::from([Piece::SchemaDescribe]), 0);
        assert!(text.contains("use ::schemars::Schema;\n"));
        assert!(text.contains("use ::serde_json::Value;\n"));
        assert!(!text.contains("mod __serde_support"));
    }
}
