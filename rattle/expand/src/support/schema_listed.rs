//! `listed`: the schema of an enum whose variants a macro lists.
//!
//! A piece of the generated `__schemars_support` module; the expander leaves this header out.
//! This file follows schemars' own helpers (MIT); see `NOTICE.md`.

/// A schema for an enum of unit variants that a macro lists. Each row is a variant's name
/// and its attributes as `stringify!` writes them; the attributes must be doc comments.
/// The variants without one share a list of names, and each of the others stands alone with
/// its description.
///
/// # Panics
///
/// Panics on an attribute that is not a `///` comment, and on a comment that opens with a
/// `#` heading: schemars' derive reads those in ways this function does not follow.
pub(super) fn listed(rows: &[(&str, &[&str])]) -> Schema {
    let mut plain = Vec::new();
    let mut documented = Vec::new();
    for (name, attributes) in rows {
        if attributes.is_empty() {
            plain.push(*name);
            continue;
        }
        let lines: Vec<&str> = attributes
            .iter()
            .map(|attribute| doc_line(attribute))
            .collect();
        let text = lines.join("\n");
        let text = text.trim_matches(|ch: char| ch.is_ascii_whitespace());
        assert!(
            !text.starts_with('#'),
            "swarmops-expand does not read a doc comment that opens with a heading: {text}"
        );
        documented.push(unit(name, text));
    }
    if documented.is_empty() {
        return strings(&plain);
    }
    if !plain.is_empty() {
        documented.insert(0, strings(&plain));
    }
    one_of(documented)
}

/// The text of the `///` comment that `stringify!` wrote as `attribute`, without the one
/// space that follows the slashes.
fn doc_line(attribute: &str) -> &str {
    let text = attribute
        .strip_prefix("doc")
        .and_then(|rest| rest.trim_start().strip_prefix('='))
        .and_then(|rest| rest.trim_start().strip_prefix('r'))
        .and_then(|rest| rest.trim_matches('#').strip_prefix('"'))
        .and_then(|rest| rest.strip_suffix('"'));
    let Some(text) = text else {
        panic!("swarmops-expand reads only `///` comments here, not #[{attribute}]");
    };
    text.strip_prefix(' ').unwrap_or(text)
}
