//! Writes generated code laid out the way rustfmt lays it out.
//!
//! The expanded file should pass `cargo fmt --check`, so the writer applies the rustfmt rules
//! that matter to the few statement forms the generators emit: the line width, the width at
//! which the arguments of a call, the fields of a struct literal and the items of an array go
//! one to a line, and the forms of a match arm. A line that is too long for every form is
//! written as it is; names of that length are not expected.

/// The widest line.
const MAX_WIDTH: usize = 100;
/// The widest argument list a call keeps on its line.
const CALL_WIDTH: usize = 60;
/// The widest chain of two or more method calls kept on one line.
const CHAIN_WIDTH: usize = 60;
/// The widest field list a struct literal or pattern keeps on its line.
const STRUCT_WIDTH: usize = 18;
/// The widest item list an array keeps on its line.
const ARRAY_WIDTH: usize = 60;
/// The widest item a broken list packs several to a line.
const SHORT_ITEM: usize = 10;

/// One call of a method chain.
pub(crate) enum Link {
    /// A call as it is written, from its dot to its closing parenthesis.
    Call(String),
    /// A call of the method named, whose one argument is an array of these items.
    List(String, Vec<String>),
}

impl Link {
    /// The call on one line.
    fn inline(&self) -> String {
        match self {
            Self::Call(text) => text.clone(),
            Self::List(name, items) => format!(".{name}([{}])", items.join(", ")),
        }
    }

    /// Whether rustfmt keeps the call on one line.
    fn narrow(&self) -> bool {
        match self {
            Self::Call(_) => true,
            Self::List(_, items) => items.join(", ").chars().count() <= ARRAY_WIDTH,
        }
    }
}

/// Generated code under construction.
pub(crate) struct Code {
    text: String,
    /// The column of the outermost generated line.
    base: usize,
    /// The nesting depth of the next line below that.
    level: usize,
}

/// The columns rustfmt leaves free at the end of a line that holds a method call followed
/// by `?`: it keeps such a chain two short of the line width.
fn margin(callee: &str, tail: &str) -> usize {
    if callee.contains('.') && tail.starts_with('?') {
        2
    } else {
        0
    }
}

impl Code {
    /// An empty buffer whose outermost lines start at column `base`.
    pub(crate) fn new(base: usize) -> Self {
        Self {
            text: String::new(),
            base,
            level: 0,
        }
    }

    /// The column the next line starts at.
    fn column(&self) -> usize {
        self.base + self.level * 4
    }

    /// Whether a line of `width` characters fits at the current depth.
    pub(crate) fn fits(&self, width: usize) -> bool {
        self.column() + width <= MAX_WIDTH
    }

    /// Writes one line at the current depth.
    pub(crate) fn line(&mut self, text: &str) {
        for _ in 0..self.column() {
            self.text.push(' ');
        }
        self.text.push_str(text);
        self.text.push('\n');
    }

    /// Writes a line that opens a block.
    pub(crate) fn open(&mut self, text: &str) {
        self.line(text);
        self.level += 1;
    }

    /// Writes a line that closes a block.
    pub(crate) fn close(&mut self, text: &str) {
        self.level -= 1;
        self.line(text);
    }

    /// Writes a line that closes one block and opens the next, such as `} else {`.
    pub(crate) fn reopen(&mut self, text: &str) {
        self.level -= 1;
        self.line(text);
        self.level += 1;
    }

    /// Writes an empty line.
    pub(crate) fn blank(&mut self) {
        self.text.push('\n');
    }

    /// Indents the lines that follow one step further; `close` undoes it.
    pub(crate) fn enter(&mut self) {
        self.level += 1;
    }

    /// Writes every line of `block`, which is laid out for column 0, at the current depth.
    pub(crate) fn block(&mut self, block: &str) {
        for line in block.lines() {
            if line.is_empty() {
                self.text.push('\n');
            } else {
                self.line(line);
            }
        }
    }

