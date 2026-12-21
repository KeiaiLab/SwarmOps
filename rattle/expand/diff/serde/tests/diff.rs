//! Compares serde's derives with the impls `swarmops-expand` writes.
//!
//! The same code runs over both modules: it writes each value with every format and reads
//! each type from inputs made from what the real derives wrote, with one thing wrong at a
//! time. The two logs have to be the same, line for line.

use std::collections::BTreeMap;

use crate::support::{Corpus, Log};
use serde::de::IntoDeserializer;
use serde::de::value::{BytesDeserializer, Error as ValueError, MapDeserializer};
use serde_json::{Value, json};

/// The entries of a map whose keys no format above writes.
type Pairs<K> = Vec<(K, &'static str)>;

/// Runs every case over one of the two modules.
macro_rules! run {
    ($module:ident, $corpus:expr, $d:tt) => {{
        use swarmops_expand_diff::$module::*;

        let corpus: &Corpus = $corpus;
        let mut log = Log::default();

        /// Writes the values of a type, then reads the type from its inputs.
        macro_rules! both {
            ($ty:ty, $name:literal, [$d($value:expr),* $d(,)?]) => {{
                $d(log.ser($name, &$value);)*
                read!($ty, $name);
            }};
        }
        /// Reads a type from its inputs.
        macro_rules! read {
            ($ty:ty, $name:literal) => {{
                log.probe::<$ty>($name);
                for input in corpus.json($name) {
                    log.json::<$ty>($name, input);
                    log.owned::<$ty>($name, input);
                }
                for input in corpus.bytes($name) {
                    log.bytes::<$ty>($name, input);
                }
            }};
        }

        let text = |text: &str| text.to_owned();
        let kebab = Kebab {
            first_name: text("Ada"),
            retry_after_ms: Some(5),
        };

        both!(Plain, "Plain", [
            Plain { name: text("a"), note: None, count: 7, r#type: 1, tail: None },
            Plain { name: text("b"), note: Some(text("n")), count: 0, r#type: 255, tail: Some(true) },
        ]);
        both!(Camel, "Camel", [
            Camel {
                protocol_version: text("1"),
                item_list: vec![],
                is_error: false,
                retry_count: 0,
                other_count: 0,
                extra_map: BTreeMap::new(),
                last_seen_at: None,
            },
            Camel {
                protocol_version: text("2"),
                item_list: vec![1, 2],
                is_error: true,
                retry_count: 3,
                other_count: 4,
                extra_map: BTreeMap::from([(text("k"), 9)]),
                last_seen_at: Some(10),
            },
        ]);
        both!(Kebab, "Kebab", [kebab.clone(), Kebab { first_name: text(""), retry_after_ms: None }]);
        both!(Strict, "Strict", [
            Strict { oid: 1, parents: vec![], raw: vec![], trees: BTreeMap::new() },
            Strict {
                oid: 2,
                parents: vec![text("p")],
                raw: vec![0, 255, 16],
                trees: BTreeMap::from([(text("t"), b"ab".to_vec())]),
            },
        ]);
        both!(OpError, "OpError", [
            OpError { code: text("E"), details: serde_json::Map::new(), hint: None },
            OpError {
                code: text("E2"),
                details: json!({ "reason": "r", "n": 1 }).as_object().expect("an object").clone(),
                hint: Some(text("h")),
            },
        ]);
        log.seed("OpError", r#"{"code":"E","details":null}"#);
        both!(State, "State", [
            State::Clean,
            State::Rebasing { onto: text("o"), against: text("a") },
            State::InTheMiddleOfSomething { description_of_the_thing: None },
            State::InTheMiddleOfSomething { description_of_the_thing: Some(text("d")) },
        ]);
        log.seed("State", r#"["clean"]"#);
        log.seed("State", r#"["rebasing","o","a"]"#);
        log.seed("State", r#"{"kind":"clean","extra":1}"#);
        log.seed("State", r#"{"onto":"o","kind":"rebasing","against":"a"}"#);
        log.seed("State", r#"{"kind":0}"#);
        both!(Mixed, "Mixed", [
            Mixed::Unit,
            Mixed::New(3),
            Mixed::SomeText(text("t")),
            Mixed::Rec { a: 1, b: None },
            Mixed::Rec { a: 2, b: Some(text("b")) },
            Mixed::Nested(kebab.clone()),
            Mixed::Clash { state: 1, serializer: 2, map: 3 },
        ]);
        log.seed("Mixed", r#"{"rec":[1,"b"]}"#);
        log.seed("Mixed", r#"{"unit":null}"#);
        both!(Units, "Units", [Units::AlphaBeta, Units::Gamma, Units::HTTPServer]);
        both!(One, "One", [One::Only]);
        both!(Code, "Code", [Code::ExistsAlready, Code::NotARepo, Code::Internal]);
        both!(Rev, "Rev", [Rev(text("abc")), Rev(text(""))]);
        both!(Pair, "Pair", [Pair(1, text("a")), Pair(255, text(""))]);
        both!(Renamed, "Renamed", [Renamed(7, None), Renamed(0, Some(text("w")))]);
        log.seed("Renamed", "[7]");
        both!(Meters, "Meters", [Meters(0), Meters(u64::MAX)]);
        log.seed("Meters", "[3]");
        both!(Labelled<u8>, "Labelled<u8>", [Labelled(3u8, Units::Gamma, true)]);
        both!(Labelled<Pair>, "Labelled<Pair>", [
            Labelled(Pair(2, text("b")), Units::HTTPServer, false),
        ]);
        both!(Entry, "Entry", [
            Entry { url: text("u"), push: None, unknown: toml::Table::new() },
            Entry {
                url: text("u2"),
                push: Some(text("p")),
                unknown: toml::Table::from_iter([
                    (text("later"), toml::Value::from(1)),
                    (text("more"), toml::Value::from("x")),
                ]),
            },
        ]);
        both!(Outer, "Outer", [
            Outer { id: 1, inner: kebab.clone(), mode: Mixed::Unit, rest: BTreeMap::new() },
            Outer {
                id: 2,
                inner: kebab.clone(),
                mode: Mixed::New(4),
                rest: BTreeMap::from([(text("zeta"), json!([1, { "a": null }]))]),
            },
            Outer { id: 3, inner: kebab.clone(), mode: Mixed::Nested(kebab.clone()), rest: BTreeMap::new() },
        ]);
        log.seed("Outer", r#"{"id":4,"first-name":"A","rec":{"a":1,"b":"x"},"other":true}"#);
        log.seed("Outer", r#"{"rec":[1,null],"first-name":"A","id":4}"#);
        log.seed("Outer", r#"{"id":4,"first-name":"A"}"#);
        log.seed("Outer", r#"{"id":4,"first-name":"A","unit":null,"new":1}"#);
        both!(Empty, "Empty", [Empty {}]);
        both!(Envelope<Plain>, "Envelope<Plain>", [
            Envelope::<Plain> { ok: false, result: None, error: None },
            Envelope {
                ok: true,
                result: Some(Plain { name: text("a"), note: None, count: 1, r#type: 1, tail: None }),
                error: Some(OpError { code: text("E"), details: serde_json::Map::new(), hint: None }),
            },
        ]);
        both!(Envelope<Units>, "Envelope<Units>", [
            Envelope { ok: true, result: Some(Units::Gamma), error: None },
        ]);
        both!(WireRequest<u32>, "WireRequest<u32>", [WireRequest { op: text("o"), req: 1u32, spare: 0 }]);
        both!(WireRequest<Vec<Kebab>>, "WireRequest<Vec<Kebab>>", [
            WireRequest { op: text("o"), req: vec![kebab.clone()], spare: vec![] },
        ]);
        both!(LongNames, "LongNames", [
            LongNames {
                the_changeset_description_as_it_was_given: None,
                the_number_of_bytes_dropped_from_the_end: 0,
                a_required_field_with_a_name_that_goes_on: text("r"),
                a_defaulted_field_with_a_name_that_goes_on: 1,
            },
            LongNames {
                the_changeset_description_as_it_was_given: Some(text("d")),
                the_number_of_bytes_dropped_from_the_end: 9,
                a_required_field_with_a_name_that_goes_on: text("r"),
                a_defaulted_field_with_a_name_that_goes_on: 25,
            },
        ]);
        both!(nested::Inner, "nested::Inner", [
            nested::Inner { depth: 0, children: vec![] },
            nested::Inner { depth: 1, children: vec![nested::Inner { depth: 2, children: vec![] }] },
        ]);
        both!(Big, "Big", [big!(None), big!(Some(3))]);

        // Types that are only read.
        log.seed("ReadOnly", r#"{"path":"p"}"#);
        log.seed("ReadOnly", r#"{"path":"p","limit_of_the_number_of_entries":3,"units":"alpha_beta"}"#);
        read!(ReadOnly, "ReadOnly");
        log.seed("RawStep", r#"{"args":"a","exit":0,"stdout":{"x":[1, 2]}}"#);
        log.seed("RawStep", r#"{"args":"a","env":{"K":"V"},"stdin":"in","exit":-1,"stdout":null}"#);
        log.probe::<RawStep<'_>>("RawStep");
        for input in corpus.json("RawStep") {
            log.json::<RawStep<'_>>("RawStep", input);
        }
        log.ser("Borrowed", &Borrowed { id: "i", bytes: b"by", maybe: None });
        log.ser("Borrowed", &Borrowed { id: "", bytes: b"", maybe: Some("m") });
        log.seed("Borrowed", r#"{"id":"i\n","bytes":[1],"maybe":null}"#);
        log.probe::<Borrowed<'_>>("Borrowed");
        for input in corpus.json("Borrowed") {
            log.json::<Borrowed<'_>>("Borrowed", input);
        }
        for input in corpus.bytes("Borrowed") {
            log.bytes::<Borrowed<'_>>("Borrowed", input);
        }

        // Types that are only written.
        let id = json!(7);
        log.ser("Response", &Response { jsonrpc: "2.0", id: &id, result: kebab.clone() });
        log.ser("Response", &Response { jsonrpc: "2.0", id: &id, result: 5u8 });
        let error = OpError { code: text("E"), details: serde_json::Map::new(), hint: None };
        log.ser("ErrorResponse", &ErrorResponse { jsonrpc: "2.0", id: None, error: error.clone() });
        log.ser("ErrorResponse", &ErrorResponse { jsonrpc: "2.0", id: Some(&id), error });
        macro_rules! latest {
            ($d($result:expr),* $d(,)?) => {
                $d(log.ser("LatestResult", &LatestResult { result_type: "complete", result: $result, meta: Empty {} });)*
            };
        }
        latest!(
            kebab.clone(),
            BTreeMap::from([(text("k"), 1u8)]),
            Some(kebab.clone()),
            None::<Kebab>,
            (),
            Units::Gamma,
            Mixed::New(1),
            Mixed::Nested(kebab.clone()),
            Rev(text("r")),
            5u8,
            text("s"),
            vec![1u8],
            true,
            Entry { url: text("u"), push: None, unknown: toml::Table::from_iter([(text("x"), toml::Value::from(1))]) },
        );

        // A struct that is declared in a function.
        for input in corpus.json("Kebab").iter().chain(corpus.json("Plain")) {
            log.lines.push(format!("local {input} => {}", local_identity(input)));
            log.inputs += 1;
        }
        for input in [r#"{"name":"n"}"#, r#"{"name":"n","email":"e"}"#, r#"["n"]"#, "[]", "\u{1}n\u{0}"] {
            log.lines.push(format!("local {input} => {}", local_identity(input)));
            log.inputs += 1;
        }

        // Keys and variants given as numbers and as bytes, which no format above does.
        let numbered = |pairs: Pairs<u64>| MapDeserializer::<_, ValueError>::new(pairs.into_iter());
        let bytes = |pairs: Pairs<&'static [u8]>| {
            MapDeserializer::<_, ValueError>::new(
                pairs.into_iter().map(|(key, value)| (BytesDeserializer::<ValueError>::new(key), value)),
            )
        };
        log.plain::<Kebab, _>("Kebab", "index 0", numbered(vec![(0, "A")]));
        log.plain::<Kebab, _>("Kebab", "index 0 twice", numbered(vec![(0, "A"), (0, "B")]));
        log.plain::<Kebab, _>("Kebab", "index 9", numbered(vec![(0, "A"), (9, "B")]));
        log.plain::<Kebab, _>("Kebab", "bytes", bytes(vec![(b"first-name", "A"), (b"other", "B")]));
        log.plain::<Kebab, _>("Kebab", "bad bytes", bytes(vec![(b"\xff", "A")]));
        log.plain::<Rev, _>("Rev", "str", "r".into_deserializer());
        log.plain::<Rev, _>("Rev", "number", 5u8.into_deserializer());
        for index in [0u32, 1, 2, 3, 99] {
            log.plain::<Units, _>("Units", &format!("index {index}"), index.into_deserializer());
            log.plain::<Code, _>("Code", &format!("index {index}"), index.into_deserializer());
            log.plain::<Mixed, _>("Mixed", &format!("index {index}"), index.into_deserializer());
            log.plain::<State, _>("State", &format!("index {index}"), index.into_deserializer());
        }
        for name in ["gamma", "E_INTERNAL", "unit", "nope"] {
            log.plain::<Units, _>("Units", name, name.into_deserializer());
            log.plain::<Code, _>("Code", name, name.into_deserializer());
            log.plain::<Mixed, _>("Mixed", name, name.into_deserializer());
            log.plain::<Units, _>("Units", name, BytesDeserializer::new(name.as_bytes()));
        }
        log.plain::<Strict, _>("Strict", "index 9", numbered(vec![(9, "A")]));
        log.plain::<Strict, _>("Strict", "bad bytes", bytes(vec![(b"\xff\xfe", "A")]));
        log.plain::<ReadOnly, _>("ReadOnly", "index 3", numbered(vec![(0, "p"), (3, "A")]));
        log
    }};
}

/// A `Big` whose optional fields all hold the same thing.
macro_rules! big {
    ($option:expr) => {
        Big {
            field_number_a: $option,
            plain_number_b: String::from("b"),
            field_number_c: $option,
            plain_number_d: String::from("d"),
            field_number_e: $option,
            plain_number_f: String::from("f"),
            field_number_g: $option,
            plain_number_h: String::from("h"),
            field_number_i: $option,
            plain_number_j: String::from("j"),
            field_number_k: $option,
            plain_number_l: String::from("l"),
            field_number_m: $option,
            plain_number_n: String::from("n"),
            field_number_o: $option,
            plain_number_p: String::from("p"),
            field_number_q: $option,
            plain_number_r: String::from("r"),
            field_number_s: $option,
            plain_number_t: String::from("t"),
            field_number_u: $option,
            plain_number_v: String::from("v"),
            field_number_w: $option,
        }
    };
}

#[test]
fn the_impls_do_what_the_derives_do() {
    let seeds = run!(real, &Corpus::default(), $).seeds;
    let corpus = Corpus::new(&seeds);
    let real = run!(real, &corpus, $);
    let mine = run!(mine, &corpus, $);
    let different: Vec<String> = real
        .lines
        .iter()
        .zip(&mine.lines)
        .filter(|(real, mine)| real != mine)
        .map(|(real, mine)| format!("real: {real}\nmine: {mine}"))
        .collect();
    let accepted = real
        .lines
        .iter()
        .filter(|line| line.contains(" => Ok("))
        .count();
    let refused = real
        .lines
        .iter()
        .filter(|line| line.contains(" => Err("))
        .count();
    println!(
        "{} types, {} values written, {} inputs read ({accepted} accepted, {refused} refused), \
         {} results compared, {} different",
        seeds.len(),
        real.values,
        real.inputs,
        real.lines.len(),
        different.len()
    );
    if let Ok(path) = std::env::var("DIFF_LOG") {
        std::fs::write(path, real.lines.join("\n")).expect("the log is written");
    }
    assert_eq!(real.lines.len(), mine.lines.len());
    assert_eq!((real.values, real.inputs), (mine.values, mine.inputs));
    assert!(
        different.is_empty(),
        "{}",
        different[..different.len().min(20)].join("\n\n")
    );
}

/// What the expander's helper cannot do without serde's private buffer: write a flattened
/// enum's variant that has fields. serde buffers the fields; the impl returns the error
/// serde itself gives where it has no allocator.
#[test]
fn a_flattened_struct_variant_is_the_known_difference() {
    use swarmops_expand_diff::{mine, real};

    let real = real::LatestResult {
        result_type: "complete",
        result: real::Mixed::Rec { a: 1, b: None },
        meta: real::Empty {},
    };
    let mine = mine::LatestResult {
        result_type: "complete",
        result: mine::Mixed::Rec { a: 1, b: None },
        meta: mine::Empty {},
    };
    let written = serde_json::to_string(&real).expect("serde buffers the variant");
    assert_eq!(
        written,
        r#"{"resultType":"complete","rec":{"a":1,"b":null},"_meta":{}}"#
    );
    let refused = serde_json::to_string(&mine).expect_err("the helper has no buffer");
    assert_eq!(
        refused.to_string(),
        "can only flatten structs and maps (got an enum)"
    );
}

#[test]
fn the_expansion_is_current_and_stable() {
    let real = include_str!("../src/real.rs");
    let mine = include_str!("../src/mine.rs");
    let expanded = swarmops_expand::expand(real).expect("the definitions expand");
    assert_eq!(
        expanded, mine,
        "src/mine.rs is not what the expander writes for src/real.rs"
    );
    assert_eq!(
        swarmops_expand::expand(real).expect("they expand again"),
        expanded
    );
    assert_eq!(
        swarmops_expand::expand(mine).expect("the output expands"),
        mine
    );
    assert!(!mine.contains("__private"));
    assert!(!mine.contains("#[allow"));
    assert!(!mine.contains("derive(Serialize") && !mine.contains("Deserialize)]"));
}

/// A value of the kind every case leans on, kept here so the file's imports are all used.
#[test]
fn json_values_compare() {
    assert_eq!(
        json!({ "a": 1 }),
        serde_json::from_str::<Value>(r#"{"a":1}"#).expect("JSON")
    );
}
