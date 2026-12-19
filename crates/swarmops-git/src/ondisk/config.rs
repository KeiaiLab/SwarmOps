//! A reader of git's configuration file format.
//!
//! Only what is needed to inspect a repository's own `config` file is here: parsing the text into
//! sections, and looking values up as strings or booleans. Includes are not followed and no other
//! file is consulted. All input is treated as untrusted: parsing never panics and its work is
//! linear in the size of the text.

use std::fmt;

/// The largest input, in bytes, that is accepted.
const MAX_INPUT_LEN: u64 = 0xffff_ffff;

/// The parsed content of one or more git configuration files.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Config {
    /// All sections in the order in which they were written.
    sections: Vec<Section>,
}

/// One section with everything set in it.
#[derive(Clone, Debug)]
struct Section {
    /// The section name as written, for example `remote`.
    name: Vec<u8>,
    /// The subsection name with its escapes resolved, if the header had one.
    subsection: Option<Vec<u8>>,
    /// The values of the section in the order in which they were written.
    entries: Vec<Entry>,
}

/// One value of a section.
#[derive(Clone, Debug)]
struct Entry {
    /// The value name as written.
    name: String,
    /// The value with quotes and escapes resolved, or `None` if no `=` followed the name.
    value: Option<Vec<u8>>,
}

/// The reason why a configuration could not be parsed or a value could not be interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConfigError {
    /// What went wrong.
    message: String,
    /// The one-based line at which parsing stopped, for parse errors.
    line: Option<usize>,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{} on line {line}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Parses the content of a git configuration file.
    ///
    /// Values written before the first section header are checked but belong to no section and
    /// thus can never be looked up.
    pub fn parse(text: &[u8]) -> Result<Config, ConfigError> {
        let too_large = u64::try_from(text.len()).map_or(true, |len| len > MAX_INPUT_LEN);
        if too_large {
            return Err(ConfigError {
                message: String::from("configuration is too large"),
                line: None,
            });
        }
        let mut parser = Parser {
            text,
            pos: bom_len(text),
            node: "section header",
        };
        let mut sections = Vec::new();
        if let Err(Stop) = parser.file(&mut sections) {
            let consumed = text.get(..parser.pos).unwrap_or(text);
            return Err(ConfigError {
                message: format!("unexpected text while reading a {}", parser.node),
                line: Some(consumed.split(|byte| *byte == b'\n').count()),
            });
        }
        Ok(Config { sections })
    }

    /// Adds the sections of `later` behind the sections of this configuration, so that the
    /// values of `later` win where both set the same one.
    pub fn merge(&mut self, later: Config) {
        self.sections.extend(later.sections);
    }

    /// Returns the value of `key` in the given section, with invalid UTF-8 replaced.
    ///
    /// Section and key names are compared without regard to ASCII case, the subsection name
    /// exactly. Without a `subsection` only sections that have none are searched. Among the
    /// matching sections the last one wins whose last mention of `key` has a `=`; a section
    /// whose last mention of the key has none is skipped.
    pub fn string(&self, section: &str, subsection: Option<&str>, key: &str) -> Option<String> {
        self.matching(section, subsection)
            .rev()
            .find_map(|candidate| candidate.last_entry(key)?.value.as_deref())
            .map(lossy)
    }

    /// Returns the value of `key` in the given section as a boolean.
    ///
    /// Sections are matched as [`Config::string`] does it, but here the last mention of the key
    /// decides even if it has no `=`, in which case it is true. True is also `yes`, `on`,
    /// `true` and any integer but zero; false is `no`, `off`, `false`, zero and the empty
    /// value. Anything else is an error.
    pub fn boolean(
        &self,
        section: &str,
        subsection: Option<&str>,
        key: &str,
    ) -> Result<Option<bool>, ConfigError> {
        let entry = self
            .matching(section, subsection)
            .rev()
            .find_map(|candidate| candidate.last_entry(key));
        let Some(entry) = entry else {
            return Ok(None);
        };
        let Some(value) = &entry.value else {
            return Ok(Some(true));
        };
        match parse_boolean(value) {
            Some(flag) => Ok(Some(flag)),
            None => Err(ConfigError {
                message: format!("the value of {section}.{key} is not a boolean"),
                line: None,
            }),
        }
    }

    /// Returns the subsection name of every section called `section` that has one, in the order
    /// in which they were written and with repetitions kept. Invalid UTF-8 is replaced.
    pub fn subsections(&self, section: &str) -> Vec<String> {
        self.named(section)
            .filter_map(|candidate| candidate.subsection.as_deref())
            .map(lossy)
            .collect()
    }

    /// Returns the value names, as written, of every section called `section`, with or without a
    /// subsection, in the order in which they were written.
    pub fn keys(&self, section: &str) -> Vec<String> {
        self.named(section)
            .flat_map(|candidate| candidate.entries.iter())
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// Iterates over the sections called `section`, whatever their subsection.
    fn named<'a>(&'a self, section: &'a str) -> impl DoubleEndedIterator<Item = &'a Section> {
        self.sections
            .iter()
            .filter(move |candidate| candidate.name.eq_ignore_ascii_case(section.as_bytes()))
    }

    /// Iterates over the sections called `section` that have exactly the given subsection.
    fn matching<'a>(
        &'a self,
        section: &'a str,
        subsection: Option<&'a str>,
    ) -> impl DoubleEndedIterator<Item = &'a Section> {
        let wanted = subsection.map(str::as_bytes);
        self.named(section)
            .filter(move |candidate| candidate.subsection.as_deref() == wanted)
    }
}

