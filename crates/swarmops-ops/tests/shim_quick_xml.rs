//! The quick-xml shim of the Rattle build (`rattle/shims/quick-xml`) against the `quick-xml` crate
//! it stands in for there: over the same document both readers give the same events at the same
//! positions, the same attributes and values, and refuse the same markup at the same byte with
//! the same words. The documents are JUnit reports as the tools write them, documents drawn at
//! random that are well-formed, ones that are not, the same after damage, and markup in no order.

#[path = "../../../rattle/shims/quick-xml/src/lib.rs"]
mod mine;

/// What the reader of the crate `$krate` gives over a document, a line for each event: the
/// event with every reading of it this shim has, then where the reader stands and where it last
/// refused.
macro_rules! trace {
    ($krate:ident, $xml:expr) => {{
        use $krate::events::{BytesStart, Event};
        let said = |e: &dyn std::fmt::Debug, words: String| format!("refused: {words} / {e:?}");
        let tag = |tag: &BytesStart<'_>| {
            let name = tag.name();
            let mut line = format!("{:?} {:?}", name.as_ref(), name.into_inner());
            line.push_str(&format!(" {:?} {:?}", &**tag, tag.attributes_raw()));
            for checks in [true, false] {
                let mut attributes = tag.attributes();
                attributes.with_checks(checks);
                for attribute in attributes.take(tag.len() + 2) {
                    line.push_str(&match attribute {
                        Ok(attribute) => format!(
                            " {:?}={:?}:{}",
                            attribute.key.as_ref(),
                            attribute.value,
                            match attribute.normalized_value($krate::XmlVersion::Implicit1_0) {
                                Ok(value) => format!("{value:?}"),
                                Err(e) => said(&e, e.to_string()),
                            }
                        ),
                        Err(e) => format!(" {}", said(&e, e.to_string())),
                    });
                }
                line.push_str(" |");
            }
            line
        };
        let xml: &str = $xml;
        let mut lines: Vec<String> = Vec::new();
        let mut reader = $krate::Reader::from_str(xml);
        // Every call but the last takes a byte or more, or refuses and leaves a state.
        for _ in 0..2 * xml.len() + 4 {
            let event = reader.read_event();
            let at = (reader.buffer_position(), reader.error_position());
            let done = matches!(event, Ok(Event::Eof));
            let line = match event {
                Ok(Event::Start(start)) => format!("start {}", tag(&start)),
                Ok(Event::Empty(empty)) => format!("empty {}", tag(&empty)),
                Ok(Event::End(end)) => format!("end {:?} {:?}", &*end, end.name().as_ref()),
                Ok(Event::Text(text)) => {
                    let read = format!("text {:?} {:?}", &*text, text.xml10_content());
                    format!("{read} {:?}", text.into_inner())
                }
                Ok(Event::CData(data)) => {
                    let read = format!("cdata {:?} {:?}", &*data, data.xml10_content());
                    format!("{read} {:?}", data.into_inner())
                }
                Ok(Event::Comment(comment)) => format!("comment {:?}", &*comment),
                Ok(Event::DocType(doctype)) => format!("doctype {:?}", &*doctype),
                Ok(Event::Decl(decl)) => {
                    let encoding = decl.encoding().map(|read| read.map_err(|e| e.to_string()));
                    format!("decl {:?} {encoding:?}", &*decl)
                }
                Ok(Event::PI(pi)) => format!("pi {:?} {:?}", &*pi, pi.target()),
                Ok(Event::GeneralRef(reference)) => {
                    let character = match reference.resolve_char_ref() {
                        Ok(character) => format!("{character:?}"),
                        Err(e) => said(&e, e.to_string()),
                    };
                    let read = format!("ref {:?} {}", &*reference, reference.is_char_ref());
                    format!("{read} {character} {:?}", reference.into_inner())
                }
                Ok(Event::Eof) => "eof".to_owned(),
                Err(e) => said(&e, e.to_string()),
            };
            lines.push(format!("{line} @{at:?}"));
            if done {
                break;
            }
        }
        lines
    }};
}

