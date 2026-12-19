//! The insta shim of the Rattle build (`rattle/shims/insta`) against the `insta` crate it stands
//! in for there: the same JSON for a value, the same value read from a snapshot's file, the same
//! verdict on whether a value matches it, and the files the crate would look for. The shim's
//! own tests (`rattle/shims/insta/tests`) run here over the crate, as the Rattle build runs them
//! over the shim: they hold the macros, which name their own crate and so cannot be read as a
//! module.

#[path = "../../../rattle/shims/insta/src/lib.rs"]
mod mine;

#[path = "../../../rattle/shims/insta/tests/shim_insta/behaviour.rs"]
mod behaviour;

use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use insta::internals::{SnapshotContents, TextSnapshotContents};
use insta::{Snapshot, TextSnapshotKind};
use serde::ser::{
    Serialize, SerializeMap, SerializeStruct, SerializeStructVariant, SerializeTupleStruct,
    SerializeTupleVariant, Serializer,
};
use serde_json::{Map, Number, Value, json};

use mine::_macro_support::{Site, check, to_json};

/// A source of numbers that gives the same ones in every run.
struct Rng(u64);

impl Rng {
    /// The next number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number below `limit`.
    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(limit).unwrap()).unwrap()
    }

    /// One of `choices`.
    fn pick<'a>(&mut self, choices: &[&'a str]) -> &'a str {
        choices[self.below(choices.len())]
    }

    /// A short text of characters that JSON writes in different ways.
    fn text(&mut self) -> String {
        const PARTS: [&str; 16] = [
            "a",
            "key",
            " ",
            "\"",
            "\\",
            "/",
            "\n",
            "\r",
            "\t",
            "\u{8}",
            "\u{c}",
            "\u{0}",
            "\u{1b}",
            "\u{7f}",
            "é",
            "☃\u{1f980}",
        ];
        (0..self.below(5)).map(|_| self.pick(&PARTS)).collect()
    }

    /// A float of any kind: whole, tiny, huge, not finite.
    fn float(&mut self) -> f64 {
        match self.below(6) {
            0 => f64::from_bits(self.next()),
            1 => f64::from(u32::try_from(self.below(1000)).unwrap()),
            2 => f64::from(u32::try_from(self.below(100_000)).unwrap()) / 1000.0 - 50.0,
            3 => [0.0, -0.0, 1e21, 1e-7, 1e300, f64::MIN_POSITIVE][self.below(6)],
            4 => f64::from(f32::from_bits(u32::try_from(self.next() >> 32).unwrap())),
            _ => [f64::NAN, f64::INFINITY, f64::NEG_INFINITY][self.below(3)],
        }
    }

    /// A JSON value at most `depth` levels deep.
    fn value(&mut self, depth: usize) -> Value {
        match self.below(if depth == 0 { 6 } else { 8 }) {
            0 => Value::Null,
            1 => Value::Bool(self.below(2) == 0),
            2 => Value::from(self.next()),
            3 => Value::from(self.next().cast_signed()),
            4 => Number::from_f64(self.float()).map_or(Value::Null, Value::Number),
            5 => Value::String(self.text()),
            6 => (0..self.below(4)).map(|_| self.value(depth - 1)).collect(),
            _ => {
                let mut map = Map::new();
                for _ in 0..self.below(4) {
                    map.insert(self.text(), self.value(depth - 1));
                }
                Value::Object(map)
            }
        }
    }
}

/// The crate's JSON of `value`, as `assert_json_snapshot!` makes it.
fn theirs<T: Serialize>(value: &T) -> String {
    insta::_macro_support::serialize_value(value, insta::_macro_support::SerializationFormat::Json)
}

/// Holds the shim's JSON of `value` to the crate's.
fn same_json<T: Serialize>(value: &T) {
    assert_eq!(to_json(value), theirs(value));
}

/// A value of one of serde's shapes, written by hand: the Rattle build's tool that writes
/// derives out reads every file of `crates/`, and has no need of all of these.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Shape {
    /// A struct around one value.
    Wrapper(i64),
    /// A struct of no value.
    Nothing,
    /// A struct of values without names.
    Pair(u8, &'static str),
    /// A struct of fields, the last of the alphabet first, one of them left out if it is none.
    Record(bool, Option<u8>),
    /// A variant that holds nothing.
    Bare,
    /// A variant that holds a value.
    One(i64),
    /// A variant that holds values without names.
    Several(i64, String),
    /// A variant that holds fields.
    Named(bool, Option<u8>),
    /// Bytes that are written as bytes, not as a sequence.
    Bytes(Vec<u8>),
    /// A map written a key and then its value, and one written an entry at a time.
    Entries(Vec<(String, u8)>, bool),
}