    /// Writes `prefix callee(args) suffix`. When that does not fit, the call goes on the next
    /// line if the prefix is an assignment; otherwise its arguments go on a line of their own,
    /// or one to a line when they are wider than rustfmt keeps together.
    pub(crate) fn call(&mut self, prefix: &str, callee: &str, args: &[String], suffix: &str) {
        let joined = args.join(", ");
        let one = format!("{prefix}{callee}({joined}){suffix}");
        let margin = margin(callee, suffix);
        if joined.len() <= CALL_WIDTH && self.fits(one.len() + margin) {
            self.line(&one);
            return;
        }
        let rest = one.len() - prefix.len() + margin;
        if joined.len() <= CALL_WIDTH
            && prefix.ends_with(" = ")
            && self.column() + 4 + rest <= MAX_WIDTH
        {
            self.open(prefix.trim_end());
            self.close_with(&one[prefix.len()..]);
            return;
        }
        self.open(&format!("{prefix}{callee}("));
        self.items(args);
        self.close(&format!("){suffix}"));
    }

    /// Writes the items of a list that does not fit on the line that opens it: several to a
    /// line when every one is short and simple, as rustfmt packs them, and else one to a line.
    fn items(&mut self, items: &[String]) {
        let simple =
            |item: &String| item.len() <= SHORT_ITEM && !item.contains('(') && !item.contains("::");
        if !items.iter().all(simple) {
            for item in items {
                self.line(&format!("{item},"));
            }
            return;
        }
        let mut row = String::new();
        for item in items {
            if !row.is_empty() && !self.fits(row.len() + 1 + item.len() + 1) {
                self.line(&row);
                row.clear();
            }
            if !row.is_empty() {
                row.push(' ');
            }
            row.push_str(item);
            row.push(',');
        }
        self.line(&row);
    }

    /// Writes the match arm `pattern => callee(args)tail,` in the form rustfmt gives it;
    /// `tail` is empty or `?`.
    pub(crate) fn arm_call(&mut self, pattern: &str, callee: &str, args: &[String], tail: &str) {
        let joined = args.join(", ");
        let body = format!("{callee}({joined}){tail}");
        let margin = margin(callee, tail);
        if joined.len() <= CALL_WIDTH {
            if self.fits(pattern.len() + 4 + body.len() + 1 + margin) {
                self.line(&format!("{pattern} => {body},"));
                return;
            }
            if self.column() + 4 + body.len() + margin <= MAX_WIDTH {
                self.open(&format!("{pattern} => {{"));
                self.line(&body);
                self.close("}");
                return;
            }
        }
        self.call(&format!("{pattern} => "), callee, args, &format!("{tail},"));
    }

    /// Writes `prefix receiver.call.call suffix`, a method chain; each of `calls` starts with
    /// its dot. The calls go one to a line when the chain is wider than rustfmt keeps on one,
    /// and the whole chain goes under the prefix when the receiver does not fit beside it.
    pub(crate) fn chain(&mut self, prefix: &str, receiver: &str, calls: &[&str], suffix: &str) {
        let chain = format!("{receiver}{}", calls.concat());
        let narrow = calls.len() < 2 || chain.len() <= CHAIN_WIDTH;
        let margin = if chain.ends_with('?') {
            margin(".", "?")
        } else {
            margin(".", suffix)
        };
        if narrow && self.fits(prefix.len() + chain.len() + suffix.len() + margin) {
            self.line(&format!("{prefix}{chain}{suffix}"));
            return;
        }
        if !self.fits(prefix.len() + receiver.len()) && !prefix.is_empty() {
            self.open(prefix.trim_end());
            self.chain("", receiver, calls, suffix);
            self.level -= 1;
            return;
        }
        self.open(&format!("{prefix}{receiver}"));
        let (last, rest) = calls.split_last().unwrap_or((&"", &[]));
        for call in rest {
            self.line(call);
        }
        self.close_with(&format!("{last}{suffix}"));
    }

