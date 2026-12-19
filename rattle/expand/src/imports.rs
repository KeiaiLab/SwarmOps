//! Takes the imports of the expanded derives out where nothing else uses them.
//!
//! `use serde::{Deserialize, Serialize};` brings in a derive macro and a trait under each
//! name, and `use schemars::JsonSchema;` does the same. Once the derives are gone, the
//! import is unused unless the code around it names the trait or calls one of its functions,
//! and an unused import is a warning.

use std::ops::Range;

use crate::lex::Kind;
use crate::parse::Source;

/// A derive's name with the crate it comes from and the functions whose call needs the
/// trait of that name in scope. A function written after a colon counts only when it is
/// called by a path, as in `T::parse()`: a method of that name is too common to tell.
type Name = (&'static str, &'static str, &'static [&'static str]);

/// The names the expander takes out of derive lists.
const NAMES: [Name; 7] = [
    ("serde", "Serialize", &["serialize"]),
    ("serde", "Deserialize", &["deserialize"]),
    (
        "schemars",
        "JsonSchema",
        &["schema_name", "schema_id", "json_schema", "inline_schema"],
    ),
    (
        "clap",
        "Parser",
        &[
            ":parse",
            ":try_parse",
            "parse_from",
            "try_parse_from",
            "update_from",
            "try_update_from",
        ],
    ),
    (
        "clap",
        "Args",
        &["group_id", "augment_args", "augment_args_for_update"],
    ),
    (
        "clap",
        "Subcommand",
        &[
            "augment_subcommands",
            "augment_subcommands_for_update",
            "has_subcommand",
        ],
    ),
    (
        "clap",
        "ValueEnum",
        &["value_variants", "to_possible_value", ":from_str"],
    ),
];

/// One `use` declaration: its tokens from `use` to the semicolon, and the brace that opens
/// the block or module it stands in.
struct Use {
    tokens: Range<usize>,
    scope: Option<usize>,
}

/// Every `use` declaration of the file.
fn declarations(source: &Source<'_>) -> Vec<Use> {
    let mut uses = Vec::new();
    let mut braces: Vec<usize> = Vec::new();
    let mut index = 0;
    while index < source.tokens.len() {
        match source.text(index) {
            "{" => braces.push(index),
            "}" => {
                braces.pop();
            }
            "use" if source.kind(index) == Some(Kind::Ident) => {
                // The keyword also starts the captures of an opaque type, as in `impl T + use<'a>`.
                let declares = !source.is(index + 1, "<");
                let end = (index..source.tokens.len()).find(|at| source.is(*at, ";"));
                if let (true, Some(end)) = (declares, end) {
                    uses.push(Use {
                        tokens: index..end + 1,
                        scope: braces.last().copied(),
                    });
                    index = end;
                }
            }
            _ => {}
        }
        index += 1;
    }
    uses
}

/// The token of the name where the declaration imports it from its crate under its own name.
fn imported(source: &Source<'_>, tokens: &Range<usize>, name: Name) -> Option<usize> {
    let mut root = tokens.start + 1;
    while source.is(root, ":") {
        root += 1;
    }
    if !source.is(root, name.0) {
        return None;
    }
    tokens.clone().find(|at| {
        source.is(*at, name.1)
            && matches!(source.text(*at - 1), ":" | "{" | ",")
            && matches!(source.text(*at + 1), "," | "}" | ";")
    })
}