impl Serialize for Shape {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Shape::Wrapper(value) => serializer.serialize_newtype_struct("Wrapper", value),
            Shape::Nothing => serializer.serialize_unit_struct("Nothing"),
            Shape::Pair(first, second) => {
                let mut pair = serializer.serialize_tuple_struct("Pair", 2)?;
                pair.serialize_field(first)?;
                pair.serialize_field(second)?;
                pair.end()
            }
            Shape::Record(zeta, alpha) => {
                let mut record = serializer.serialize_struct("Record", 2)?;
                record.serialize_field("zeta", zeta)?;
                match alpha {
                    Some(_) => record.serialize_field("renamed \"alpha\"", alpha)?,
                    None => record.skip_field("renamed \"alpha\"")?,
                }
                record.end()
            }
            Shape::Bare => serializer.serialize_unit_variant("Kind", 0, "Bare"),
            Shape::One(value) => serializer.serialize_newtype_variant("Kind", 1, "One", value),
            Shape::Several(first, second) => {
                let mut several = serializer.serialize_tuple_variant("Kind", 2, "Several", 2)?;
                several.serialize_field(first)?;
                several.serialize_field(second)?;
                several.end()
            }
            Shape::Named(zeta, alpha) => {
                let mut named = serializer.serialize_struct_variant("Kind", 3, "Named", 2)?;
                named.serialize_field("z", zeta)?;
                named.serialize_field("a", alpha)?;
                named.end()
            }
            Shape::Bytes(bytes) => serializer.serialize_bytes(bytes),
            Shape::Entries(entries, apart) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    if *apart {
                        map.serialize_key(key)?;
                        map.serialize_value(value)?;
                    } else {
                        map.serialize_entry(key, value)?;
                    }
                }
                map.end()
            }
        }
    }
}

/// The variants of every kind.
fn kinds() -> Vec<Shape> {
    vec![
        Shape::Bare,
        Shape::One(1),
        Shape::Several(2, String::from("three")),
        Shape::Named(false, None),
        Shape::Named(true, Some(9)),
    ]
}

/// Every shape serde has, in one value: the shapes above, and those the standard library's
/// types have.
fn shapes() -> impl Serialize {
    let entries = vec![
        (String::from("b"), 1),
        (String::new(), 2),
        (String::from("a"), 3),
    ];
    (
        (
            Shape::Wrapper(-7),
            Shape::Nothing,
            Shape::Pair(1, "two"),
            Shape::Record(true, Some(3)),
            Shape::Record(false, None),
            kinds(),
            Shape::Bytes(vec![0, 1, 254, 255]),
            Shape::Bytes(Vec::new()),
            Shape::Entries(entries.clone(), true),
            Shape::Entries(entries, false),
            Shape::Entries(Vec::new(), false),
        ),
        ((), (-128_i8, '\u{1}', true), None::<String>, Some(3_u16)),
        (0.1_f32, 16_777_216.0_f32, 0.1_f64, 1e21_f64, f64::NAN),
        (i128::MIN, u128::MAX, i64::MIN, u64::MAX),
        (
            BTreeMap::from([(-3, 'a'), (0, '"'), (i32::MAX, 'é')]),
            BTreeMap::from([(0_u128, 0), (u128::from(u64::MAX) + 1, 1)]),
            BTreeMap::from([(Shape::Bare, 0)]),
            BTreeMap::from([(Shape::Wrapper(5), 0), (Shape::Wrapper(-5), 1)]),
            BTreeMap::from([(Some(4_i8), 0)]),
            BTreeMap::from([(String::from("extra"), json!([1, {"two": 2.0}]))]),
        ),
        (
            Vec::<u8>::new(),
            BTreeMap::<String, u8>::new(),
            String::new(),
        ),
    )
}

#[test]
fn the_shim_writes_the_json_the_crate_writes() {
    // 1. Every shape serde has.
    same_json(&shapes());
    same_json(&vec![shapes(), shapes()]);
    same_json(&());
    same_json(&"text");
    same_json(&'c');
    for kind in kinds() {
        same_json(&kind);
        same_json(&Some(kind));
    }
    same_json(&Some(Some(3_u16)));
    same_json(&Some(None::<u16>));
    same_json(&[0_u8; 0]);
    same_json(&BTreeMap::<String, u8>::new());

    // 2. Values as the CLI's tests have them, and floats of every kind.
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for _ in 0..5_000 {
        same_json(&rng.value(4));
        let float = rng.float();
        same_json(&float);
        same_json(&f32::from_bits(u32::try_from(rng.next() >> 32).unwrap()));
        same_json(&BTreeMap::from([(rng.text(), float), (rng.text(), -float)]));
    }
}