impl Section {
    /// Returns the last value in this section whose name is `key`, ignoring ASCII case.
    fn last_entry(&self, key: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.name.eq_ignore_ascii_case(key))
    }
}

/// Turns bytes into text, replacing invalid UTF-8.
fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Marks that parsing has to stop; the parser's position tells where.
struct Stop;

/// The state of parsing one configuration text.
struct Parser<'a> {
    /// The whole text.
    text: &'a [u8],
    /// The index of the first byte that is not consumed yet.
    pos: usize,
    /// What was being read most recently, for error messages.
    node: &'static str,
}

impl<'a> Parser<'a> {
    /// Returns the byte at `index`, if the text is that long.
    fn at(&self, index: usize) -> Option<u8> {
        self.text.get(index).copied()
    }

    /// Returns the text between two indices, or nothing if they are out of range.
    fn span(&self, from: usize, to: usize) -> &'a [u8] {
        self.text.get(from..to).unwrap_or(&[])
    }

    /// Reads the whole text, adding every section found to `sections`.
    fn file(&mut self, sections: &mut Vec<Section>) -> Result<(), Stop> {
        loop {
            let before = self.pos;
            if !self.comment()
                && !self.blanks()
                && !self.newlines()
                && self.at(self.pos) != Some(b'[')
            {
                self.node = "section header";
                self.entry()?;
            }
            if self.pos == before {
                break;
            }
        }
        self.node = "section header";
        while self.pos < self.text.len() {
            sections.push(self.section()?);
        }
        Ok(())
    }

    /// Reads a section header and everything up to the next header.
    fn section(&mut self) -> Result<Section, Stop> {
        let mut section = self.header()?;
        loop {
            let before = self.pos;
            self.blanks();
            self.newlines();
            if let Some(entry) = self.entry()? {
                section.entries.push(entry);
            }
            self.comment();
            if self.pos == before {
                break;
            }
        }
        Ok(section)
    }

    /// Reads a section header: `[name]`, `[name.subsection]` or `[name "subsection"]`.
    fn header(&mut self) -> Result<Section, Stop> {
        if self.at(self.pos) != Some(b'[') {
            return Err(Stop);
        }
        let name_start = self.pos.saturating_add(1);
        let mut cursor = name_start;
        while self
            .at(cursor)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
        {
            cursor = cursor.saturating_add(1);
        }
        let name = self.span(name_start, cursor);
        if self.at(cursor) == Some(b']') {
            if name.is_empty() {
                return Err(Stop);
            }
            let mut parts = name.splitn(2, |byte| *byte == b'.');
            let section = Section {
                name: parts.next().unwrap_or(&[]).to_vec(),
                subsection: parts.next().map(<[u8]>::to_vec),
                entries: Vec::new(),
            };
            self.pos = cursor.saturating_add(1);
            return Ok(section);
        }
        let separator_start = cursor;
        while matches!(self.at(cursor), Some(b' ' | b'\t')) {
            cursor = cursor.saturating_add(1);
        }
        if cursor == separator_start || self.at(cursor) != Some(b'"') {
            return Err(Stop);
        }
        cursor = cursor.saturating_add(1);
        let mut subsection = Vec::new();
        loop {
            match self.at(cursor) {
                None | Some(b'\n') => return Err(Stop),
                Some(b'"') => break,
                Some(b'\\') => {
                    let escaped = self.at(cursor.saturating_add(1)).ok_or(Stop)?;
                    if escaped == b'\n' {
                        return Err(Stop);
                    }
                    subsection.push(escaped);
                    cursor = cursor.saturating_add(2);
                }
                Some(byte) => {
                    subsection.push(byte);
                    cursor = cursor.saturating_add(1);
                }
            }
        }
        if self.at(cursor.saturating_add(1)) != Some(b']') {
            return Err(Stop);
        }
        self.pos = cursor.saturating_add(2);
        Ok(Section {
            name: name.to_vec(),
            subsection: Some(subsection),
            entries: Vec::new(),
        })
    }

    /// Reads a value name and its value, if a name starts here.
    fn entry(&mut self) -> Result<Option<Entry>, Stop> {
        self.node = "name";
        if !self
            .at(self.pos)
            .is_some_and(|byte| byte.is_ascii_alphabetic())
        {
            return Ok(None);
        }
        let start = self.pos;
        while self
            .at(self.pos)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            self.pos = self.pos.saturating_add(1);
        }
        let name = self
            .span(start, self.pos)
            .iter()
            .map(|byte| char::from(*byte))
            .collect();
        self.blanks();
        self.node = "value";
        if self.at(self.pos) != Some(b'=') {
            return Ok(Some(Entry { name, value: None }));
        }
        self.pos = self.pos.saturating_add(1);
        let raw = self.value()?;
        Ok(Some(Entry {
            name,
            value: Some(normalize(&raw)),
        }))
    }

    /// Reads the value behind a `=`, joining continued lines, and returns it as written, that is
    /// with its quotes and escapes still in place.
    fn value(&mut self) -> Result<Vec<u8>, Stop> {
        let mut raw = Vec::new();
        let mut cursor = self.pos;
        let mut chunk_start = cursor;
        let mut in_quotes = false;
        let mut empty_so_far = true;
        loop {
            if empty_so_far && !in_quotes && cursor == chunk_start {
                let skipped = self.skip_value_space(cursor);
                if skipped != cursor {
                    cursor = skipped;
                    chunk_start = skipped;
                    continue;
                }
            }
            let Some(byte) = self.at(cursor) else {
                break;
            };
            let next = cursor.saturating_add(1);
            match byte {
                b'\n' => break,
                b'\r' if self.at(next) == Some(b'\n') => break,
                b';' | b'#' if !in_quotes => break,
                b'\\' => {
                    let Some(escaped) = self.at(next) else {
                        raw.extend_from_slice(self.span(chunk_start, cursor));
                        self.pos = next;
                        return Ok(raw);
                    };
                    let after_escape = next.saturating_add(1);
                    let continued_at = match escaped {
                        b'\n' => Some(after_escape),
                        b'\r' => {
                            if self.at(after_escape) != Some(b'\n') {
                                return Err(Stop);
                            }
                            Some(after_escape.saturating_add(1))
                        }
                        _ => None,
                    };
                    if let Some(continued_at) = continued_at {
                        raw.extend_from_slice(self.span(chunk_start, cursor));
                        cursor = continued_at;
                        chunk_start = continued_at;
                        continue;
                    }
                    if !matches!(escaped, b'n' | b't' | b'\\' | b'b' | b'"') {
                        return Err(Stop);
                    }
                    empty_so_far = false;
                    cursor = after_escape;
                }
                b'"' => {
                    in_quotes = !in_quotes;
                    cursor = next;
                }
                _ => {
                    if in_quotes || !is_space(byte) {
                        empty_so_far = false;
                    }
                    cursor = next;
                }
            }
        }
        if in_quotes {
            return Err(Stop);
        }
        let chunk = self.span(chunk_start, cursor);
        let kept = chunk
            .iter()
            .rposition(|byte| !is_space(*byte))
            .map_or(0, |index| index.saturating_add(1));
        raw.extend_from_slice(chunk.get(..kept).unwrap_or(chunk));
        self.pos = chunk_start.saturating_add(kept);
        Ok(raw)
    }

    /// Returns the index behind the whitespace that starts at `from`, not going past a line end.
    fn skip_value_space(&self, from: usize) -> usize {
        let mut cursor = from;
        while let Some(byte) = self.at(cursor) {
            let next = cursor.saturating_add(1);
            if byte == b'\n' || (byte == b'\r' && self.at(next) == Some(b'\n')) || !is_space(byte) {
                break;
            }
            cursor = next;
        }
        cursor
    }

    /// Skips a comment up to, but not including, its line end. Tells whether there was one.
    fn comment(&mut self) -> bool {
        if !matches!(self.at(self.pos), Some(b';' | b'#')) {
            return false;
        }
        let start = self.pos.saturating_add(1);
        let rest = self.text.get(start..).unwrap_or(&[]);
        let mut end = rest.len();
        if let Some(newline) = rest.iter().position(|byte| *byte == b'\n') {
            end = newline;
            if newline > 0 && rest.get(newline - 1) == Some(&b'\r') {
                end = newline - 1;
            }
        }
        self.pos = start.saturating_add(end);
        true
    }

    /// Skips spaces and tabs. Tells whether there were any.
    fn blanks(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.at(self.pos), Some(b' ' | b'\t')) {
            self.pos = self.pos.saturating_add(1);
        }
        self.pos != start
    }

    /// Skips line ends, be they LF or CRLF. Tells whether there were any.
    fn newlines(&mut self) -> bool {
        let start = self.pos;
        loop {
            let next = self.pos.saturating_add(1);
            if self.at(self.pos) == Some(b'\n') {
                self.pos = next;
            } else if self.at(self.pos) == Some(b'\r') && self.at(next) == Some(b'\n') {
                self.pos = next.saturating_add(1);
            } else {
                break;
            }
        }
        self.pos != start
    }
}

