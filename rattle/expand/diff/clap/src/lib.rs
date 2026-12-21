//! The workspace's command line twice: `real` with clap's derives, `mine` with the impls that
//! `swarmops-expand` writes in their place. The test compares what the two do.
//!
//! `real` is the file `crates/swarmops-cli/src/cli.rs` itself, read in place; `mine` is what the
//! expander writes for it, which a test writes again and compares byte for byte. The unit tests
//! of the file are compiled in neither: they name the rest of swarmops-cli, which the three
//! modules here do not stand in for, so the library's own test build (which `cargo test` skips:
//! `test = false`) holds nothing. The three modules here stand in for the ones of that crate
//! the file names.

#[cfg(not(test))]
pub(crate) mod help {
    //! The shaping of help screens, which is left out: both copies get the command as built.

    use std::ffi::OsStr;

    /// The name a command line invokes the program by.
    pub(crate) fn invoked(_first: Option<&OsStr>) -> &'static str {
        "swarmops"
    }

    /// The grammar as it is.
    pub(crate) fn shaped(grammar: clap::Command, _bin: &str) -> clap::Command {
        grammar
    }
}

#[cfg(not(test))]
pub(crate) mod output {
    //! The escaping of what is printed.

    /// `text` with each control character escaped.
    pub(crate) fn printable(text: &str) -> String {
        text.escape_debug().to_string()
    }
}

#[cfg(not(test))]
pub(crate) mod version {
    //! What a build says of itself.

    /// The text `--version` prints after the program's name.
    pub(crate) fn version() -> &'static str {
        "0.0.0-diff (two lines\nof it)"
    }
}

// The file has functions only the rest of its crate calls, and is private there: some of its
// fields have their help in an attribute and no doc comment.
#[cfg(not(test))]
#[allow(dead_code, missing_docs)]
pub mod mine;
#[cfg(not(test))]
#[allow(dead_code, missing_docs)]
#[path = "../../../../../crates/swarmops-cli/src/cli.rs"]
pub mod real;