/// Whether writing the JSON of `value` panics, for the crate and for the shim.
fn refused<T: Serialize>(value: &T) -> (bool, bool) {
    (
        catch_unwind(AssertUnwindSafe(|| theirs(value))).is_err(),
        catch_unwind(AssertUnwindSafe(|| to_json(value))).is_err(),
    )
}

#[test]
fn the_shim_refuses_the_map_keys_the_crate_refuses() {
    assert_eq!(refused(&BTreeMap::from([(true, 0)])), (true, true));
    assert_eq!(refused(&BTreeMap::from([('k', 0)])), (true, true));
    assert_eq!(refused(&BTreeMap::from([((1, 2), 0)])), (true, true));
    assert_eq!(
        refused(&BTreeMap::from([(Shape::One(1), 0)])),
        (false, false)
    );
    assert_eq!(
        refused(&BTreeMap::from([(Shape::Several(1, String::new()), 0)])),
        (true, true)
    );
    same_json(&BTreeMap::from([(Shape::One(1), 0)]));
    // A key that is a number is written as a signed one, whatever that makes of it.
    same_json(&BTreeMap::from([
        (0, 0),
        (u64::MAX, 1),
        (u64::MAX / 2 + 1, 2),
    ]));
    same_json(&BTreeMap::from([
        (0_u128, 0),
        (u128::from(u64::MAX), 1),
        (u128::from(u64::MAX) + 1, 2),
        (u128::MAX, 3),
        (u128::MAX / 2 + 1, 4),
        (u128::MAX - u128::from(u64::MAX / 2), 5),
        (u128::MAX - u128::from(u64::MAX / 2) - 1, 6),
    ]));
    same_json(&BTreeMap::from([(i128::MIN, 0), (i128::MAX, 1), (-1, 2)]));
}

/// The `.snap` files of `dir`, in the order of their names.
fn snapshots(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "snap")
        })
        .collect();
    files.sort();
    files
}

/// The value the crate reads from the snapshot `file`.
fn their_value(file: &Path) -> SnapshotContents {
    Snapshot::from_file(file)
        .unwrap_or_else(|e| panic!("{}: {e}", file.display()))
        .contents()
        .clone()
}

/// Whether the crate takes `value` for the value `stored` of a snapshot's file.
fn they_match(stored: &SnapshotContents, value: &str) -> bool {
    let value = TextSnapshotContents::new(value.to_owned(), TextSnapshotKind::File);
    *stored == SnapshotContents::Text(value)
}

/// The text of a value the crate read.
fn text_of(contents: &SnapshotContents) -> String {
    match contents {
        SnapshotContents::Text(text) => text.to_string(),
        SnapshotContents::Binary(_) => panic!("a binary snapshot"),
    }
}

#[test]
fn the_shim_finds_and_matches_every_snapshot_of_this_crate() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let shim = manifest.join("../../rattle/shims/insta/tests/shim_insta");
    let mut seen = 0;
    for (tests, source) in [
        (manifest.join("tests"), "crates/swarmops-cli/tests/cli.rs"),
        (shim, "rattle/shims/insta/tests/shim_insta/behaviour.rs"),
    ] {
        for file in snapshots(&tests.join("snapshots")) {
            // 1. The module and the name, as the crate splits a file's name.
            let stem = file.file_stem().unwrap().to_str().unwrap();
            let (module, name) = stem.rsplit_once("__").expect("a module and a name");
            let module_path = module.replace("__", "::");
            let line = line!();
            let site = Site::new("all::a_test::Here", &module_path, source, line)
                .in_package(Some(env!("CARGO_MANIFEST_DIR")), Some("all"));

            // 2. The value the crate reads from the file matches for the shim, and so does it
            //    with white space after it; another value does not.
            let stored = their_value(&file);
            let value = text_of(&stored);
            check(Some(name), &value, &site).unwrap_or_else(|e| panic!("{stem}: {e:?}"));
            check(Some(name), &format!("{value}\n \n"), &site).unwrap();
            let other = format!("{value}\n+");
            assert!(!they_match(&stored, &other), "{stem}");
            let mismatch = check(Some(name), &other, &site).unwrap_err();
            assert_eq!(
                mismatch.to_string(),
                format!("snapshot assertion for '{name}' failed in line {line}")
            );
            seen += 1;
        }
    }
    assert!(seen >= 54, "{seen} snapshots");
}

