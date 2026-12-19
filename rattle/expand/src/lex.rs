//! A lexer for Rust source text that keeps byte offsets.
//!
//! The expander edits a file by byte spans, so every token records where it starts and ends.
//! White space and plain comments produce no token; doc comments do, because they are
//! attributes of the item that follows them.

use crate::error::Error;

/// What a token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// An identifier or a keyword; a raw identifier includes its `r#` prefix.
    Ident,
    /// A lifetime or a loop label, with its apostrophe.
    Lifetime,
    /// A string, raw string, byte string or C string literal.
    Str,
    /// A character or byte literal.
    Char,
    /// A number literal with its suffix.
    Number,
    /// One punctuation character; a multi-character operator is a run of these.
    Punct,
    /// An outer doc comment, `///` or `/** */`.
    OuterDoc,
    /// An inner doc comment, `//!` or `/*! */`.
    InnerDoc,
}

/// One token: its kind and the bytes it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token {
    /// What the token is.
    pub(crate) kind: Kind,
    /// The offset of its first byte.
    pub(crate) start: usize,
    /// The offset after its last byte.
    pub(crate) end: usize,
}

/// Splits `src` into tokens.
pub(crate) fn lex(src: &str) -> Result<Vec<Token>, Error> {
    let mut lexer = Lexer {
        src,
        bytes: src.as_bytes(),
        pos: 0,
        tokens: Vec::new(),
    };
    lexer.run()?;
    Ok(lexer.tokens)
}

/// The lexer's position in the source.
struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tokens: Vec<Token>,
}