/// Tells whether git treats `byte` as whitespace in values.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// Tells whether `byte` is a quote or a backslash, which make a value need rewriting.
fn is_special(byte: u8) -> bool {
    byte == b'"' || byte == b'\\'
}

/// Resolves the quotes and escapes of a value as written.
fn normalize(raw: &[u8]) -> Vec<u8> {
    if let [b'"', inner @ .., b'"'] = raw
        && !inner.iter().copied().any(is_special)
    {
        return inner.to_vec();
    }
    if !raw.iter().copied().any(is_special) {
        return raw.to_vec();
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.iter().copied();
    let mut in_quotes = false;
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => match bytes.next() {
                Some(b'n') => out.push(b'\n'),
                Some(b't') => out.push(b'\t'),
                Some(b'b') => out.push(0x08),
                Some(other) => out.push(other),
                None => break,
            },
            b'"' => in_quotes = !in_quotes,
            _ => {
                if in_quotes || !out.is_empty() || !is_space(byte) {
                    out.push(byte);
                }
            }
        }
    }
    out
}

/// Returns the length of the byte order mark that `text` starts with, or zero.
///
/// The marks of UTF-8, UTF-16, UTF-32, UTF-7, UTF-1, UTF-EBCDIC, SCSU, BOCU-1 and GB 18030 are
/// known.
fn bom_len(text: &[u8]) -> usize {
    match text {
        [0xff, 0xfe, 0, 0, ..]
        | [0, 0, 0xfe, 0xff, ..]
        | [0x84, 0x31, 0x95, 0x33, ..]
        | [0xdd, 0x73, 0x66, 0x73, ..]
        | [0x2b, 0x2f, 0x76, 0x38 | 0x39 | 0x2b | 0x2f, ..] => 4,
        [0xef, 0xbb, 0xbf, ..]
        | [0x0e, 0xfe, 0xff, ..]
        | [0xf7, 0x64, 0x4c, ..]
        | [0xfb, 0xee, 0x28, ..] => 3,
        [0xfe, 0xff, ..] | [0xff, 0xfe, ..] => 2,
        _ => 0,
    }
}