/// Lines a snapshot may hold: empty, indented, with white space at the end, like a header's.
const LINES: [&str; 10] = [
    "",
    "a",
    "  indented",
    "---",
    "key: value",
    "trailing  ",
    "\t",
    "é ☃",
    "{",
    "source: x",
];

/// Ends of a line; the last line of a text may have none.
const ENDS: [&str; 4] = ["\n", "\n", "\r\n", ""];

/// Headers as the crate writes them, with more or fewer fields.
const HEADERS: [&str; 3] = [
    "---\nsource: crates/x/tests/t.rs\nexpression: value\n---\n",
    "---\nsource: t.rs\nassertion_line: 3\ndescription: \"a: b\"\nexpression: \"f(\\\"---\\\")\"\ninfo:\n  key: value\n---\n",
    "---\r\nsource: t.rs\r\n---\r\n",
];

/// The header of the crate's first versions.
const OLD_HEADER: &str =
    "Created: 2019-01-21T22:03:13.792906+00:00\nCreator: insta@0.3.0\nSource: tests/t.rs\n\n";

/// A text of up to four of `LINES`.
fn lines(rng: &mut Rng) -> String {
    (0..rng.below(5))
        .map(|_| [rng.pick(&LINES), rng.pick(&ENDS)].concat())
        .collect()
}

/// A folder with a snapshot's file `it` to write, and the place of an assertion that reads it.
struct Lab {
    /// The folder, removed at the end.
    _dir: tempfile::TempDir,
    /// The snapshot's file.
    file: PathBuf,
    /// The source file the assertion is in, which need not be there.
    source: String,
}

impl Lab {
    /// A new folder.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("snapshots");
        fs::create_dir(&folder).unwrap();
        Self {
            file: folder.join("all__m__it.snap"),
            source: dir.path().join("t.rs").to_str().unwrap().to_owned(),
            _dir: dir,
        }
    }

    /// Writes `text` as the snapshot's file, and holds the shim's verdict on each of `values`
    /// to the crate's. It gives how many matched and how many did not.
    fn compare(&self, text: &str, values: &[String]) -> (usize, usize) {
        fs::write(&self.file, text).unwrap();
        let stored = their_value(&self.file);
        let site = Site::new("all::m::f::Here", "all::m", &self.source, 1);
        let mut matched = 0;
        for value in values {
            let theirs = they_match(&stored, value);
            let ours = check(Some("it"), value, &site).is_ok();
            assert_eq!(ours, theirs, "{text:?} against {value:?}");
            matched += usize::from(theirs);
        }
        (matched, values.len() - matched)
    }
}

#[test]
fn the_shim_matches_what_the_crate_matches() {
    let lab = Lab::new();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut matched, mut differed) = (0, 0);
    for _ in 0..3_000 {
        // A file as the crate writes one, around any text, and values near the text and far
        // from it.
        let body = lines(&mut rng);
        let values = [
            body.clone(),
            format!("{body}\n\n"),
            format!("{body} \t\r\n"),
            format!(" {body}"),
            format!("{body}."),
            body.replace("\r\n", "\n"),
            body.replace('\n', "\r\n"),
            body.trim_end().to_owned(),
            lines(&mut rng),
        ];
        let (yes, no) = lab.compare(&[rng.pick(&HEADERS), &body].concat(), &values);
        matched += yes;
        differed += no;
    }
    assert!(
        matched > 3_000 && differed > 3_000,
        "{matched} and {differed}"
    );
}

/// What the crate still takes from its first versions: their header, a value that starts with
/// line ends or with a line of three dashes. Each such match makes the crate write a warning to
/// the standard error, past the test harness, so these are few.
#[test]
fn the_shim_matches_what_the_crate_matches_of_its_first_versions() {
    let lab = Lab::new();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let (mut matched, mut differed) = (0, 0);
    for round in 0..6 {
        let body = lines(&mut rng);
        let values = [
            body.clone(),
            format!("\n{body}"),
            format!("\r\n\n{body}"),
            format!("---\n{body}"),
            format!("\n---\n{body}"),
            format!("---\n---\n{body}"),
            format!("--- \n{body}"),
            body.trim().to_owned(),
            body.trim_start_matches('\n').to_owned(),
        ];
        let header = if round % 2 == 0 {
            OLD_HEADER
        } else {
            HEADERS[0]
        };
        let (yes, no) = lab.compare(&[header, &body].concat(), &values);
        matched += yes;
        differed += no;
    }
    assert!(matched > 6 && differed > 6, "{matched} and {differed}");
}