/// Whether the tokens in `range` use the trait `name`: they name it, or call one of its
/// functions the way a trait function is called. Imports and the ranges in `skip` do not count. A nested
/// module counts only if it takes its names from this one with `use super::*` and does not
/// import the trait itself.
fn used(
    source: &Source<'_>,
    range: Range<usize>,
    name: Name,
    uses: &[Use],
    skip: &[Range<usize>],
) -> bool {
    let mut index = range.start;
    while index < range.end {
        if let Some(declaration) = uses
            .iter()
            .find(|declaration| declaration.tokens.start == index)
        {
            index = declaration.tokens.end;
            continue;
        }
        let offset = source.offset(index);
        if let Some(skipped) = skip.iter().find(|skipped| skipped.contains(&offset)) {
            index = source
                .tokens
                .partition_point(|token| token.start < skipped.end);
            continue;
        }
        let module = source.is(index, "mod")
            && source.kind(index + 1) == Some(Kind::Ident)
            && source.is(index + 2, "{");
        if module {
            let close = source.partner(index + 2);
            let body = index + 3..close;
            let globs = body.clone().any(|at| {
                source.is(at, "super") && source.is(at + 1, ":") && source.is(at + 3, "*")
            });
            let own = uses.iter().any(|declaration| {
                body.contains(&declaration.tokens.start)
                    && imported(source, &declaration.tokens, name).is_some()
            });
            if globs && !own && used(source, body, name, uses, skip) {
                return true;
            }
            index = close + 1;
            continue;
        }
        let before = if index > 0 {
            source.text(index - 1)
        } else {
            ""
        };
        let called = source.is(index + 1, "(")
            && name
                .2
                .iter()
                .any(|function| match function.strip_prefix(':') {
                    Some(function) => source.is(index, function) && before == ":",
                    None => source.is(index, function) && matches!(before, "." | ":"),
                });
        if source.is(index, name.1) || called {
            return true;
        }
        index += 1;
    }
    false
}

/// The declaration's text without the tokens in `dropped`, or nothing if no import is left.
fn rewritten(source: &Source<'_>, tokens: &Range<usize>, dropped: &[usize]) -> Option<String> {
    let mut texts: Vec<&str> = Vec::new();
    for index in tokens.clone() {
        if dropped.contains(&index) {
            if source.is(index + 1, ",") && !dropped.contains(&(index + 1)) {
                continue;
            }
            if texts.last() == Some(&",") {
                texts.pop();
            }
            continue;
        }
        let after_dropped = index > 0 && dropped.contains(&(index - 1)) && source.is(index, ",");
        if !after_dropped {
            texts.push(source.text(index));
        }
    }
    // A list laid out over several lines ends in a comma, which goes with the line breaks.
    let mut at = 1;
    while at < texts.len() {
        if texts[at] == "}" && texts[at - 1] == "," {
            texts.remove(at - 1);
        } else {
            at += 1;
        }
    }
    while let Some(open) = texts.iter().position(|text| *text == "{") {
        let close = open + texts[open..].iter().position(|text| *text == "}")?;
        let inner = &texts[open + 1..close];
        if inner.is_empty() {
            return None;
        }
        let single = !inner.contains(&",") && !inner.contains(&"{") && inner != ["self"];
        if !single {
            break;
        }
        texts.remove(close);
        texts.remove(open);
    }
    if texts.len() >= 2 && texts[texts.len() - 2] == ":" {
        return None;
    }
    let mut text = String::new();
    for part in texts {
        match part {
            "use" => text.push_str("use "),
            "," => text.push_str(", "),
            "as" => text.push_str(" as "),
            _ => text.push_str(part),
        }
    }
    Some(text)
}

/// What becomes of one declaration.
enum Outcome {
    /// It stays as it is.
    Same,
    /// It imports less.
    Text(String),
    /// It imports nothing any more.
    Gone,
}

/// The bytes of a declaration, from `use` to its semicolon.
fn bytes(source: &Source<'_>, declaration: &Use) -> Range<usize> {
    source.offset(declaration.tokens.start)..source.tokens[declaration.tokens.end - 1].end
}

/// The offset of the start of the line that holds `offset`.
fn line_start(src: &str, offset: usize) -> usize {
    src[..offset].rfind('\n').map_or(0, |newline| newline + 1)
}

/// Whether nothing else stands on the lines of the declaration at `bytes`.
fn alone(src: &str, bytes: &Range<usize>) -> bool {
    let after = &src[bytes.end..];
    src[line_start(src, bytes.start)..bytes.start]
        .trim()
        .is_empty()
        && (after.is_empty() || after.starts_with('\n'))
}