/// Reads a boolean as git writes them, numbers included.
fn parse_boolean(value: &[u8]) -> Option<bool> {
    let is = |word: &str| value.eq_ignore_ascii_case(word.as_bytes());
    if is("yes") || is("on") || is("true") {
        Some(true)
    } else if is("no") || is("off") || is("false") || value.is_empty() {
        Some(false)
    } else {
        parse_integer(value).map(|number| number != 0)
    }
}

/// Reads an integer with an optional unit: `k`, `m` or `g` in either case.
fn parse_integer(value: &[u8]) -> Option<i64> {
    if let Some(number) = parse_plain_integer(value) {
        return Some(number);
    }
    let (unit, digits) = value.split_last()?;
    if digits.is_empty() {
        return None;
    }
    let factor: i64 = match unit {
        b'k' | b'K' => 1 << 10,
        b'm' | b'M' => 1 << 20,
        b'g' | b'G' => 1 << 30,
        _ => return None,
    };
    parse_plain_integer(digits)?.checked_mul(factor)
}

/// Reads an integer without a unit: an optional sign, then hexadecimal digits behind `0x`,
/// binary digits behind `0b`, octal digits behind `0`, or decimal digits.
fn parse_plain_integer(value: &[u8]) -> Option<i64> {
    let (negative, unsigned) = match value.split_first() {
        Some((b'+', rest)) => (false, rest),
        Some((b'-', rest)) => (true, rest),
        _ => (false, value),
    };
    let (digits, radix) = match unsigned {
        [b'0', b'x' | b'X', rest @ ..] => (rest, 16),
        [b'0', b'b' | b'B', rest @ ..] => (rest, 2),
        [b'0', _, ..] => (unsigned.get(1..)?, 8),
        _ => (unsigned, 10),
    };
    if digits.is_empty() {
        return None;
    }
    let mut magnitude = 0u64;
    for byte in digits {
        let digit = char::from(*byte).to_digit(radix)?;
        magnitude = magnitude
            .checked_mul(u64::from(radix))?
            .checked_add(u64::from(digit))?;
    }
    if negative {
        0i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    fn parsed(text: &str) -> Config {
        Config::parse(text.as_bytes()).expect("valid configuration")
    }

    fn string(config: &Config, section: &str, subsection: Option<&str>, key: &str) -> String {
        config
            .string(section, subsection, key)
            .unwrap_or_else(|| String::from("<none>"))
    }

    #[test]
    fn plain_repository_config() {
        let config = parsed(
            "[core]\n\trepositoryformatversion = 1\n\tbare = false\n[extensions]\n\tobjectFormat = sha256\n\tworktreeConfig\n[remote \"origin\"]\n\turl = https://example.com/a.git\n\tpromisor = true\n",
        );
        assert_eq!(
            string(&config, "core", None, "repositoryformatversion"),
            "1"
        );
        assert_eq!(string(&config, "CORE", None, "BARE"), "false");
        assert_eq!(config.boolean("core", None, "bare"), Ok(Some(false)));
        assert_eq!(
            string(&config, "extensions", None, "objectformat"),
            "sha256"
        );
        assert_eq!(config.string("extensions", None, "worktreeConfig"), None);
        assert_eq!(
            config.boolean("extensions", None, "worktreeConfig"),
            Ok(Some(true))
        );
        assert_eq!(
            config.boolean("remote", Some("origin"), "promisor"),
            Ok(Some(true))
        );
        assert_eq!(
            config.boolean("remote", Some("Origin"), "promisor"),
            Ok(None)
        );
        assert_eq!(config.boolean("remote", None, "promisor"), Ok(None));
        assert_eq!(config.subsections("remote"), ["origin"]);
        assert_eq!(
            config.keys("extensions"),
            ["objectFormat", "worktreeConfig"]
        );
        assert_eq!(config.keys("absent").len(), 0);
    }

    #[test]
    fn headers() {
        let config = parsed(
            "[a \"s\\\"u\\\\b\"]\nk=1\n[a.Sub]\nk=2\n[A]\nk=3\n[a \"\"]\nk=4\n[a.b \"c\"] k=5\n[ \"x\"]\nk=6\n[a \"s\\tx\"]\n",
        );
        assert_eq!(string(&config, "a", Some("s\"u\\b"), "k"), "1");
        assert_eq!(string(&config, "a", Some("Sub"), "k"), "2");
        assert_eq!(config.string("a", Some("sub"), "k"), None);
        assert_eq!(string(&config, "a", None, "k"), "3");
        assert_eq!(string(&config, "a", Some(""), "k"), "4");
        assert_eq!(string(&config, "a.b", Some("c"), "k"), "5");
        assert_eq!(string(&config, "", Some("x"), "k"), "6");
        assert_eq!(config.subsections("a"), ["s\"u\\b", "Sub", "", "stx"]);
        assert_eq!(config.keys("a"), ["k", "k", "k", "k"]);
        for bad in [
            "[]",
            "[a",
            "[a b]",
            "[a\"b\"]",
            "[a \"b]",
            "[a \"b\" ]",
            "[a \"b\nc\"]",
            "[a \"b\\\nc\"]",
            "[a_b]",
            "[a]]",
        ] {
            assert!(Config::parse(bad.as_bytes()).is_err(), "{bad:?} is refused");
        }
    }

    #[test]
    fn values() {
        let config = parsed(
            "[s]\na = \" x \" y  \t\nb = one \\\n  two # comment\nc = \"a;b#c\" ; comment\nd = a\\tb\\nc\\\\d\\\"e\\bf\ne =\nf\ng = \"\"  x\r\nh = \\\n   late\ni = tail\\",
        );
        assert_eq!(string(&config, "s", None, "a"), " x  y");
        assert_eq!(string(&config, "s", None, "b"), "one   two");
        assert_eq!(string(&config, "s", None, "c"), "a;b#c");
        assert_eq!(string(&config, "s", None, "d"), "a\tb\nc\\d\"e\u{8}f");
        assert_eq!(string(&config, "s", None, "e"), "");
        assert_eq!(config.string("s", None, "f"), None);
        assert_eq!(string(&config, "s", None, "g"), "x");
        assert_eq!(string(&config, "s", None, "h"), "late");
        assert_eq!(string(&config, "s", None, "i"), "tail");
        for bad in [
            "[s]\na = \"open",
            "[s]\na = b\\x",
            "[s]\na = b\\\rc",
            "[s]\n1a = b",
            "[s]\na_b = c",
            "[s]\n= c",
            "[s]\na = b\r",
            "a = \"open",
        ] {
            assert!(Config::parse(bad.as_bytes()).is_err(), "{bad:?} is refused");
        }
    }

    #[test]
    fn last_value_wins() {
        let mut config = parsed("[s]\nk = 1\nk = 2\n[s \"x\"]\nk = 9\n[s]\nk\n");
        assert_eq!(string(&config, "s", None, "k"), "2");
        assert_eq!(config.boolean("s", None, "k"), Ok(Some(true)));
        config.merge(parsed("[S]\nK = 3\n"));
        assert_eq!(string(&config, "s", None, "k"), "3");
        assert_eq!(config.keys("s"), ["k", "k", "k", "k", "K"]);
    }

    #[test]
    fn booleans() {
        let cases = [
            ("yes", Some(true)),
            ("On", Some(true)),
            ("TRUE", Some(true)),
            ("no", Some(false)),
            ("oFF", Some(false)),
            ("false", Some(false)),
            ("\"\"", Some(false)),
            ("0", Some(false)),
            ("-0", Some(false)),
            ("00", Some(false)),
            ("0x0", Some(false)),
            ("0g", Some(false)),
            ("1", Some(true)),
            ("-1", Some(true)),
            ("+7", Some(true)),
            ("0x1F", Some(true)),
            ("0b10", Some(true)),
            ("017", Some(true)),
            ("2k", Some(true)),
            ("-9223372036854775808", Some(true)),
            ("9223372036854775807", Some(true)),
            ("9223372036854775808", None),
            ("8589934592g", None),
            ("08", None),
            ("0x", None),
            ("0b", None),
            ("k", None),
            ("+", None),
            ("--1", None),
            ("1 k", None),
            ("maybe", None),
        ];
        for (text, expected) in cases {
            let config = parsed(&format!("[s]\nk = {text}\n"));
            match (config.boolean("s", None, "k"), expected) {
                (Ok(Some(actual)), Some(expected)) => assert_eq!(actual, expected, "{text:?}"),
                (Err(error), None) => assert!(error.to_string().contains("s.k"), "{error}"),
                (actual, _) => panic!("{text:?} gave {actual:?}"),
            }
        }
    }

    #[test]
    fn front_matter_and_marks() {
        let config = parsed("\u{feff}; note\nloose = 1\n# more\n[s]\nk = v");
        assert_eq!(config.string("", None, "loose"), None);
        assert_eq!(string(&config, "s", None, "k"), "v");
        assert!(Config::parse(b"").is_ok());
        assert!(Config::parse(b"\xff\xfe[s]\nk=\xff\n").is_ok());
        assert!(Config::parse(b"\xff[s]").is_err());
        let config = Config::parse(b"[s \"\xff\"]\nk=\xff\n").expect("valid");
        assert_eq!(config.subsections("s"), ["\u{fffd}"]);
        assert_eq!(string(&config, "s", Some("\u{fffd}"), "k"), "<none>");
    }

    #[test]
    fn errors_name_the_line() {
        let error = Config::parse(b"[s]\nk = v\n\n[broken\n").expect_err("invalid");
        assert_eq!(error.line, Some(4));
        assert_eq!(
            error.to_string(),
            "unexpected text while reading a name on line 4"
        );
        let error = Config::parse(b"[s]\nk = \"v\n").expect_err("invalid");
        assert_eq!(error.line, Some(2));
        assert!(std::error::Error::source(&error).is_none());
    }
}