/// A xorshift generator: the same documents at every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    /// One time in `of`.
    fn chance(&mut self, of: usize) -> bool {
        self.below(of) == 0
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const NAMES: &[&str] = &[
    "testsuites",
    "testsuite",
    "testcase",
    "failure",
    "error",
    "skipped",
    "system-out",
    "system-err",
    "properties",
    "property",
    "a",
    "b",
    "ns:item",
    "x-y.z",
    "_u",
    "données",
    "日本",
];
const KEYS: &[&str] = &[
    "name",
    "classname",
    "time",
    "file",
    "line",
    "message",
    "type",
    "tests",
    "failures",
    "id",
    "xml:lang",
    "xmlns:ns",
    "données",
    "k",
];
const WORDS: &[&str] = &[
    "ok",
    "assertion failed",
    " left: 1",
    "right: 2",
    "\n",
    "\r\n",
    "\r",
    "\t",
    "  ",
    "é",
    "日本語",
    "𝄞",
    "a > b",
    "x]]y",
    "]",
    "--",
    "-",
    "'",
    "\"",
    "1.5",
    "src/lib.rs",
    "=",
    ";",
    "#",
    "?",
    "!",
    "/",
    "\u{85}",
    "\u{2028}",
    "\u{feff}",
];
const REFS: &[&str] = &[
    "&lt;",
    "&gt;",
    "&amp;",
    "&apos;",
    "&quot;",
    "&#65;",
    "&#x41;",
    "&#xe9;",
    "&#128512;",
    "&#x1F600;",
    "&#10;",
    "&#13;",
    "&#x9;",
    "&#0065;",
];
const ODD_REFS: &[&str] = &[
    "&nbsp;",
    "&x;",
    "&#0;",
    "&#x0;",
    "&#xD800;",
    "&#x110000;",
    "&#-1;",
    "&#+1;",
    "&#;",
    "&#x;",
    "&#xZZ;",
    "&#99999999999;",
    "&;",
    "& ;",
    "&a b;",
    "&LT;",
    "&#X41;",
    "&#x+41;",
    "&amp",
    "&",
    "&#65",
    "&&amp;",
    "&lt;;",
];
const DECLS: &[&str] = &[
    "<?xml version=\"1.0\"?>",
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
    "<?xml version='1.0' encoding='utf-8'?>",
    "<?xml version=\"1.0\" encoding=\"UTF8\" standalone=\"yes\"?>",
    "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>",
    "<?xml version = \"1.1\"\n encoding = 'utf-16' ?>",
    "<?xml version=\"1.0\" encoding=\"\"?>",
    "<?xml encoding=\"koi8-r\" version=\"1.0\"?>",
];
const ODD_DECLS: &[&str] = &[
    "<?xml?>",
    "<?xml ?>",
    "<?xml encoding=utf-8?>",
    "<?xml version=\"1.0\" encoding?>",
    "<?xml version=\"1.0\" encoding=?>",
    "<?xml version=\"1.0\" encoding=\"utf-8?>",
    "<?xml version encoding=\"utf-8\"?>",
    "<?xml version=\"1.0\" version=\"1.1\" encoding=\"x\" encoding=\"y\"?>",
    "<?xmlx version=\"1.0\"?>",
    "<?XML version=\"1.0\"?>",
    "<?xml\tencoding='a&amp;b'?>",
    "<??>",
    "<?>",
    "<? xml?>",
];
const DOCTYPES: &[&str] = &[
    "<!DOCTYPE testsuites>",
    "<!DOCTYPE t SYSTEM \"a>b.dtd\">",
    "<!DOCTYPE t PUBLIC '-//X//[Y]' \"u\">",
    "<!DOCTYPE t [\n<!ENTITY a \"aa>a\">\n<!ELEMENT t (#PCDATA)>\n<!ATTLIST t k CDATA '>]'>\n\
     <!NOTATION n SYSTEM \"]>\">\n<!-- ]> -- -->\n<?pi ]> ?>\n]>",
    "<!doctype html>",
    "<!DOCTYPE t [ <!ENTITY % p \"x\"> %p; ] >",
    "<!DOCTYPE\tt\n[]>",
    "<!DOCTYPE t [<!ENTITY a 'x'><!ENTITY b \"&a;&a;\">]>",
    "<!DOCTYPE t [<!ENTITY a \">]\"> ]>",
    "<!DOCTYPE t [<!ATTLIST a b CDATA '>]'> ]>",
    "<!DOCTYPE t [<!NOTATION n SYSTEM \">]\"> ]>",
];
const ODD_DOCTYPES: &[&str] = &[
    "<!DOCTYPE>",
    "<!DOCTYPE >",
    "<!DOCTYP t>",
    "<!DOCTYPEt>",
    "<!D>",
    "<!dOcTyPe t>",
    "<!DOCTYPE t [ <!FOO > ]>",
    "<!DOCTYPE t [ <x ]>",
    "<!DOCTYPE t [ <!-- > ]>",
    "<!DOCTYPE t [ <!---> ]> -->]>",
    "<!DOCTYPE t [ <?> ]> ?>]>",
    "<!DOCTYPE t [ <!ENTITY a \"]>\" ]>",
    "<!DOCTYPE t [ <!ELEMENT a \"]>\" ]>\"]>",
    "<!DOCTYPE t \"[\" [ ']' ] >",
    "<!DOCTYPE t '>",
    "<!DOCTYPE t [ ] ",
    "<!DOCTYPE t [ <!NOTATIONS '>' > ]>",
    "<!DOCTYPE t [ <!ATTLIS '>' > ]>'>]>",
    "<!DOCTYPE t [<!ELEMENT a \">]\"> ]>",
    "<!DOCTYPE t [<!ENTITYX \">]\"> ]>",
    "<!DOCTYPE t [<!entity a \">]\"> ]>",
    "<!DOCTYPE t [<!NOTATIO n \">]\"> ]>",
    "<!DOCTYPE t [<? \">]\"> ?> ]>",
    "<!DOCTYPE t [<!-- \">]\"> --> ]>",
];
const SPECIALS: &[&str] = &[
    "<", ">", "\"", "'", "&", ";", "/", "=", "?", "!", "-", "[", "]", " ", "#",
];
const SOUP: &[&str] = &[
    "<",
    ">",
    "</",
    "/>",
    "<?",
    "?>",
    "<!",
    "<!--",
    "-->",
    "<![CDATA[",
    "]]>",
    "<!DOCTYPE",
    "<!ENTITY",
    "<!ELEMENT",
    "[",
    "]",
    "&",
    ";",
    "#",
    "#x",
    "\"",
    "'",
    "=",
    " ",
    "\n",
    "\r",
    "\t",
    "a",
    "b",
    "xml",
    "lt",
    "41",
    "é",
    "-",
    "--",
    "?",
    "!",
    "/",
    "testsuite",
    "encoding",
    "\u{feff}",
    "D",
    "d",
];
const TAG_SOUP: &[&str] = &[
    " ", " ", "\t", "\n", "\r", "=", "=", "\"", "\"", "'", "a", "b", "k", "v", "a=\"1\"", "b='2'",
    "&lt;", "&x;", "&#65;", "&", ";", "é", "/", "?", "encoding", "xml",
];

/// Text with no markup in it: words and references, `odd` ones among them when asked.
fn text(rng: &mut Rng, out: &mut String, odd: bool) {
    for _ in 0..=rng.below(4) {
        if odd && rng.chance(6) {
            out.push_str(rng.pick(ODD_REFS));
        } else if rng.chance(3) {
            out.push_str(rng.pick(REFS));
        } else {
            out.push_str(rng.pick(WORDS));
        }
    }
}

/// An attribute value in quotes of one kind, with that quote nowhere inside.
fn value(rng: &mut Rng, out: &mut String, odd: bool) {
    let (quote, other) = if rng.chance(2) {
        ("\"", "'")
    } else {
        ("'", "\"")
    };
    let mut inner = String::new();
    text(rng, &mut inner, odd);
    out.push_str(quote);
    out.push_str(&inner.replace(quote, other));
    out.push_str(quote);
}

/// What an element may hold beside elements and text.
fn other(rng: &mut Rng, out: &mut String) {
    let mut inner = String::new();
    for _ in 0..rng.below(4) {
        inner.push_str(rng.pick(WORDS));
        inner.push_str(rng.pick(&["", " ", "<raw & text>", ">", "<", "&amp;"]));
    }
    match rng.below(3) {
        0 => {
            out.push_str("<![CDATA[");
            out.push_str(&inner.replace("]]>", "]] >"));
            out.push_str("]]>");
        }
        1 => {
            out.push_str("<!--");
            out.push_str(&inner.replace("--", "- -"));
            out.push_str(rng.pick(&["", " "]));
            out.push_str("-->");
        }
        _ => {
            out.push_str("<?");
            out.push_str(rng.pick(&["pi", "xml-stylesheet", "target", "xmlish", "p"]));
            out.push_str(rng.pick(&["", " ", "\n"]));
            out.push_str(&inner.replace("?>", "? >"));
            out.push_str("?>");
        }
    }
}

/// An element with its attributes and, down to a depth, what it holds.
fn element(rng: &mut Rng, out: &mut String, depth: usize, odd: bool) {
    let name = rng.pick(NAMES);
    out.push('<');
    out.push_str(name);
    let mut keys = Vec::new();
    for _ in 0..rng.below(5) {
        let key = rng.pick(KEYS);
        if keys.contains(&key) && !(odd && rng.chance(3)) {
            continue;
        }
        keys.push(key);
        out.push_str(rng.pick(&[" ", " ", "  ", "\n\t", "\r\n"]));
        out.push_str(key);
        out.push_str(rng.pick(&["=", "=", " = ", "= ", " =", "\n=\t"]));
        if odd && rng.chance(12) {
            out.push_str(rng.pick(&["v", "", "\"v", "'v\"", "=\"v\"", "v=\"w\""]));
        } else {
            value(rng, out, odd);
        }
    }
    out.push_str(rng.pick(&["", "", " ", "\n"]));
    if rng.chance(4) {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for _ in 0..rng.below(5) {
        match rng.below(6) {
            0 | 1 if depth < 4 => element(rng, out, depth + 1, odd),
            2 => other(rng, out),
            _ => text(rng, out, odd),
        }
    }
    out.push_str("</");
    out.push_str(if odd && rng.chance(12) {
        rng.pick(NAMES)
    } else {
        name
    });
    out.push_str(rng.pick(&["", "", " ", "\n\t"]));
    out.push('>');
}

/// A document: a declaration, a document type, comments and blanks around one root element.
/// With `odd`, pieces that are not well-formed stand among them.
fn document(rng: &mut Rng, odd: bool) -> String {
    let mut out = String::new();
    if rng.chance(12) {
        out.push('\u{feff}');
    }
    if rng.chance(2) {
        let odd_one = odd && rng.chance(4);
        out.push_str(rng.pick(if odd_one { ODD_DECLS } else { DECLS }));
    }
    for stage in 0..2 {
        for _ in 0..rng.below(3) {
            if rng.chance(2) {
                out.push_str(rng.pick(&["\n", " ", "\r\n", "\t"]));
            } else {
                other(rng, &mut out);
            }
        }
        if stage == 0 && rng.chance(4) {
            let odd_one = odd && rng.chance(3);
            out.push_str(rng.pick(if odd_one { ODD_DOCTYPES } else { DOCTYPES }));
        }
    }
    element(rng, &mut out, 0, odd);
    for _ in 0..rng.below(3) {
        out.push_str(rng.pick(&["\n", " ", "<!-- end -->", "<?end?>"]));
    }
    if odd && rng.chance(8) {
        element(rng, &mut out, 3, odd);
    }
    out
}

/// `xml` after one to three kinds of damage: cut short, a character gone, a special character
/// gone or put in, a bit of a character flipped, a piece twice, two characters in each other's
/// place.
fn damaged(rng: &mut Rng, xml: &str) -> String {
    let mut chars: Vec<char> = xml.chars().collect();
    for _ in 0..=rng.below(3) {
        if chars.is_empty() {
            break;
        }
        let at = rng.below(chars.len());
        match rng.below(7) {
            0 => chars.truncate(at),
            1 => {
                chars.remove(at);
            }
            2 => {
                let special = |c: &char| SPECIALS.iter().any(|s| s.starts_with(*c));
                let found = (chars.iter().skip(at).position(special)).map(|offset| at + offset);
                if let Some(found) = found {
                    chars.remove(found);
                }
            }
            3 => chars
                .splice(at..at, rng.pick(SPECIALS).chars())
                .for_each(drop),
            4 => {
                let flipped = u32::from(chars[at]) ^ (1 << rng.below(7));
                chars[at] = char::from_u32(flipped).unwrap_or('?');
            }
            5 => {
                let end = (at + rng.below(12)).min(chars.len());
                let piece: Vec<char> = chars[at..end].to_vec();
                chars.splice(at..at, piece).for_each(drop);
            }
            _ => {
                let with = rng.below(chars.len());
                chars.swap(at, with);
            }
        }
    }
    chars.into_iter().collect()
}

/// Pieces of markup one after the other, in no order.
fn soup(rng: &mut Rng) -> String {
    (0..=rng.below(24)).map(|_| rng.pick(SOUP)).collect()
}

/// A tag of pieces of attributes in no order, closed in one of the ways a tag closes.
fn tag_soup(rng: &mut Rng) -> String {
    let mut out = String::from(rng.pick(&["<a", "<a ", "<?xml", "<?xml ", "<testcase "]));
    for _ in 0..rng.below(14) {
        out.push_str(rng.pick(TAG_SOUP));
    }
    out.push_str(rng.pick(&[">", ">", "/>", "'>", "\">", "?>", "?>"]));
    out
}

/// JUnit reports as the tools write them: Maven Surefire, pytest, gotestsum, cargo-nextest, and
/// one with what a report should not hold.
const REPORTS: &[&str] = &[
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
     <testsuite xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
     xsi:noNamespaceSchemaLocation=\"https://maven.apache.org/surefire/maven-surefire-plugin/xsd/surefire-test-report-3.0.xsd\" \
     version=\"3.0\" name=\"com.example.CalcTest\" time=\"0.047\" tests=\"3\" errors=\"1\" skipped=\"1\" failures=\"1\">\n\
     \x20 <properties>\n    <property name=\"java.vendor\" value=\"Eclipse Adoptium\"/>\n\
     \x20   <property name=\"line.separator\" value=\"&#10;\"/>\n  </properties>\n\
     \x20 <testcase name=\"adds\" classname=\"com.example.CalcTest\" time=\"0.003\">\n\
     \x20   <failure message=\"expected: &lt;4&gt; but was: &lt;5&gt;\" type=\"org.opentest4j.AssertionFailedError\">\
     <![CDATA[org.opentest4j.AssertionFailedError: expected: <4> but was: <5>\n\
     \tat com.example.CalcTest.adds(CalcTest.java:12)\n]]></failure>\n\
     \x20   <system-out><![CDATA[adding 2 & 2\n]]></system-out>\n\
     \x20   <system-err><![CDATA[WARN slow\r\n]]></system-err>\n  </testcase>\n\
     \x20 <testcase name=\"divides\" classname=\"com.example.CalcTest\" time=\"0.001\">\n\
     \x20   <error type=\"java.lang.ArithmeticException\">java.lang.ArithmeticException: / by zero\n\
     \tat com.example.CalcTest.divides(CalcTest.java:20)\n</error>\n  </testcase>\n\
     \x20 <testcase name=\"later\" classname=\"com.example.CalcTest\" time=\"0\">\n\
     \x20   <skipped message=\"not yet\"/>\n  </testcase>\n</testsuite>\n",
    "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites name=\"pytest tests\">\
     <testsuite name=\"pytest\" errors=\"0\" failures=\"1\" skipped=\"1\" tests=\"3\" time=\"0.041\" \
     timestamp=\"2026-11-18T16:44:36.631249+00:00\" hostname=\"ci-7\">\
     <testcase classname=\"tests.test_calc\" name=\"test_add[1-2-3]\" time=\"0.001\" />\
     <testcase classname=\"tests.test_calc\" name=\"test_div\" file=\"tests/test_calc.py\" line=\"14\" time=\"0.002\">\
     <failure message=\"ZeroDivisionError: division by zero\">def test_div():\n\
     &gt;       assert div(1, 0) == 0\n\ntests/test_calc.py:15: \n_ _ _ _ _ _ _\n\n\
     a = 1, b = 0\n\n    def div(a, b):\n&gt;       return a / b\n\
     E       ZeroDivisionError: division by zero\n\nsrc/calc.py:6: ZeroDivisionError</failure>\
     <system-err>warning: &apos;é&apos; &amp; &quot;日本語&quot; &#x1F600;\n</system-err></testcase>\
     <testcase classname=\"tests.test_calc\" name=\"test_later\" time=\"0.000\">\
     <skipped type=\"pytest.skip\" message=\"not yet\">tests/test_calc.py:20: not yet</skipped>\
     </testcase></testsuite></testsuites>",
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites tests=\"3\" failures=\"1\" errors=\"0\" time=\"0.012000\">\n\
     \t<testsuite tests=\"3\" failures=\"1\" time=\"0.012000\" name=\"example.com/calc\" timestamp=\"2026-11-18T16:44:36Z\">\n\
     \t\t<properties>\n\t\t\t<property name=\"go.version\" value=\"go1.27.1 linux/amd64\"></property>\n\t\t</properties>\n\
     \t\t<testcase classname=\"example.com/calc\" name=\"TestAdd\" time=\"0.000000\"></testcase>\n\
     \t\t<testcase classname=\"example.com/calc\" name=\"TestDiv/by_zero\" time=\"0.000000\">\n\
     \t\t\t<failure message=\"Failed\" type=\"\">=== RUN   TestDiv/by_zero&#xA;    calc_test.go:21: got 1, want &#34;0&#34;&#xA;--- FAIL: TestDiv/by_zero (0.00s)&#xA;</failure>\n\
     \t\t</testcase>\n\t\t<testcase classname=\"example.com/calc\" name=\"TestLater\" time=\"0.000000\">\n\
     \t\t\t<skipped message=\"Skipped\" type=\"\">=== RUN   TestLater&#xA;    calc_test.go:30: later&#xA;</skipped>\n\
     \t\t</testcase>\n\t</testsuite>\n</testsuites>\n",
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
     <testsuites name=\"nextest-run\" tests=\"2\" skipped=\"0\" failures=\"1\" errors=\"0\" \
     uuid=\"21f3ce3d-c6e4-4e78-b1df-ec51e6061344\" timestamp=\"2026-11-18T16:44:36.631+00:00\" time=\"0.026\">\n\
     \x20   <testsuite name=\"calc::all\" tests=\"2\" skipped=\"0\" errors=\"0\" failures=\"1\">\n\
     \x20       <testcase name=\"adds\" classname=\"calc::all\" timestamp=\"2026-11-18T16:44:36.633+00:00\" time=\"0.013\">\n\
     \x20       </testcase>\n\
     \x20       <testcase name=\"divides\" classname=\"calc::all\" timestamp=\"2026-11-18T16:44:36.633+00:00\" time=\"0.014\">\n\
     \x20           <failure message=\"thread &apos;divides&apos; (4) panicked at tests/all.rs:9:5\" type=\"test failure with exit code 101\">\
     thread &apos;divides&apos; (4) panicked at tests/all.rs:9:5:\nattempt to divide by zero</failure>\n\
     \x20           <flakyFailure timestamp=\"2026-11-18T16:44:36.640+00:00\" time=\"0.001\" message=\"m\" type=\"t\">\n\
     \x20               <system-out>one</system-out>\n            </flakyFailure>\n\
     \x20           <system-out>\nrunning 1 test\ntest divides ... FAILED\n</system-out>\n\
     \x20           <system-err>thread &apos;divides&apos; (4) panicked at tests/all.rs:9:5:\nattempt to divide by zero\n</system-err>\n\
     \x20       </testcase>\n    </testsuite>\n</testsuites>\n",
    "\u{feff}<?xml version='1.0'?>\r\n<!-- made by hand -->\r\n<?xml-stylesheet href=\"r.xsl\"?>\r\n\
     <testsuites>\r\n<testsuite name='a&amp;b' id=\"&x;\" >\r\n\
     <testcase name = \"x &lt;y&gt; &#x41;&#66;\" name='twice' file=\"./src/lib.rs\" line=\" 12 \">\r\n\
     <failure message=\"&quot;q&quot;\t&apos;s&apos;\r\n\"><![CDATA[<raw & text>]]> &amp; more &nbsp; &#0; &#xD800;</failure>\r\n\
     <error message=unquoted />\r\n<system-err>tail &amp</system-err>\r\n</testcase >\r\n\
     <testcase/><testcase name=\"cut\r\n</testsuite>\r\n</testsuites>\r\ntrailing",
    "<?xml version=\"1.0\"?>\n<!DOCTYPE testsuites [\n<!ENTITY a \"aaaa\">\n<!ENTITY b \"&a;&a;&a;&a;\">\n]>\n\
     <testsuites><testsuite><testcase name=\"&b;\"><failure/></testcase></testsuite></testsuites>",
];

/// How many documents were compared, and how the crate read them.
#[derive(Default)]
struct Tally {
    compared: usize,
    /// Those that the crate read to the end with no refusal of the reader.
    clean: usize,
    /// Those with a refusal of the reader.
    refused: usize,
}

impl Tally {
    /// Reads `xml` with both and holds every line of the two the same.
    fn same(&mut self, xml: &str) {
        let want = trace!(quick_xml, xml);
        let got = trace!(mine, xml);
        for (line, (got, want)) in got.iter().zip(&want).enumerate() {
            assert_eq!(got, want, "event {line} of {xml:?}");
        }
        assert_eq!(got.len(), want.len(), "{xml:?}");
        assert!(
            want.last().is_some_and(|line| line.starts_with("eof")),
            "{xml:?}"
        );
        self.compared += 1;
        if want.iter().any(|line| line.starts_with("refused")) {
            self.refused += 1;
        } else {
            self.clean += 1;
        }
    }

    /// `xml`, and `xml` cut at each of its characters.
    fn same_at_every_cut(&mut self, xml: &str) {
        self.same(xml);
        for (cut, _) in xml.char_indices() {
            self.same(&xml[..cut]);
        }
    }
}

/// The report nextest wrote for this repository, which the JUnit reader's own tests read.
const NEXTEST: &str = include_str!("fixtures/check/nextest-junit.xml");

/// Markup at the edges of what the reader takes: each case by hand.
const EDGES: &[&str] = &[
    "",
    "x",
    "<",
    "<>",
    "</>",
    "<a",
    "<a/>",
    "<a/ >",
    "<a></a>",
    "<a></a >",
    "<a></ a>",
    "<a></a b=\"c\">",
    "<a></b>",
    "</a>",
    "<a><b></a></b>",
    "<testsuite></testsuites>",
    "<a b='>'/>",
    "<a b=\">\"></a>",
    "<a b='></a>",
    "<a b=\"></a>",
    "</a b='>",
    "<!",
    "<!x>",
    "<!>",
    "<!-",
    "<!->",
    "<!-->",
    "<!--->",
    "<!---->",
    "<!-- a -- b -->",
    "<!-x-->",
    "<!-- -->x",
    "<![",
    "<![]]>",
    "<![CDATA[]]>",
    "<![CDATA[]]]]>",
    "<![CDATA[a]]",
    "<![cdata[a]]>",
    "<![CDATA]]>",
    "<a><![CDATA[x\r\ny\rz]]></a>",
    "<?",
    "<?>",
    "<??>",
    "<?a?>",
    "<?xml",
    "<?xml ",
    "<?xml?",
    "<?xmlx",
    "<?xml?>",
    "<?xml version='1.0'?><a/>",
    "<a/><?xml version='1.0'?>",
    "&",
    "&;",
    "&a",
    "&a;",
    "&a&b;",
    "&a<b/>",
    "a&b",
    "&#65;&#x41;&lt;",
    "\u{feff}<a/>",
    "\u{feff}\u{feff}<a/>",
    "\u{feff}</a>",
    "<a/>\u{feff}",
    "<a k=\"1\" k=\"2 3\" j=\"4\"/>",
    "<a k=\"1\" k='2 \"3' j=\"4\"/>",
    "<a k = \"a\tb\r\nc\rd\ne\"/>",
    "<a k=\"&\"/>",
    "<a k=\"&amp\"/>",
    "<a k=\"&#x110000;\" j=\"&#0;\" i=\"&#-1;\" h=\"&#;\"/>",
    "<a k/>",
    "<a k j=\"1\"/>",
    "<a k=/>",
    "<a k=v j=\"1\"/>",
    "<a =\"1\"/>",
    "<a k=\"1\"j=\"2\"/>",
    "<a\tk=\"1\"\n/>",
    "<a/>x",
    "x<a/>",
    " \n<a/>\n ",
    "<a>\r\n</a>\r",
    "<!DOCTYPE t [<!ENTITY a \">]\"> ]><a/>",
    "<!DOCTYPE t [<!ATTLIST a b CDATA '>]'> ]><a/>",
    "<!DOCTYPE t [<!NOTATION n SYSTEM \">]\"> ]><a/>",
    "<!DOCTYPE t [<!ELEMENT a \">]\"> ]><a/>",
    "<!DOCTYPE t [<!OTHER a \">]\"> ]><a/>",
    "<!DOCTYPE t [<?pi \">]\"> ?> ]><a/>",
    "<!DOCTYPE t [<!-- \">]\"> --> ]><a/>",
    "<!DOCTYPE t SYSTEM \">[\" '>]' [ ] ><a/>",
    "<!DOCTYPE t [ ] ] ><a/>",
    "<!DOCTYPE t [<!ENTITY a \"><a/>",
    "<!DOCTYPE t [<!--><a/>",
    "<!DOCTYPE t [<?><a/>",
    "<!DOCTYPE t [<",
    "<!DOCTYPE t [<!ENTIT",
    "<!DOCTYPE\n\tt><a/>",
    "<!DOCTYPE\n\t><a/>",
    "<!doctype><a/>",
];

/// The cases by hand, and what the crate says of some of them: the comparison is of two readers
/// that do read.
#[test]
fn the_edges_read_the_same() {
    let mut tally = Tally::default();
    for xml in EDGES {
        tally.same(xml);
    }
    assert_eq!(tally.compared, EDGES.len());
    assert!(
        tally.clean > 20 && tally.refused > 20,
        "{} clean",
        tally.clean
    );

    let mismatched = trace!(mine, "<testsuite></testsuites>");
    assert_eq!(
        mismatched[1],
        "refused: ill-formed document: expected `</testsuite>`, but `</testsuites>` was found / \
         IllFormed(MismatchedEndTag { expected: \"testsuite\", found: \"testsuites\" }) @(24, 11)"
    );
    let values = trace!(mine, "<a k = \"a\tb\r\nc &lt;&#x41;\" j='&x;'/>");
    assert_eq!(
        values[0],
        "empty \"a\" \"a\" \"a k = \\\"a\\tb\\r\\nc &lt;&#x41;\\\" j='&x;'\" \
         \" k = \\\"a\\tb\\r\\nc &lt;&#x41;\\\" j='&x;'\" \
         \"k\"=\"a\\tb\\r\\nc &lt;&#x41;\":\"a b c <A\" \
         \"j\"=\"&x;\":refused: at 1..2: unrecognized entity `x` / \
         Escape(UnrecognizedEntity(1..2, \"x\")) | \
         \"k\"=\"a\\tb\\r\\nc &lt;&#x41;\":\"a b c <A\" \
         \"j\"=\"&x;\":refused: at 1..2: unrecognized entity `x` / \
         Escape(UnrecognizedEntity(1..2, \"x\")) | @(36, 0)"
    );
}

/// JUnit reports as Surefire, pytest, gotestsum and nextest write them, one by hand and one with
/// a document type, whole and cut at every character.
#[test]
fn junit_reports_read_the_same() {
    let mut tally = Tally::default();
    for xml in REPORTS {
        tally.same_at_every_cut(xml);
    }
    tally.same_at_every_cut(NEXTEST);
    let whole = REPORTS.len() + 1;
    let cuts: usize = REPORTS.iter().map(|xml| xml.chars().count()).sum();
    assert_eq!(tally.compared, whole + cuts + NEXTEST.chars().count());
    assert!(
        tally.clean > 100 && tally.refused > 5_000,
        "{} clean",
        tally.clean
    );
}

/// `count` well-formed documents: no reader refuses one.
fn well_formed(seed: u64, count: usize) {
    let mut rng = Rng(seed);
    let mut tally = Tally::default();
    for _ in 0..count {
        tally.same(&document(&mut rng, false));
    }
    assert_eq!((tally.clean, tally.refused), (count, 0));
}

/// `count` documents with pieces that are not well-formed, and each after damage.
fn odd_and_damaged(seed: u64, count: usize) {
    let mut rng = Rng(seed);
    let mut tally = Tally::default();
    for round in 0..count {
        let xml = document(&mut rng, round % 2 == 0);
        tally.same(&xml);
        tally.same(&damaged(&mut rng, &xml));
        tally.same(&damaged(&mut rng, &xml));
    }
    assert_eq!(tally.compared, 3 * count);
    assert!(
        tally.clean > count / 4 && tally.refused > count,
        "{} clean",
        tally.clean
    );
}

/// `count` runs of markup in no order, and as many tags of attributes in no order.
fn soups(seed: u64, count: usize) {
    let mut rng = Rng(seed);
    let mut tally = Tally::default();
    for _ in 0..count {
        tally.same(&soup(&mut rng));
        tally.same(&tag_soup(&mut rng));
    }
    assert_eq!(tally.compared, 2 * count);
    assert!(
        tally.clean > count / 4 && tally.refused > count / 4,
        "{} clean",
        tally.clean
    );
}

#[test]
fn well_formed_documents_read_the_same() {
    well_formed(0x9E37_79B9_7F4A_7C15, 3_000);
}

#[test]
fn odd_and_damaged_documents_read_the_same() {
    odd_and_damaged(0x2545_F491_4F6C_DD1D, 3_000);
}

#[test]
fn markup_in_no_order_reads_the_same() {
    soups(0xD1B5_4A32_D192_ED03, 5_000);
}

#[test]
#[ignore = "slow: a million documents"]
fn many_documents_read_the_same() {
    well_formed(0x0123_4567_89AB_CDEF, 100_000);
    odd_and_damaged(0xFEDC_BA98_7654_3210, 100_000);
    soups(0x0F1E_2D3C_4B5A_6978, 300_000);
}