    /// Writes `prefix receiver.link.link suffix`, a method chain whose calls may take an array.
    /// The chain goes on one line when rustfmt keeps it there, and else one call to a line.
    /// Nothing is written, and the answer is the text that is too wide, when a line of the
    /// chain would not fit.
    pub(crate) fn links(
        &mut self,
        prefix: &str,
        receiver: &str,
        links: &[Link],
        suffix: &str,
    ) -> Result<(), String> {
        let inline: Vec<String> = links.iter().map(Link::inline).collect();
        let one = format!("{receiver}{}", inline.concat());
        let width = one.chars().count();
        let narrow = links.iter().all(Link::narrow);
        if narrow && (links.len() < 2 || width <= CHAIN_WIDTH) {
            if self.fits(prefix.len() + width + suffix.len()) {
                self.line(&format!("{prefix}{one}{suffix}"));
                return Ok(());
            }
            if prefix.ends_with(" = ") && self.column() + 4 + width + suffix.len() <= MAX_WIDTH {
                self.open(prefix.trim_end());
                self.close_with(&format!("{one}{suffix}"));
                return Ok(());
            }
        }
        if links.len() < 2 {
            return Err(one);
        }
        let room = MAX_WIDTH.saturating_sub(self.column() + 4);
        let last = links.len() - 1;
        for (index, link) in links.iter().enumerate() {
            let end = if index == last { suffix.len() } else { 0 };
            if let Link::Call(text) = link
                && text.chars().count() + end > room
            {
                return Err(text.clone());
            }
        }
        self.open(&format!("{prefix}{receiver}"));
        for (index, link) in links.iter().enumerate() {
            let end = if index == last { suffix } else { "" };
            match link {
                Link::Call(text) => self.line(&format!("{text}{end}")),
                Link::List(name, items) => {
                    self.array(&format!(".{name}(["), items, &format!("]){end}"));
                }
            }
        }
        self.level -= 1;
        Ok(())
    }

    /// Writes the last line of an indented run and steps back out.
    fn close_with(&mut self, text: &str) {
        self.line(text);
        self.level -= 1;
    }

    /// Writes `prefix path { fields } suffix`, a struct literal or pattern, the fields one to
    /// a line when they are wider than rustfmt keeps on one.
    pub(crate) fn braced(&mut self, prefix: &str, path: &str, fields: &[String], suffix: &str) {
        let joined = fields.join(", ");
        if fields.is_empty() {
            self.line(&format!("{prefix}{path} {{}}{suffix}"));
        } else if joined.len() <= STRUCT_WIDTH
            && self.fits(prefix.len() + path.len() + joined.len() + suffix.len() + 5)
        {
            self.line(&format!("{prefix}{path} {{ {joined} }}{suffix}"));
        } else {
            self.open(&format!("{prefix}{path} {{"));
            for field in fields {
                self.line(&format!("{field},"));
            }
            self.close(&format!("}}{suffix}"));
        }
    }

    /// Writes `let path { fields } = value`, a let with a struct pattern, the fields one to a
    /// line when they are wider than rustfmt keeps on one. With `refutable` set the let goes
    /// on to `else {`, and the block that follows is closed with `};`; else it ends there.
    pub(crate) fn destructure(
        &mut self,
        path: &str,
        fields: &[String],
        value: &str,
        refutable: bool,
    ) {
        let joined = fields.join(", ");
        let end = if refutable { " else {" } else { ";" };
        let one = format!("let {path} {{ {joined} }} = {value}{end}");
        if joined.len() <= STRUCT_WIDTH && self.fits(one.len()) {
            self.line(&one);
        } else {
            self.open(&format!("let {path} {{"));
            for field in fields {
                self.line(&format!("{field},"));
            }
            if refutable {
                self.close(&format!("}} = {value}"));
                self.line("else {");
            } else {
                self.close(&format!("}} = {value};"));
            }
        }
        if refutable {
            self.level += 1;
        }
    }