/// Where rustfmt puts a declaration among its neighbours: by the parts of its path, the
/// path keywords first and a braced list last.
fn order(declaration: &str) -> Vec<(u8, &str)> {
    let path = declaration.trim_start_matches("use ").trim_end_matches(';');
    let (head, list) = match path.find('{') {
        Some(brace) => (&path[..brace], Some(&path[brace..])),
        None => (path, None),
    };
    let mut parts: Vec<(u8, &str)> = head
        .split("::")
        .filter(|part| !part.is_empty())
        .map(|part| match part {
            "self" => (0, part),
            "super" => (1, part),
            "crate" => (2, part),
            _ => (3, part),
        })
        .collect();
    parts.extend(list.map(|list| (4, list)));
    parts
}

/// The change to a run of declarations that stand on successive lines, or to one that
/// shares its line: a range of bytes and the text that replaces it. A run that was in
/// rustfmt's order is put back in it, and a run that goes whole takes one of the blank
/// lines around it along.
fn rewrite(source: &Source<'_>, uses: &[Use], outcomes: &[Outcome]) -> (Range<usize>, String) {
    let src = source.src;
    let first = bytes(source, &uses[0]);
    if !alone(src, &first) {
        return match &outcomes[0] {
            Outcome::Text(text) => (first, text.clone()),
            Outcome::Same | Outcome::Gone => {
                let rest = &src[first.end..];
                let spaces = rest.len() - rest.trim_start_matches(' ').len();
                (first.start..first.end + spaces, String::new())
            }
        };
    }
    let begin = line_start(src, first.start);
    let indent = &src[begin..first.start];
    let before: Vec<&str> = uses
        .iter()
        .map(|declaration| &src[bytes(source, declaration)])
        .collect();
    let last = bytes(source, &uses[uses.len() - 1]);
    let mut end = (last.end + 1).min(src.len());
    let sorted = before
        .windows(2)
        .all(|pair| order(pair[0]) <= order(pair[1]));
    let mut lines: Vec<&str> = before
        .iter()
        .zip(outcomes)
        .filter_map(|(text, outcome)| match outcome {
            Outcome::Same => Some(*text),
            Outcome::Text(text) => Some(text.as_str()),
            Outcome::Gone => None,
        })
        .collect();
    if sorted {
        lines.sort_by_key(|line| order(line));
    }
    if lines.is_empty() {
        let above = &src[..begin];
        let opens = above.is_empty() || above.ends_with("\n\n") || above.ends_with("{\n");
        if opens && src[end..].starts_with('\n') {
            end += 1;
        }
    }
    let lines: Vec<String> = lines
        .iter()
        .map(|line| format!("{indent}{line}\n"))
        .collect();
    let mut text = lines.concat();
    if end == last.end {
        text.truncate(text.trim_end_matches('\n').len());
    }
    (begin..end, text)
}

