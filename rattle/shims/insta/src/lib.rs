//! The part of insta 1.49 that SwarmOps' tests call: `assert_snapshot!` and
//! `assert_json_snapshot!`, each with a name or without one, held to the `.snap` files that the
//! crate itself wrote.
//!
//! It reads a snapshot and never writes one: a test whose value differs from its snapshot, or
//! that has none, fails here, and the snapshot is recorded or reviewed under Cargo, with the
//! crate (`cargo insta review`). So none of the crate's `INSTA_*` variables means anything to
//! it.
//!
//! What is the crate's, and has to stay so for the files to be found and to match:
//!
//! - A snapshot is `snapshots/<module>__<name>.snap` beside the file of the assertion, where
//!   `<module>` is the module's path with `__` for `::`. Without a name it is the test
//!   function's, less a leading `test_`, and a function's second such assertion adds `-2`.
//! - The file is a header between two lines `---`, then the value. Values match if they are
//!   equal once the white space at their ends is gone and `\r\n` is `\n`.
//! - The JSON of a value: two spaces a level, a float always with a fraction, the fields of a
//!   struct in their own order.
//!
//! What differs from the crate:
//!
//! - The header is skipped, not read: a file whose header is not the YAML the crate writes
//!   still matches here.
//! - A failure prints the lines that differ, from the first to the last, not a minimal diff.
//! - No settings (`with_settings!`, filters, redactions, suffixes), no inline snapshots, no
//!   other format than text and JSON, no binary snapshots, no `allow_duplicates!`, no globs.
//! - Under Rattle the build has to tell the test crate the two things Cargo tells it, as
//!   `CARGO_MANIFEST_DIR` and `CARGO_CRATE_NAME` (`rattle/build.sh` does): a test crate there
//!   is not named after its file, and a snapshot's name starts with that name.
//!
//! `crates/swarmops-cli/tests/shim_insta.rs` holds it to the crate.

mod json;
mod snapshot;

/// What the macros expand to. Not for any other use.
#[doc(hidden)]
pub mod _macro_support {
    pub use super::json::to_json;
    pub use super::snapshot::{Site, assert_snapshot, check};
}

/// Where the macro is called: the function, the module, the file, the line and the package.
#[doc(hidden)]
#[macro_export]
macro_rules! _site {
    () => {{
        // A type's name has the path of the function it is declared in.
        struct Here;
        $crate::_macro_support::Site::new(
            ::std::any::type_name::<Here>(),
            module_path!(),
            file!(),
            line!(),
        )
        .in_package(
            option_env!("CARGO_MANIFEST_DIR"),
            option_env!("CARGO_CRATE_NAME"),
        )
    }};
}

/// Holds what a value displays as to its snapshot, and panics if they differ or there is none.
///
/// `assert_snapshot!(value)` names the snapshot after the test function, and
/// `assert_snapshot!("name", value)` gives it a name.
#[macro_export]
macro_rules! assert_snapshot {
    ($name:expr, $value:expr $(,)?) => {
        $crate::_macro_support::assert_snapshot(
            ::core::option::Option::Some($name),
            &::std::string::ToString::to_string(&$value),
            &$crate::_site!(),
        )
    };
    ($value:expr $(,)?) => {
        $crate::_macro_support::assert_snapshot(
            ::core::option::Option::None,
            &::std::string::ToString::to_string(&$value),
            &$crate::_site!(),
        )
    };
}

/// Holds the JSON of a value that serde can write to its snapshot, and panics if they differ
/// or there is none.
///
/// `assert_json_snapshot!(value)` names the snapshot after the test function, and
/// `assert_json_snapshot!("name", value)` gives it a name.
#[macro_export]
macro_rules! assert_json_snapshot {
    ($name:expr, $value:expr $(,)?) => {
        $crate::_macro_support::assert_snapshot(
            ::core::option::Option::Some($name),
            &$crate::_macro_support::to_json(&$value),
            &$crate::_site!(),
        )
    };
    ($value:expr $(,)?) => {
        $crate::_macro_support::assert_snapshot(
            ::core::option::Option::None,
            &$crate::_macro_support::to_json(&$value),
            &$crate::_site!(),
        )
    };
}