    /// Writes `const name: ty = value;`, the value on its own line when only that fits.
    pub(crate) fn constant(&mut self, name: &str, ty: &str, value: &str) {
        let head = format!("const {name}: {ty} =");
        if !self.fits(head.len() + 1 + value.len() + 1)
            && self.column() + 4 + value.len() < MAX_WIDTH
        {
            self.open(&head);
            self.line(&format!("{value};"));
            self.level -= 1;
        } else {
            self.line(&format!("{head} {value};"));
        }
    }

    /// Writes `const name: &[&str] = &[items];`; the items are string literals.
    pub(crate) fn str_array(&mut self, name: &str, items: &[String]) {
        self.array(&format!("const {name}: &[&str] = &["), items, "];");
    }

    /// Writes `head items tail`, a bracketed list whose opening bracket ends `head` and whose
    /// closing bracket starts `tail`: on one line if rustfmt keeps it there, and otherwise
    /// with the items on lines of their own.
    pub(crate) fn array(&mut self, head: &str, items: &[String], tail: &str) {
        let joined = items.join(", ");
        if joined.len() <= ARRAY_WIDTH && self.fits(head.len() + joined.len() + tail.len()) {
            self.line(&format!("{head}{joined}{tail}"));
            return;
        }
        self.open(head);
        self.items(items);
        self.close(tail);
    }

    /// Writes `const name: &str = "value";`. A text that fits on no line is cut into several,
    /// each ending in the backslash that makes the literal go on after the next line's
    /// indentation, so that rustfmt has nothing to move.
    pub(crate) fn text_constant(&mut self, name: &str, value: &str) {
        let head = format!("const {name}: &str = ");
        let literal = quote(value);
        if self.fits(head.len() + literal.chars().count() + 1) {
            self.line(&format!("{head}{literal};"));
            return;
        }
        if self.column() + 4 + literal.chars().count() < MAX_WIDTH {
            self.open(head.trim_end());
            self.close_with(&format!("{literal};"));
            return;
        }
        let room = MAX_WIDTH.saturating_sub(self.column());
        let first = room.saturating_sub(head.len() + 2);
        let lines = wrap(
            &literal[1..literal.len() - 1],
            first,
            room.saturating_sub(7),
        );
        let last = lines.len() - 1;
        for (index, line) in lines.iter().enumerate() {
            let end = if index == last { "\";" } else { "\\" };
            if index == 0 {
                self.open(&format!("{head}\"{line}{end}"));
            } else {
                self.line(&format!("{line}{end}"));
            }
        }
        self.level -= 1;
    }

    /// An empty buffer for code that goes where the next line of this one would.
    pub(crate) fn nested(&self) -> Self {
        Self {
            text: String::new(),
            base: self.base,
            level: self.level,
        }
    }

    /// Adds the code of `other`, which was made by `nested` at this depth.
    pub(crate) fn append(&mut self, other: &Self) {
        self.text.push_str(&other.text);
    }

    /// The number of lines written so far that are not empty.
    pub(crate) fn lines(&self) -> usize {
        self.text.lines().filter(|line| !line.is_empty()).count()
    }

    /// Whether the code written so far holds `text`.
    pub(crate) fn contains(&self, text: &str) -> bool {
        self.text.contains(text)
    }