/// The changes to the file's imports: each a range of bytes and the text that replaces it.
/// `skip` holds the byte ranges of the derive attributes that are being taken out, whose
/// names no longer count as uses.
pub(crate) fn changes(source: &Source<'_>, skip: &[Range<usize>]) -> Vec<(Range<usize>, String)> {
    let uses = declarations(source);
    let outcomes: Vec<Outcome> = uses
        .iter()
        .map(|declaration| {
            let scope = match declaration.scope {
                Some(open) => open + 1..source.partner(open),
                None => 0..source.tokens.len(),
            };
            let dropped: Vec<usize> = NAMES
                .iter()
                .filter_map(|names| {
                    let at = imported(source, &declaration.tokens, *names)?;
                    (!used(source, scope.clone(), *names, &uses, skip)).then_some(at)
                })
                .collect();
            if dropped.is_empty() {
                return Outcome::Same;
            }
            rewritten(source, &declaration.tokens, &dropped).map_or(Outcome::Gone, Outcome::Text)
        })
        .collect();
    let follows = |next: usize| {
        let (above, below) = (bytes(source, &uses[next - 1]), bytes(source, &uses[next]));
        let src = source.src;
        alone(src, &above) && alone(src, &below) && line_start(src, below.start) == above.end + 1
    };
    let mut changes = Vec::new();
    let mut start = 0;
    while start < uses.len() {
        let mut end = start + 1;
        while end < uses.len() && follows(end) {
            end += 1;
        }
        if outcomes[start..end]
            .iter()
            .any(|outcome| !matches!(outcome, Outcome::Same))
        {
            changes.push(rewrite(source, &uses[start..end], &outcomes[start..end]));
        }
        start = end;
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `src` with the changes made.
    fn fixed(src: &str) -> String {
        let source = Source::new(src).expect("the source lexes");
        let mut out = src.to_owned();
        for (bytes, text) in changes(&source, &[]).into_iter().rev() {
            out.replace_range(bytes, &text);
        }
        out
    }

    #[test]
    fn an_unused_pair_goes_whole() {
        assert_eq!(
            fixed("use serde::{Deserialize, Serialize};\nstruct A;\n"),
            "struct A;\n"
        );
        assert_eq!(fixed("use serde::Serialize;"), "");
        assert_eq!(
            fixed("fn f() { use serde::Serialize; g() }"),
            "fn f() { g() }"
        );
    }

    #[test]
    fn a_run_that_goes_takes_a_blank_line_along() {
        let src = "use std::fmt;\n\nuse serde::Serialize;\n\nstruct A;\n";
        assert_eq!(fixed(src), "use std::fmt;\n\nstruct A;\n");
        let first = "mod m {\n    use serde::Serialize;\n\n    struct A;\n}\n";
        assert_eq!(fixed(first), "mod m {\n    struct A;\n}\n");
        let beside = "use camino::Utf8Path;\nuse serde::Serialize;\n\nstruct A;\n";
        assert_eq!(fixed(beside), "use camino::Utf8Path;\n\nstruct A;\n");
    }

    #[test]
    fn the_rest_of_a_list_stays() {
        let left = fixed("use serde::{Deserialize, Deserializer, Serialize, de::Error};");
        assert_eq!(left, "use serde::{Deserializer, de::Error};");
        assert_eq!(
            fixed("use serde::{Serialize, Serializer};\n"),
            "use serde::Serializer;\n"
        );
    }

    #[test]
    fn a_sorted_run_stays_sorted() {
        let src = "use a::B;\nuse serde::de::Error;\nuse serde::{Deserialize, Serialize};\nuse serde_json::Value;\n\
                   fn f() { String::deserialize(d); }\n";
        let expected = "use a::B;\nuse serde::Deserialize;\nuse serde::de::Error;\nuse serde_json::Value;\n\
                        fn f() { String::deserialize(d); }\n";
        assert_eq!(fixed(src), expected);
        let unsorted = "use serde::de::Error;\nuse a::B;\nuse serde::{Deserialize, Serialize};\n\
                        fn f() { String::deserialize(d); }\n";
        let expected = "use serde::de::Error;\nuse a::B;\nuse serde::Deserialize;\n\
                        fn f() { String::deserialize(d); }\n";
        assert_eq!(fixed(unsorted), expected);
    }

    #[test]
    fn a_named_trait_keeps_its_import() {
        let named = "use serde::Serialize;\nfn f<T: Serialize>(_: T) {}";
        assert_eq!(fixed(named), named);
        let call = "use serde::{Deserialize, Serialize};\nfn f() { String::deserialize(d); }";
        assert_eq!(
            fixed(call),
            "use serde::Deserialize;\nfn f() { String::deserialize(d); }"
        );
    }

    #[test]
    fn a_nested_module_counts_when_it_globs() {
        let globbing = "use serde::Serialize;\nmod tests { use super::*; fn f<T: Serialize>() {} }";
        assert_eq!(fixed(globbing), globbing);
        let apart = "use serde::Serialize;\nmod tests { fn f<T: serde::Serialize>() {} }";
        assert_eq!(fixed(apart), "mod tests { fn f<T: serde::Serialize>() {} }");
    }

    #[test]
    fn other_crates_renames_and_captures_are_left_alone() {
        let src = "use other::Serialize;\nuse serde::Serialize as S;\nfn f<'a>() -> impl Sized + use<'a> {}";
        assert_eq!(fixed(src), src);
    }
}