#[test]
fn the_shim_names_a_snapshot_after_its_function() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("snapshots");
    fs::create_dir(&folder).unwrap();
    let source = dir.path().join("deep/t.rs");
    let header = "---\nsource: t.rs\nexpression: value\n---\n";
    for (name, value) in [
        ("lab__m__plain", "one"),
        ("lab__m__plain-2", "two"),
        ("lab__m__plain-3", "three"),
        ("lab__m__prefixed", "prefixed"),
        ("lab__m__in_a_closure", "closure"),
        ("lab__m__in_a_block", "block"),
        ("lab__a__b__c", "nested"),
        ("lab__root", "root"),
        ("lab__m__a__name__with__parts", "named"),
    ] {
        fs::create_dir_all(dir.path().join("deep/snapshots")).unwrap();
        let file = dir.path().join(format!("deep/snapshots/{name}.snap"));
        fs::write(file, format!("{header}{value}\n")).unwrap();
    }
    let source = source.to_str().unwrap();
    // The crate is `lab` to Cargo whatever the build names it.
    let site = |type_name: &'static str, module_path: &'static str| {
        Site::new(type_name, module_path, source, 7).in_package(None, Some("lab"))
    };

    // 1. A function's snapshots without a name: its own, then numbered.
    let plain = site("built::m::plain::Here", "built::m");
    check(None, "one", &plain).unwrap();
    check(None, "two", &plain).unwrap();
    check(Some("plain"), "one", &plain).unwrap();
    check(None, "three", &plain).unwrap();
    let fourth = check(None, "four", &plain).unwrap_err();
    assert_eq!(
        fourth.to_string(),
        "snapshot assertion for 'plain-4' failed in line 7"
    );

    // 2. The function's name: without `test_`, and through closures (rustc's and Rattle's
    //    names for them) and blocks.
    let prefixed = site("built::m::test_prefixed::Here", "built::m");
    check(None, "prefixed", &prefixed).unwrap();
    let closure = site(
        "built::m::in_a_closure::{{closure}}::{{closure}}::Here",
        "built::m",
    );
    check(None, "closure", &closure).unwrap();
    let block = site("built::m::in_a_block::block-1::block-12::Here", "built::m");
    check(None, "block", &block).unwrap();

    // 3. The module's path, and a name with a path separator.
    check(None, "nested", &site("built::a::b::c::Here", "built::a::b")).unwrap();
    check(None, "root", &site("built::root::Here", "built")).unwrap();
    check(Some("a/name\\with/parts"), "named", &plain).unwrap();

    // 4. Without the name Cargo gives the crate, the build's own.
    let unnamed = Site::new("built::m::plain::Here", "built::m", source, 7);
    let missing = check(Some("plain"), "one", &unnamed).unwrap_err();
    assert!(
        format!("{missing:?}").contains("built__m__plain.snap"),
        "{missing:?}"
    );
}

#[test]
fn the_shim_finds_a_file_named_from_the_workspace() {
    // Cargo names a file from the workspace's folder, and tells a crate its package's.
    let site = Site::new(
        "all::cli::usage_error_exits_2_with_envelope::Here",
        "all::cli",
        "crates/swarmops-cli/tests/cli.rs",
        1,
    )
    .in_package(Some(env!("CARGO_MANIFEST_DIR")), Some("all"));
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots/all__cli__usage_error_exits_2_with_envelope.snap");
    let value = text_of(&their_value(&file));
    check(None, &value, &site).unwrap();
}

#[test]
#[should_panic(expected = "snapshot assertion for 'never_recorded' failed in line 3")]
fn the_shim_panics_as_the_crate_does() {
    let site = Site::new("all::m::f::Here", "all::m", "/no/such/folder/t.rs", 3);
    mine::_macro_support::assert_snapshot(Some("never_recorded"), "value", &site);
}

#[test]
#[should_panic(expected = "Insta snapshot name clash detected between 'clash' and 'test_clash'")]
fn the_shim_refuses_two_functions_with_one_snapshot_name() {
    let plain = Site::new("all::m::clash::Here", "all::m", "/no/such/folder/t.rs", 3);
    let prefixed = Site::new(
        "all::m::test_clash::Here",
        "all::m",
        "/no/such/folder/t.rs",
        3,
    );
    let _ = check(None, "value", &plain);
    let _ = check(None, "value", &prefixed);
}