    /// Writes a function's signature and opens its body: `head(params) -> ret`, then the one
    /// bound of its where clause if it has one. An empty `ret` is a function that returns
    /// nothing.
    pub(crate) fn function(&mut self, head: &str, params: &[&str], ret: &str, bound: Option<&str>) {
        let brace = if bound.is_some() { "" } else { " {" };
        let arrow = if ret.is_empty() { "" } else { " -> " };
        let one = format!("{head}({}){arrow}{ret}{brace}", params.join(", "));
        if self.fits(one.len()) {
            self.line(&one);
        } else {
            self.open(&format!("{head}("));
            for param in params {
                self.line(&format!("{param},"));
            }
            self.close(&format!("){arrow}{ret}{brace}"));
        }
        if let Some(bound) = bound {
            self.line("where");
            self.level += 1;
            self.line(&format!("{bound},"));
            self.level -= 1;
            self.line("{");
        }
        self.level += 1;
    }

    /// Writes the head of an impl or of a struct and opens its body: `head`, then its where
    /// clause if `predicates` is not empty.
    pub(crate) fn header(&mut self, head: &str, predicates: &[String]) {
        if predicates.is_empty() {
            self.open(&format!("{head} {{"));
            return;
        }
        self.line(head);
        self.line("where");
        self.level += 1;
        for predicate in predicates {
            self.line(&format!("{predicate},"));
        }
        self.level -= 1;
        self.open("{");
    }

    /// The code written so far.
    pub(crate) fn finish(self) -> String {
        self.text
    }
}

/// Cuts `escaped`, the inside of a string literal, into lines of at most `first` and then
/// `rest` characters where it can. A line ends after a line break of the text or after a
/// space, and no line starts with a space: the backslash that will end the line before it
/// makes the literal skip the white space that follows.
fn wrap(escaped: &str, first: usize, rest: usize) -> Vec<String> {
    let mut units: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < escaped.len() {
        let width = if escaped[at..].starts_with('\\') {
            2
        } else {
            escaped[at..].chars().next().map_or(1, char::len_utf8)
        };
        units.push(&escaped[at..at + width]);
        at += width;
    }
    let can_break = |index: usize| {
        units[index] != " "
            && (units[index - 1] == " " || units[index - 1] == "\\n" || units[index] == "\\n")
    };
    let must_break = |index: usize| {
        (units[index - 1] == "\\n" && units[index] != " ")
            || (units[index] == "\\n" && units.get(index + 1) == Some(&" "))
    };
    let mut lines = Vec::new();
    let mut start = 0;
    let mut width = first;
    while start < units.len() {
        let mut fitting = None;
        let mut end = units.len();
        for index in start + 1..units.len() {
            let fits = index - start <= width;
            if !fits && fitting.is_some() {
                break;
            }
            if must_break(index) || (can_break(index) && !fits) {
                fitting = Some(index);
                break;
            }
            if can_break(index) {
                fitting = Some(index);
            }
        }
        let cut = fitting.is_some_and(|index| must_break(index) || units.len() - start > width);
        if cut {
            end = fitting.unwrap_or(end);
        }
        lines.push(units[start..end].concat());
        start = end;
        width = rest;
    }
    lines
}

/// `value` as a Rust string literal.
pub(crate) fn quote(value: &str) -> String {
    let mut literal = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '\r' => literal.push_str("\\r"),
            '\t' => literal.push_str("\\t"),
            '\0' => literal.push_str("\\0"),
            _ => literal.push(ch),
        }
    }
    literal.push('"');
    literal
}

#[cfg(test)]
mod tests {
    use super::{Code, quote};

