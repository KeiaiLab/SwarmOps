# Notice

swarmops-expand is licensed under the MIT licence. Parts of it follow the sources of
[serde](https://github.com/serde-rs/serde) 1.0.229, which is licensed under
MIT OR Apache-2.0. No file is copied from serde, but the files below were written from
serde's own code and keep its structure and behaviour:

| File | Follows |
|---|---|
| `src/model.rs` (the `rename_all` rules) | `serde_derive/src/internals/case.rs` |
| `src/support/content.rs` | `Content` in `serde_core/src/private/content.rs` and `ContentDeserializer` in `serde/src/private/de.rs` |
| `src/support/tagged.rs` | `TaggedContentVisitor` and `InternallyTaggedUnitVisitor` in `serde/src/private/de.rs` |
| `src/support/flat_de.rs` | `FlatMapDeserializer` and its accessors in `serde/src/private/de.rs` |
| `src/support/flat_ser.rs` | `FlatMapSerializer` in `serde/src/private/ser.rs` |
| `src/support/required.rs` | `missing_field` in `serde/src/private/de.rs` |

The `support` files are written into the `__serde_support` modules the tool generates,
so generated code carries them too; each such module opens with a comment that points here.

serde's licence texts are beside this file: `serde-LICENSE-MIT` and `serde-LICENSE-APACHE`.

## schemars

Parts of swarmops-expand follow the sources of
[schemars](https://github.com/GREsau/schemars) 1.2.3, which is licensed under MIT. No file
is copied from schemars, but the files below were written from its code and keep its
behaviour:

| File | Follows |
|---|---|
| `src/schema.rs` (what is read of an item, and the order the schema is built in) | `schemars_derive/src/schema_exprs.rs`, `schemars_derive/src/attr/` |
| `src/support/schema_insert.rs`, `schema_insert_plain.rs`, `schema_insert_skipped.rs` | `insert_object_property` in `schemars/src/_private/mod.rs`, and the test the derive writes around it |
| `src/support/schema_validate.rs`, `schema_pattern.rs` | `insert_validation_property` in `schemars/src/_private/mod.rs` |
| `src/support/schema_describe.rs` | `insert_metadata_property_if_nonempty` in `schemars/src/_private/mod.rs` |
| `src/support/schema_unit.rs`, `schema_tagged.rs` | `new_unit_enum_variant` and `new_externally_tagged_enum_variant` in `schemars/src/_private/mod.rs` |
| `src/support/schema_strings.rs`, `schema_one_of.rs`, `schema_listed.rs` | the enum schemas of `schemars_derive/src/schema_exprs.rs`; the reading of doc comments in `schemars_derive/src/attr/doc.rs` and `schemars/src/_private/rustdoc.rs` |

These `support` files are written into the `__schemars_support` modules the tool generates;
each such module opens with a comment that points here.

schemars' licence text is beside this file: `schemars-LICENSE-MIT`.

## clap and heck

Parts of swarmops-expand follow the sources of
[clap_derive](https://github.com/clap-rs/clap) 4.6.7 and of
[heck](https://github.com/withoutboats/heck) 0.5.0, which clap_derive cases names with. Both
are licensed under MIT OR Apache-2.0. No file is copied from either, but the files below were
written from their code and keep its behaviour:

| File | Follows |
|---|---|
| `src/clap.rs` (what is read of an item, and the calls a command and its arguments are built with) | `clap_derive/src/item.rs`, `clap_derive/src/derives/` |
| `src/clap.rs` (the reading of doc comments) | `clap_derive/src/utils/doc_comments.rs` |
| `src/clap.rs` (the casing of names) | `heck/src/lib.rs` and its `kebab.rs`, `snake.rs`, `shouty_snake.rs` |
| `src/support/clap_arg.rs`, `clap_args.rs`, `clap_subcommands.rs`, `clap_relaxed.rs` | what `clap_derive/src/derives/args.rs` and `subcommand.rs` write for a command that updates a value |
| `src/support/clap_required.rs`, `clap_many.rs`, `clap_optional.rs`, `clap_refresh.rs` | the reading and updating of fields in `clap_derive/src/derives/args.rs` |
| `src/support/clap_missing.rs`, `clap_unrecognized.rs` | the errors of `clap_derive/src/derives/subcommand.rs` |
| `src/support/clap_name_of.rs` | the default of a `value_enum` argument in `clap_derive/src/item.rs` |

These `support` files are written into the `__clap_support` modules the tool generates; each
such module opens with a comment that points here.

The licence texts are beside this file: `clap-LICENSE-MIT`, `clap-LICENSE-APACHE`,
`heck-LICENSE-MIT` and `heck-LICENSE-APACHE`.
