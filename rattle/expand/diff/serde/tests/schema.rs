//! Compares the schemas of the impls that the expander writes with those of schemars' derive.

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, SchemaGenerator};
use swarmops_expand_diff::{mine_schema, real_schema};

/// Everything schemars says about a type under one set of settings: its name, its id,
/// whether it is inlined, its schema as a root and its schema as a part of another.
fn facts<T: JsonSchema>(settings: SchemaSettings) -> Vec<String> {
    let root = settings
        .clone()
        .into_generator()
        .into_root_schema_for::<T>();
    let mut generator = SchemaGenerator::new(settings);
    let part = generator.subschema_for::<T>();
    let mut definitions: Vec<String> = generator
        .definitions()
        .iter()
        .map(|(name, schema)| format!("{name} = {schema}"))
        .collect();
    definitions.sort();
    vec![
        format!("name: {}", T::schema_name()),
        format!(
            "id: {}",
            T::schema_id().replace("::mine_schema::", "::real_schema::")
        ),
        format!("inline: {}", T::inline_schema()),
        format!(
            "root: {}",
            serde_json::to_string_pretty(&root).expect("a schema is JSON")
        ),
        format!(
            "part: {}",
            serde_json::to_string_pretty(&part).expect("a schema is JSON")
        ),
        format!("definitions: {}", definitions.join("\n")),
    ]
}

/// The settings the schemas are compared under: each dialect, for input and for output, and
/// once with every subschema inlined.
fn settings() -> Vec<(&'static str, SchemaSettings)> {
    let inlined = SchemaSettings::draft2020_12().with(|settings| settings.inline_subschemas = true);
    vec![
        ("2020-12, reading", SchemaSettings::draft2020_12()),
        (
            "2020-12, writing",
            SchemaSettings::draft2020_12().for_serialize(),
        ),
        ("2019-09, reading", SchemaSettings::draft2019_09()),
        ("draft-07, reading", SchemaSettings::draft07()),
        (
            "draft-07, writing",
            SchemaSettings::draft07().for_serialize(),
        ),
        ("OpenAPI 3, reading", SchemaSettings::openapi3()),
        (
            "OpenAPI 3, writing",
            SchemaSettings::openapi3().for_serialize(),
        ),
        ("inlined, reading", inlined.clone()),
        ("inlined, writing", inlined.for_serialize()),
    ]
}

/// Compares the two copies of each type and returns how many facts were compared and the
/// ones that differ.
macro_rules! compare {
    ($d:tt $($ty:ty),+ $(,)?) => {{
        let mut compared = 0_usize;
        let mut different: Vec<String> = Vec::new();
        macro_rules! one {
            ($d ty:ty) => {{
                for (label, settings) in settings() {
                    let real = {
                        use real_schema::*;
                        facts::<$d ty>(settings.clone())
                    };
                    let mine = {
                        use mine_schema::*;
                        facts::<$d ty>(settings)
                    };
                    for (real, mine) in real.iter().zip(&mine) {
                        compared += 1;
                        if real != mine {
                            let ty = stringify!($d ty);
                            different.push(format!("{ty} ({label})\n-- derive\n{real}\n-- impl\n{mine}"));
                        }
                    }
                }
            }};
        }
        $(one!($ty);)+
        (compared, different)
    }};
}

#[test]
fn the_impls_give_the_schemas_the_derive_gives() {
    let (compared, different) = compare!($
        Rev,
        Bare,
        Couple,
        Meters,
        Named,
        Span<u8>,
        Span<Rev>,
        Vec<Couple>,
        Option<Named>,
        Mode,
        Plain,
        Reason,
        Mixed,
        LineRange,
        Identity,
        Request,
        Failure,
        Envelope<Request>,
        Envelope<Vec<Mixed>>,
        Envelope<Option<String>>,
        Envelope<u8>,
        WireRequest<Rev>,
        WireRequest<Envelope<Step>>,
        Pair<Rev, Mode>,
        Pair<u8, Option<Bare>>,
        Empty,
        Step,
        OnlyData,
        Nest,
        Wide,
        Code,
        BareCode,
        Vec<Request>,
        Option<Step>,
        Option<Rev>,
        Option<Bare>,
        std::collections::BTreeMap<String, Code>,
        (Mode, Reason, Wide),
        Box<Identity>,
        [LineRange; 2],
    );
    let types = 33;
    println!(
        "{types} types under {} settings, {compared} facts compared, {} different",
        settings().len(),
        different.len()
    );
    for difference in different.iter().take(5) {
        println!("{difference}\n");
    }
    assert!(different.is_empty(), "{} facts differ", different.len());
}

#[test]
fn a_schema_has_what_its_item_says() {
    let schema = schemars::schema_for!(mine_schema::Request);
    let text = serde_json::to_string(&schema).expect("a schema is JSON");
    assert!(text.contains(r#""description":"The most entries to return: at least 1.""#));
    assert!(text.contains(r#""minimum":1"#) && text.contains(r#""maximum":9"#));
    assert!(text.contains(r#""pattern":"^[a-z]+/[a-z0-9-]+$""#));
    assert!(text.contains(r#""default":"read_write""#));
    assert!(text.contains(r##""$ref":"#/$defs/Rev""##));
}

#[test]
fn the_schema_expansion_is_current_and_stable() {
    let real = include_str!("../src/real_schema.rs");
    let mine = include_str!("../src/mine_schema.rs");
    let expanded = swarmops_expand::expand(real).expect("the definitions expand");
    assert_eq!(
        expanded, mine,
        "src/mine_schema.rs is not what the expander writes for src/real_schema.rs"
    );
    assert_eq!(
        swarmops_expand::expand(mine).expect("the output expands"),
        mine
    );
    for gone in ["_private", "#[allow", "#[serde(", "#[schemars("] {
        assert!(!mine.contains(gone), "the expansion still holds {gone}");
    }
    let derives = mine.lines().filter(|line| line.contains("derive("));
    for line in derives {
        assert!(
            !line.contains("JsonSchema") && !line.contains("Serialize"),
            "{line}"
        );
    }
    assert!(mine.contains("fn properties2("));
}