    #[test]
    fn calls_break_at_the_argument_width() {
        let mut code = Code::new(4);
        let short = [
            "\"aaaaaaaaaaaaaaaaaaaaaaaaa\"".to_owned(),
            "&self.aaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        ];
        code.call("", "state.serialize_field", &short, "?;");
        let long = [
            "\"aaaaaaaaaaaaaaaaaaaaaaaaaa\"".to_owned(),
            "&self.aaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        ];
        code.call("", "state.serialize_field", &long, "?;");
        let expected = "    state.serialize_field(\"aaaaaaaaaaaaaaaaaaaaaaaaa\", &self.aaaaaaaaaaaaaaaaaaaaaaaaa)?;\n    \
            state.serialize_field(\n        \"aaaaaaaaaaaaaaaaaaaaaaaaaa\",\n        &self.aaaaaaaaaaaaaaaaaaaaaaaaaa,\n    )?;\n";
        assert_eq!(code.finish(), expected);
    }

    #[test]
    fn struct_literals_break_at_their_width() {
        let mut code = Code::new(0);
        code.braced("Ok(", "Name", &["abcdefghij: field0".to_owned()], ")");
        code.braced("Ok(", "Name", &["abcdefghijk: field0".to_owned()], ")");
        code.braced("", "Name::C", &[], " => 1,");
        let expected = "Ok(Name { abcdefghij: field0 })\nOk(Name {\n    abcdefghijk: field0,\n})\nName::C {} => 1,\n";
        assert_eq!(code.finish(), expected);
    }

    #[test]
    fn arrays_pack_short_items() {
        let mut code = Code::new(0);
        let items: Vec<String> = (0..12).map(|n| format!("\"item{n:04}\"")).collect();
        code.str_array("FIELDS", &items);
        code.str_array("ONE", &items[..1]);
        let mut wide = items.clone();
        wide[1] = "\"a longer item\"".to_owned();
        code.str_array("WIDE", &wide[..6]);
        let text = code.finish();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "const FIELDS: &[&str] = &[");
        assert!(lines[1].starts_with("    \"item0000\", \"item0001\","));
        assert!(lines[1].len() <= 100 && lines[1].len() > 88);
        assert_eq!(lines[3], "];");
        assert_eq!(lines[4], "const ONE: &[&str] = &[\"item0000\"];");
        assert_eq!(lines[6], "    \"item0000\",");
        assert_eq!(lines[7], "    \"a longer item\",");
    }

    #[test]
    fn arms_take_the_shortest_form_that_fits() {
        let mut code = Code::new(8);
        let args = |variant: &str| {
            vec![
                "\"NameNameNameName\"".to_owned(),
                "0".to_owned(),
                variant.to_owned(),
            ]
        };
        code.arm_call(
            "Name::A",
            "serializer.serialize_unit_variant",
            &args("\"a\""),
            "",
        );
        code.arm_call(
            "Name::A",
            "serializer.serialize_unit_variant",
            &args("\"variant_variant_variant_\""),
            "",
        );
        code.arm_call(
            "Name::A",
            "serializer.serialize_unit_variant",
            &args("\"variant_variant_variant_varian\""),
            "",
        );
        let text = code.finish();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0].trim_end(),
            "        Name::A => serializer.serialize_unit_variant(\"NameNameNameName\", 0, \"a\"),"
        );
        assert_eq!(lines[1], "        Name::A => {");
        assert_eq!(lines[3], "        }");
        assert_eq!(
            lines[4],
            "        Name::A => serializer.serialize_unit_variant("
        );
        assert_eq!(lines[8], "        ),");
    }

    #[test]
    fn literals_escape_what_they_must() {
        assert_eq!(quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
    }

    #[test]
    fn a_text_constant_takes_the_lines_it_needs() {
        let mut code = Code::new(4);
        code.text_constant("DOC", "Short.");
        let middling = "m".repeat(80);
        code.text_constant("DOC_MIDDLING", &middling);
        let long = format!(
            "{}end\n\nNext \"paragraph\".\n    indented\nlast",
            "word ".repeat(22)
        );
        code.text_constant("DOC_LONG", &long);
        let expected = format!(
            "    const DOC: &str = \"Short.\";\n    const DOC_MIDDLING: &str =\n        \"{middling}\";\n    \
             const DOC_LONG: &str = \"{}\\\n        {}end\\n\\\n        \\n\\\n        Next \\\"paragraph\\\".\\\n        \
             \\n    indented\\n\\\n        last\";\n",
            "word ".repeat(14),
            "word ".repeat(8),
        );
        assert_eq!(code.finish(), expected);
    }
}