impl Lexer<'_> {
    /// The byte `ahead` places after the current one, or 0 past the end.
    fn peek(&self, ahead: usize) -> u8 {
        self.bytes.get(self.pos + ahead).copied().unwrap_or(0)
    }

    /// The character at byte offset `at`, if any.
    fn char_at(&self, at: usize) -> Option<char> {
        self.src.get(at..).and_then(|rest| rest.chars().next())
    }

    /// Records a token from `start` to the current position.
    fn push(&mut self, kind: Kind, start: usize) {
        self.tokens.push(Token {
            kind,
            start,
            end: self.pos,
        });
    }

    /// An error at byte offset `at`.
    fn error(&self, at: usize, what: &str) -> Error {
        Error::at(self.src, at, what)
    }

    /// Lexes the whole source.
    fn run(&mut self) -> Result<(), Error> {
        if self.src.starts_with("#!") && !self.src.starts_with("#![") {
            self.skip_line();
        }
        while self.pos < self.bytes.len() {
            let start = self.pos;
            let byte = self.peek(0);
            match byte {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                b'/' if self.peek(1) == b'/' => self.line_comment(),
                b'/' if self.peek(1) == b'*' => self.block_comment()?,
                b'"' => {
                    self.string()?;
                    self.push(Kind::Str, start);
                }
                b'\'' => self.quote()?,
                b'0'..=b'9' => {
                    self.number();
                    self.push(Kind::Number, start);
                }
                _ if is_ident_start(self.char_at(start)) => self.word()?,
                _ if byte.is_ascii() => {
                    self.pos += 1;
                    self.push(Kind::Punct, start);
                }
                _ => {
                    let len = self.char_at(start).map_or(1, char::len_utf8);
                    if self.char_at(start).is_some_and(char::is_whitespace) {
                        self.pos += len;
                    } else {
                        return Err(self.error(start, "unexpected character"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Moves past the rest of the line.
    fn skip_line(&mut self) {
        while self.pos < self.bytes.len() && self.peek(0) != b'\n' {
            self.pos += 1;
        }
    }

    /// A `//` comment; `///` and `//!` are doc comments, `////` is not.
    fn line_comment(&mut self) {
        let start = self.pos;
        let kind = match (self.peek(2), self.peek(3)) {
            (b'/', next) if next != b'/' => Some(Kind::OuterDoc),
            (b'!', _) => Some(Kind::InnerDoc),
            _ => None,
        };
        self.skip_line();
        if let Some(kind) = kind {
            self.push(kind, start);
        }
    }

    /// A `/* */` comment, which nests; `/** */` and `/*! */` are doc comments.
    fn block_comment(&mut self) -> Result<(), Error> {
        let start = self.pos;
        let kind = match (self.peek(2), self.peek(3)) {
            (b'*', next) if next != b'*' && next != b'/' => Some(Kind::OuterDoc),
            (b'!', _) => Some(Kind::InnerDoc),
            _ => None,
        };
        self.pos += 2;
        let mut depth = 1_usize;
        while depth > 0 {
            if self.pos >= self.bytes.len() {
                return Err(self.error(start, "unterminated block comment"));
            }
            if self.peek(0) == b'/' && self.peek(1) == b'*' {
                depth += 1;
                self.pos += 2;
            } else if self.peek(0) == b'*' && self.peek(1) == b'/' {
                depth -= 1;
                self.pos += 2;
            } else {
                self.pos += 1;
            }
        }
        if let Some(kind) = kind {
            self.push(kind, start);
        }
        Ok(())
    }

    /// A quoted string starting at the current `"`; a backslash escapes the next byte.
    fn string(&mut self) -> Result<(), Error> {
        let start = self.pos;
        self.pos += 1;
        loop {
            match self.peek(0) {
                _ if self.pos >= self.bytes.len() => {
                    return Err(self.error(start, "unterminated string literal"));
                }
                b'\\' => self.pos += 2,
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => self.pos += 1,
            }
        }
    }

    /// A raw string starting at the current `#` or `"`, after its `r`.
    fn raw_string(&mut self) -> Result<(), Error> {
        let start = self.pos;
        let mut hashes = 0_usize;
        while self.peek(0) == b'#' {
            hashes += 1;
            self.pos += 1;
        }
        self.pos += 1;
        loop {
            if self.pos >= self.bytes.len() {
                return Err(self.error(start, "unterminated raw string literal"));
            }
            if self.peek(0) == b'"' && (1..=hashes).all(|ahead| self.peek(ahead) == b'#') {
                self.pos += 1 + hashes;
                return Ok(());
            }
            self.pos += 1;
        }
    }

    /// An apostrophe: a character literal or a lifetime.
    fn quote(&mut self) -> Result<(), Error> {
        let start = self.pos;
        let first = self.char_at(start + 1);
        let after = first.map_or(start + 1, |c| start + 1 + c.len_utf8());
        let closes = self.bytes.get(after) == Some(&b'\'');
        if first == Some('\\') || (closes && first != Some('\'')) {
            self.pos += 1;
            loop {
                match self.peek(0) {
                    _ if self.pos >= self.bytes.len() => {
                        return Err(self.error(start, "unterminated character literal"));
                    }
                    b'\\' => self.pos += 2,
                    b'\'' => {
                        self.pos += 1;
                        break;
                    }
                    _ => self.pos += 1,
                }
            }
            self.push(Kind::Char, start);
        } else if is_ident_start(first) {
            self.pos = after;
            self.ident_rest();
            self.push(Kind::Lifetime, start);
        } else {
            return Err(self.error(start, "unexpected apostrophe"));
        }
        Ok(())
    }

    /// Moves past the identifier characters at the current position.
    fn ident_rest(&mut self) {
        while let Some(c) = self.char_at(self.pos) {
            if c == '_' || c.is_alphanumeric() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    /// A number literal: digits, an optional fraction and exponent, and a suffix.
    fn number(&mut self) {
        let radix_prefix = self.peek(0) == b'0' && matches!(self.peek(1), b'x' | b'o' | b'b');
        self.ident_rest();
        if radix_prefix {
            return;
        }
        if self.peek(0) == b'.' && self.peek(1).is_ascii_digit() {
            self.pos += 1;
            self.ident_rest();
        } else if self.peek(0) == b'.'
            && self.peek(1) != b'.'
            && !is_ident_start(self.char_at(self.pos + 1))
        {
            self.pos += 1;
        }
        let exponent = matches!(self.bytes.get(self.pos.wrapping_sub(1)), Some(b'e' | b'E'));
        if exponent && matches!(self.peek(0), b'+' | b'-') && self.peek(1).is_ascii_digit() {
            self.pos += 1;
            self.ident_rest();
        }
    }

    /// An identifier, or a literal with a letter prefix such as `r"…"`, `b'x'` or `r#name`.
    fn word(&mut self) -> Result<(), Error> {
        let start = self.pos;
        self.ident_rest();
        let word = &self.src[start..self.pos];
        let next = self.peek(0);
        match word {
            "r" | "br" | "cr" if next == b'"' || (next == b'#' && self.raw_string_follows()) => {
                self.raw_string()?;
                self.push(Kind::Str, start);
            }
            "r" if next == b'#' && is_ident_start(self.char_at(self.pos + 1)) => {
                self.pos += 1;
                self.ident_rest();
                self.push(Kind::Ident, start);
            }
            "b" | "c" if next == b'"' => {
                self.string()?;
                self.push(Kind::Str, start);
            }
            "b" if next == b'\'' => {
                self.pos += 1;
                loop {
                    match self.peek(0) {
                        _ if self.pos >= self.bytes.len() => {
                            return Err(self.error(start, "unterminated byte literal"));
                        }
                        b'\\' => self.pos += 2,
                        b'\'' => {
                            self.pos += 1;
                            break;
                        }
                        _ => self.pos += 1,
                    }
                }
                self.push(Kind::Char, start);
            }
            _ => self.push(Kind::Ident, start),
        }
        Ok(())
    }

    /// Whether the `#` run at the current position ends in a `"`.
    fn raw_string_follows(&self) -> bool {
        let mut ahead = 0;
        while self.peek(ahead) == b'#' {
            ahead += 1;
        }
        self.peek(ahead) == b'"'
    }
}

/// Whether `c` can start an identifier.
fn is_ident_start(c: Option<char>) -> bool {
    c.is_some_and(|c| c == '_' || c.is_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::{Kind, lex};

    /// The tokens of `src` as (kind, text) pairs.
    fn kinds(src: &str) -> Vec<(Kind, &str)> {
        lex(src)
            .expect("lexes")
            .iter()
            .map(|t| (t.kind, &src[t.start..t.end]))
            .collect()
    }

    #[test]
    fn comments_nest_and_docs_are_tokens() {
        let src =
            "/* a /* b */ c */ x // y\n/// doc\n//! inner\n//// not doc\n/** d */ /*! i */ /**/ z";
        assert_eq!(
            kinds(src),
            vec![
                (Kind::Ident, "x"),
                (Kind::OuterDoc, "/// doc"),
                (Kind::InnerDoc, "//! inner"),
                (Kind::OuterDoc, "/** d */"),
                (Kind::InnerDoc, "/*! i */"),
                (Kind::Ident, "z"),
            ]
        );
    }

    #[test]
    fn strings_hide_their_content() {
        let src = r###"a "x \" #[derive(Serialize)]" r#"raw " "# br##"b"# "## b"q" c"z" r"p" e"###;
        let got = kinds(src);
        assert_eq!(got.len(), 8);
        assert_eq!(got[0], (Kind::Ident, "a"));
        assert!(got[1..7].iter().all(|(kind, _)| *kind == Kind::Str));
        assert_eq!(got[7], (Kind::Ident, "e"));
    }

    #[test]
    fn lifetimes_and_chars_are_told_apart() {
        let src = r"'a 'static 'x' '\n' '\'' '\u{1F600}' b'z' b'\\' &'a str 'é' '_ ";
        let got = kinds(src);
        let expect = [
            Kind::Lifetime,
            Kind::Lifetime,
            Kind::Char,
            Kind::Char,
            Kind::Char,
            Kind::Char,
            Kind::Char,
            Kind::Char,
            Kind::Punct,
            Kind::Lifetime,
            Kind::Ident,
            Kind::Char,
            Kind::Lifetime,
        ];
        assert_eq!(
            got.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            expect
        );
    }

    #[test]
    fn numbers_keep_ranges_and_methods_apart() {
        assert_eq!(
            kinds("1..2 1.5e-3f32 0x1f_u8 1.max(2) 3. 1e10 0b1"),
            vec![
                (Kind::Number, "1"),
                (Kind::Punct, "."),
                (Kind::Punct, "."),
                (Kind::Number, "2"),
                (Kind::Number, "1.5e-3f32"),
                (Kind::Number, "0x1f_u8"),
                (Kind::Number, "1"),
                (Kind::Punct, "."),
                (Kind::Ident, "max"),
                (Kind::Punct, "("),
                (Kind::Number, "2"),
                (Kind::Punct, ")"),
                (Kind::Number, "3."),
                (Kind::Number, "1e10"),
                (Kind::Number, "0b1"),
            ]
        );
    }

    #[test]
    fn raw_identifiers_and_offsets() {
        let src = "r#type: r#struct";
        let tokens = lex(src).expect("lexes");
        assert_eq!(tokens.len(), 3);
        assert_eq!(&src[tokens[0].start..tokens[0].end], "r#type");
        assert_eq!(&src[tokens[2].start..tokens[2].end], "r#struct");
    }

    #[test]
    fn unterminated_input_is_an_error() {
        assert!(lex("/* open").is_err());
        assert!(lex("\"open").is_err());
        assert!(lex("r#\"open\"").is_err());
    }

    #[test]
    fn shebang_is_skipped_but_inner_attribute_is_not() {
        assert_eq!(kinds("#!/usr/bin/env x\nfn").len(), 1);
        assert_eq!(kinds("#![x]").len(), 5);
    }
}
