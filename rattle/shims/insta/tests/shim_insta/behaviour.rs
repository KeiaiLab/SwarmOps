//! What SwarmOps' tests rely on of `insta`, seen from outside it: which file a snapshot is, by
//! its name or by the name of the test function, and which values match what the file holds.
//! The file names `insta` alone, so it is a module of a test crate of the Rattle build, where
//! that name is the shim (`rattle/shims/insta`), and of Cargo, where it is the crate itself:
//! both have to pass it, against the same files of `snapshots/`, which the crate wrote
//! (`INSTA_UPDATE=always` under Cargo writes them again).
//!
//! The assertions have the shapes of those in `crates/swarmops-cli/tests`: a method's or a
//! function's result, a variable, a reference, each with a name before it or without one.

use std::collections::BTreeMap;
use std::fmt;

use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::{Value, json};

/// A recorded run, as the CLI's tests keep one.
struct Session {
    /// The steps so far.
    steps: Vec<Value>,
}

impl Session {
    /// A run of two steps.
    fn new() -> Self {
        Self {
            steps: vec![
                json!({"args": "init [tmp]/store", "exit": 0, "stdout": {"ok": true, "api": 1}}),
                json!({"args": "info", "exit": 6, "stdout": null, "stderr": ""}),
            ],
        }
    }

    /// The steps as one value.
    fn transcript(&mut self) -> Value {
        Value::Array(self.steps.clone())
    }
}

/// An envelope without the part that changes from run to run.
fn golden(envelope: &Value) -> Value {
    let mut envelope = envelope.clone();
    envelope.as_object_mut().expect("an object").remove("meta");
    envelope
}

/// A value whose JSON is written field by field, in an order that is not the alphabet's.
struct Record {
    /// The last field of the alphabet, written first.
    zone: u8,
    /// A field that may be nothing.
    note: Option<&'static str>,
    /// A number with a fraction.
    ratio: f64,
    /// A map whose keys are numbers.
    counts: BTreeMap<u32, bool>,
}

impl Serialize for Record {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut record = serializer.serialize_struct("Record", 4)?;
        record.serialize_field("zone", &self.zone)?;
        record.serialize_field("note", &self.note)?;
        record.serialize_field("ratio", &self.ratio)?;
        record.serialize_field("counts", &self.counts)?;
        record.end()
    }
}

/// A value that displays as a screen of text.
struct Screen(&'static str);

impl fmt::Display for Screen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "$ so --help\n{}\n", self.0)
    }
}

#[test]
fn a_named_snapshot_is_the_file_of_its_name() {
    let text = String::from("$ swarmops --human info\n[exit 0]\nstore [tmp]/store\n");
    insta::assert_snapshot!("named_text", text);
    let envelope = json!({"ok": false, "error": {"code": "E_BUSY"}, "meta": {"ms": 3}});
    insta::assert_json_snapshot!("named_json", golden(&envelope));
    // A trailing comma changes nothing.
    insta::assert_snapshot!("named_text", text,);
    insta::assert_json_snapshot!("named_json", golden(&envelope),);
}

#[test]
fn a_snapshot_without_a_name_has_the_functions() {
    let mut s = Session::new();
    insta::assert_json_snapshot!(s.transcript());
}

#[test]
fn test_a_leading_test_is_left_out_of_the_name() {
    let screen = Screen("Source control for coding-agent swarms");
    insta::assert_snapshot!(screen);
}

#[test]
fn a_functions_further_snapshots_are_numbered() {
    let mut s = Session::new();
    insta::assert_json_snapshot!(s.transcript());
    s.steps.truncate(1);
    insta::assert_json_snapshot!(s.transcript());
    insta::assert_snapshot!("a third, with text");
    // A name of its own does not count.
    insta::assert_snapshot!("named_between", "named");
    insta::assert_snapshot!(String::from("a fourth"),);
}

#[test]
fn a_snapshot_in_a_closure_has_the_functions_name() {
    let assert = |value: &Value| {
        insta::assert_json_snapshot!(value);
    };
    assert(&json!(["from", "a", "closure"]));
}

#[test]
fn json_is_written_as_the_crate_writes_it() {
    let mut counts = BTreeMap::new();
    counts.insert(10, true);
    counts.insert(9, false);
    let record = Record {
        zone: 7,
        note: None,
        ratio: 2.0,
        counts,
    };
    insta::assert_json_snapshot!("record", record);
    let noted = Record {
        zone: 0,
        note: Some("a \"quoted\" note\twith a tab, a \\ and \u{1b}[0m"),
        ratio: -0.125,
        counts: BTreeMap::new(),
    };
    insta::assert_json_snapshot!("record_with_a_note", &noted);
    insta::assert_json_snapshot!(
        "values",
        json!({
            "empty": {"list": [], "map": {}, "text": ""},
            "nested": [[1, [2, [3]]], {"deep": {"deeper": [null, true, false]}}],
            "numbers": [0, -1, 18_446_744_073_709_551_615_u64, 1.5, 1e21, 1e-7, 3.0],
            "text": "é ☃ and a line\nbelow",
        })
    );
}

#[test]
fn the_white_space_at_the_end_of_a_value_does_not_count() {
    // The file holds the text with nothing after it.
    insta::assert_snapshot!("trimmed", "kept\n  indented\n\n\n");
    insta::assert_snapshot!("trimmed", "kept\n  indented");
    insta::assert_snapshot!("trimmed", "kept\r\n  indented\r\n");
}

// The crate writes a file beside the snapshot when a value differs (`.snap.new`), which a test
// must not leave in the tree: so only the build without the crate holds what a difference does.
#[cfg(not(panic = "unwind"))]
#[test]
#[should_panic(expected = "snapshot assertion for 'trimmed' failed in line")]
fn a_value_that_differs_from_its_snapshot_fails() {
    insta::assert_snapshot!("trimmed", "kept\n indented");
}

#[cfg(not(panic = "unwind"))]
#[test]
#[should_panic(expected = "snapshot assertion for 'never_recorded' failed in line")]
fn a_value_without_a_snapshot_fails() {
    insta::assert_json_snapshot!("never_recorded", json!(null));
}
