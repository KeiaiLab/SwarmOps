//! The `ignore` shim of the Rattle build (`rattle/shims/ignore`) against the `ignore` crate it
//! stands in for there: the same lines are patterns, they say the same of the same paths, and a
//! walk of the same tree with the settings SwarmOps uses lists the same entries and errors, in
//! the same order when the walk has one.

#[path = "../../../rattle/shims/ignore/src/lib.rs"]
mod mine;

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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

    fn one_in(&mut self, bound: usize) -> bool {
        self.below(bound) == 0
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

/// The names the trees are made of, and most patterns.
const NAMES: &[&str] = &[
    "a",
    "b",
    "c",
    "ab",
    "d.txt",
    "e.rs",
    "x.log",
    ".hid",
    "target",
    "build",
    "lib.a",
    "a.tar.gz",
    "sp ace",
    "\u{e9}t\u{e9}",
    "c.",
];

/// Pieces of a pattern that are no plain name.
const GLOBS: &[&str] = &[
    "*",
    "**",
    "*.txt",
    "*.rs",
    "?",
    "a*",
    "[ab]",
    "[!a]",
    "[^b]",
    "[a-c]",
    "{a,b}",
    "*.{txt,rs}",
    "\\*",
    "d.*",
    "*d*",
    "**b",
    "[",
    "a[",
    "{a",
    "a}",
    "[b-a]",
    "\u{e9}*",
    "[\u{e9}-\u{fc}]",
    "[^\u{e9}]",
    "a\\ ",
    "\\",
    ".",
    "..",
    "",
    "#x",
    "!x",
    "\\#x",
    "\\!x",
    " ",
    "a,b",
    "{a,{b,c}}",
    "{,a}",
    "{}",
    "{**/a,b}",
    "a**",
    "**a",
    "*.",
    "?.?",
    "[]a]",
    "[a-]",
    "[-a]",
    "[a-c-e]",
    "*.gz",
    "a.*.gz",
    "{a\\,**}",
    "[[:alpha:]]",
    "\\a",
    "??",
    "*[.]*",
];

/// Whole lines with something particular about them.
const LINES: &[&str] = &[
    "#c",
    "",
    "   ",
    "\u{feff}a",
    "a   ",
    "a\\ ",
    "a\\  ",
    "/",
    "!",
    "!/",
    "//",
    "**",
    "/**",
    "**/",
    "a/**",
    "**/**",
    "a/**/b",
    "!**/",
    "\\",
    "a\\",
    "a/\\/",
    "!!a",
    "\\!a",
    "\\#a",
    "\\/a",
    "***",
    "a/***/b",
    "**/a/b",
    "/a/b",
    "a/b/",
    "!a/",
    "*/",
    "/*",
    "!/a",
    "/a/*",
    "!/a/b",
    "a/**/",
    "**/*.txt",
    "/**/a",
    "a/**b",
    "a**/b",
    "{a,b}/c",
    "a/{b,**}",
    "{a/**,b}",
    "a\t",
    "a\u{3000}",
    "a\r",
    "[a/b]",
    "a?b",
    "a/?",
    "**/.",
    "**/..",
    "*.*",
    "/*.*",
    ".*",
    "!.*",
];

/// A line of an ignore file.
fn line(rng: &mut Rng) -> String {
    match rng.below(10) {
        0..=5 => {
            let mut line = String::new();
            if rng.one_in(5) {
                line.push('!');
            }
            if rng.one_in(4) {
                line.push('/');
            }
            for nth in 0..=rng.below(3) {
                if nth > 0 {
                    line.push('/');
                }
                line.push_str(if rng.one_in(2) {
                    rng.pick(NAMES)
                } else {
                    rng.pick(GLOBS)
                });
            }
            if rng.one_in(4) {
                line.push('/');
            }
            line
        }
        6..=8 => {
            let soup: Vec<char> = "ab./*?[]!^-{},\\ #\u{e9}".chars().collect();
            (0..=rng.below(8))
                .map(|_| soup[rng.below(soup.len())])
                .collect()
        }
        _ => rng.pick(LINES).to_owned(),
    }
}

/// A path to ask a matcher about; below `root` when it begins with a `/`, most times.
fn asked(rng: &mut Rng, root: &str) -> String {
    const ODD: &[&str] = &[
        "..", ".", "\u{e9}", "\u{fc}", "a ", "[", "{a", "*", "a,b", "#x", "!x", "d.", ".txt", "\\",
        "]a", "-", "a-", "aa", "a.b", ".a.",
    ];
    let mut path = match rng.below(40) {
        0..=2 => "./".to_owned(),
        3..=6 => format!("{root}/"),
        7 => "/".to_owned(),
        8 => format!("{root}x"),
        _ => String::new(),
    };
    for nth in 0..=rng.below(4) {
        if nth > 0 {
            path.push('/');
        }
        path.push_str(if rng.one_in(4) {
            rng.pick(ODD)
        } else {
            rng.pick(NAMES)
        });
    }
    if rng.one_in(30) {
        path.push('/');
    }
    path
}

/// A walk or pattern error of the crate, with its wrappings.
fn crate_error(error: &ignore::Error) -> String {
    let shape = match error {
        ignore::Error::Partial(errors) => {
            let inner: Vec<String> = errors.iter().map(crate_error).collect();
            format!("partial[{}]", inner.join("; "))
        }
        ignore::Error::WithLineNumber { line, err } => format!("line {line}({})", crate_error(err)),
        ignore::Error::WithPath { path, err } => {
            format!("path {}({})", path.display(), crate_error(err))
        }
        ignore::Error::WithDepth { depth, err } => format!("depth {depth}({})", crate_error(err)),
        ignore::Error::Io(error) => format!("io {:?} {:?}", error.kind(), error.raw_os_error()),
        ignore::Error::Glob { glob, err } => format!("glob {glob:?} {err:?}"),
        other => format!("other {other:?}"),
    };
    let io = error.io_error().map(|io| format!("{:?} {io}", io.kind()));
    format!("{shape} <{error}> <{io:?}>")
}

/// The same of the shim's error.
fn shim_error(error: &mine::Error) -> String {
    let shape = match error {
        mine::Error::Partial(errors) => {
            let inner: Vec<String> = errors.iter().map(shim_error).collect();
            format!("partial[{}]", inner.join("; "))
        }
        mine::Error::WithLineNumber { line, err } => format!("line {line}({})", shim_error(err)),
        mine::Error::WithPath { path, err } => {
            format!("path {}({})", path.display(), shim_error(err))
        }
        mine::Error::WithDepth { depth, err } => format!("depth {depth}({})", shim_error(err)),
        mine::Error::Io(error) => format!("io {:?} {:?}", error.kind(), error.raw_os_error()),
        mine::Error::Glob { glob, err } => format!("glob {glob:?} {err:?}"),
    };
    let io = error.io_error().map(|io| format!("{:?} {io}", io.kind()));
    format!("{shape} <{error}> <{io:?}>")
}

/// What the crate's matcher said.
fn crate_said(said: &ignore::Match<&ignore::gitignore::Glob>) -> String {
    let kind = match said {
        ignore::Match::None => return "none".to_owned(),
        ignore::Match::Ignore(_) => "ignore",
        ignore::Match::Whitelist(_) => "whitelist",
    };
    let glob = said.inner().unwrap();
    assert_eq!(glob.is_whitelist(), said.is_whitelist());
    format!(
        "{kind} {:?} {:?} {:?} {}",
        glob.original(),
        glob.actual(),
        glob.from(),
        glob.is_only_dir()
    )
}

/// What the shim's matcher said.
fn shim_said(said: &mine::Match<&mine::gitignore::Glob>) -> String {
    let kind = match said {
        mine::Match::None => {
            assert!(said.is_none() && said.inner().is_none());
            return "none".to_owned();
        }
        mine::Match::Ignore(_) => "ignore",
        mine::Match::Whitelist(_) => "whitelist",
    };
    let glob = said.inner().unwrap();
    assert_eq!(glob.is_whitelist(), said.is_whitelist());
    assert_eq!(said.is_ignore(), !said.is_whitelist());
    format!(
        "{kind} {:?} {:?} {:?} {}",
        glob.original(),
        glob.actual(),
        glob.from(),
        glob.is_only_dir()
    )
}

/// How many comparisons a run made, and how many of them had a pattern that matched.
#[derive(Default)]
struct Tally {
    sets: usize,
    lines: usize,
    refused: usize,
    asked: usize,
    decided: usize,
}

/// Builds the matcher of `lines` at `root` with both and holds them equal on `paths`.
fn same_matcher(tally: &mut Tally, root: &str, lines: &[String], paths: &[String]) {
    // 1. The same lines are patterns, and the others are refused with the same words.
    let from = Some(PathBuf::from("/from/file"));
    let mut theirs = ignore::gitignore::GitignoreBuilder::new(root);
    let mut ours = mine::gitignore::GitignoreBuilder::new(root);
    for line in lines {
        tally.lines += 1;
        let want = theirs.add_line(from.clone(), line).map(|_| ());
        let got = ours.add_line(from.clone(), line).map(|_| ());
        match (got, want) {
            (Ok(()), Ok(())) => {}
            (Err(got), Err(want)) => {
                tally.refused += 1;
                assert_eq!(shim_error(&got), crate_error(&want), "line {line:?}");
            }
            (got, want) => panic!("line {line:?}: the shim gave {got:?}, the crate {want:?}"),
        }
    }
    let theirs = theirs.build().unwrap();
    let ours = ours.build().unwrap();
    assert_eq!(ours.is_empty(), theirs.is_empty(), "{lines:?}");
    tally.sets += 1;

    // 2. They say the same of each path, and of each with its parents when it lies below.
    for path in paths {
        for is_dir in [false, true] {
            tally.asked += 1;
            let want = crate_said(&theirs.matched(path, is_dir));
            let got = shim_said(&ours.matched(path, is_dir));
            assert_eq!(
                got, want,
                "{lines:?} at {root:?}: {path:?}, a directory: {is_dir}"
            );
            tally.decided += usize::from(want != "none");
            let below = !path.starts_with('/') || (root == "/r/t" && path.starts_with("/r/t"));
            if below {
                let want = crate_said(&theirs.matched_path_or_any_parents(path, is_dir));
                let got = shim_said(&ours.matched_path_or_any_parents(path, is_dir));
                assert_eq!(
                    got, want,
                    "{lines:?} at {root:?}: {path:?} or above, {is_dir}"
                );
            }
        }
    }
}

/// `sets` random sets of lines, each asked about random paths.
fn random_matchers(seed: u64, sets: usize) -> Tally {
    let mut rng = Rng(seed);
    let mut tally = Tally::default();
    for _ in 0..sets {
        let root = match rng.below(12) {
            0 => ".",
            1 => "./r",
            2 => "",
            3 => "r/t",
            _ => "/r/t",
        };
        let lines: Vec<String> = (0..=rng.below(6)).map(|_| line(&mut rng)).collect();
        let paths: Vec<String> = (0..24).map(|_| asked(&mut rng, root)).collect();
        same_matcher(&mut tally, root, &lines, &paths);
    }
    tally
}

#[test]
fn random_lines_match_the_same_paths() {
    let tally = random_matchers(0x9E37_79B9_7F4A_7C15, 2_000);
    assert_eq!(tally.sets, 2_000);
    assert!(tally.refused > 50, "{} lines refused", tally.refused);
    assert!(
        tally.decided * 20 > tally.asked,
        "{} of {}",
        tally.decided,
        tally.asked
    );
}

#[test]
#[ignore = "slow: 150 000 sets of lines"]
fn many_random_lines_match_the_same_paths() {
    let tally = random_matchers(0x2545_F491_4F6C_DD1D, 150_000);
    assert_eq!(tally.sets, 150_000);
    assert!(tally.lines > 400_000 && tally.asked > 7_000_000);
}

/// Every line of the generator's lists, alone, against every name and a few paths of them.
#[test]
fn each_listed_line_matches_the_same_paths() {
    let mut paths: Vec<String> = Vec::new();
    for name in NAMES
        .iter()
        .chain(["..", ".", "*", "[", "{a", "a,b", "!a", "#a", "\\", "a b"].iter())
    {
        paths.push((*name).to_owned());
        paths.push(format!("a/{name}"));
        paths.push(format!("{name}/b"));
        paths.push(format!("a/b/{name}"));
        paths.push(format!("/r/t/{name}"));
    }
    let mut tally = Tally::default();
    for line in GLOBS.iter().chain(LINES).chain(NAMES) {
        for mark in ["", "!", "/", "!/"] {
            for end in ["", "/"] {
                let lines = [format!("{mark}{line}{end}")];
                same_matcher(&mut tally, "/r/t", &lines, &paths);
            }
        }
    }
    assert!(
        tally.sets > 900 && tally.decided > 5_000,
        "{} {}",
        tally.sets,
        tally.decided
    );
}

/// What a row of [`DOCUMENTED`] expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    Ignored,
    Kept,
    Nothing,
}

/// The cases of git's `gitignore` documentation (its "pattern format" and its examples): the
/// lines of one file, a path below the file's directory, whether that path is a directory, and
/// what the lines say of it, its parents looked at too as git does by not entering them.
const DOCUMENTED: &[(&[&str], &str, bool, Says)] = &[
    // A blank line matches nothing; a line that starts with # is a comment.
    (&["", "# comment"], "# comment", false, Says::Nothing),
    (&["\\#name"], "#name", false, Says::Ignored),
    // Trailing spaces are cut unless quoted with a backslash.
    (&["name   "], "name", false, Says::Ignored),
    (&["name\\ "], "name ", false, Says::Ignored),
    (&["name\\ "], "name", false, Says::Nothing),
    // ! negates; a literal ! is escaped.
    (&["*.a", "!lib.a"], "foo.a", false, Says::Ignored),
    (&["*.a", "!lib.a"], "lib.a", false, Says::Kept),
    (
        &["\\!important!.txt"],
        "!important!.txt",
        false,
        Says::Ignored,
    ),
    // A file cannot be kept when its directory is ignored.
    (&["dir/", "!dir/kept"], "dir/kept", false, Says::Kept),
    // A separator at the start or in the middle ties the pattern to the file's directory.
    (&["hello.*"], "hello.txt", false, Says::Ignored),
    (&["hello.*"], "a/hello.java", false, Says::Ignored),
    (&["/hello.*"], "hello.c", false, Says::Ignored),
    (&["/hello.*"], "a/hello.java", false, Says::Nothing),
    (&["doc/frotz"], "doc/frotz", false, Says::Ignored),
    (&["doc/frotz"], "a/doc/frotz", false, Says::Nothing),
    (&["/doc/frotz"], "doc/frotz", false, Says::Ignored),
    // A separator at the end matches directories alone.
    (&["foo/"], "foo", true, Says::Ignored),
    (&["foo/"], "foo", false, Says::Nothing),
    (&["foo/"], "foo/under", false, Says::Ignored),
    (&["frotz/"], "a/frotz", true, Says::Ignored),
    (&["doc/frotz/"], "doc/frotz", true, Says::Ignored),
    (&["doc/frotz/"], "a/doc/frotz", true, Says::Nothing),
    // * and ? stop at a separator; a range is one character.
    (&["foo/*"], "foo/test.json", false, Says::Ignored),
    (&["foo/*"], "foo/bar", true, Says::Ignored),
    (&["foo/*"], "foo/bar/hello.c", false, Says::Ignored),
    (&["a?c"], "abc", false, Says::Ignored),
    (&["a?c"], "a/c", false, Says::Nothing),
    (&["[a-zA-Z].txt"], "Q.txt", false, Says::Ignored),
    (&["[a-zA-Z].txt"], "1.txt", false, Says::Nothing),
    // The three places of two stars.
    (&["**/foo"], "foo", false, Says::Ignored),
    (&["**/foo"], "a/b/foo", true, Says::Ignored),
    (&["**/foo/bar"], "x/foo/bar", false, Says::Ignored),
    (&["**/foo/bar"], "foo/x/bar", false, Says::Nothing),
    (&["abc/**"], "abc/x/y", false, Says::Ignored),
    (&["abc/**"], "abc", true, Says::Nothing),
    (&["abc/**"], "x/abc/y", false, Says::Nothing),
    (&["a/**/b"], "a/b", false, Says::Ignored),
    (&["a/**/b"], "a/x/b", false, Says::Ignored),
    (&["a/**/b"], "a/x/y/b", false, Says::Ignored),
    (&["a/**/b"], "x/a/b", false, Says::Nothing),
    // Other stars are plain stars.
    (&["a**b"], "axxb", false, Says::Ignored),
    (&["a**b"], "a/b", false, Says::Nothing),
    // The examples: everything but foo/bar.
    (
        &["/*", "!/foo", "/foo/*", "!/foo/bar"],
        "x",
        false,
        Says::Ignored,
    ),
    (
        &["/*", "!/foo", "/foo/*", "!/foo/bar"],
        "foo",
        true,
        Says::Kept,
    ),
    (
        &["/*", "!/foo", "/foo/*", "!/foo/bar"],
        "foo/x",
        false,
        Says::Ignored,
    ),
    (
        &["/*", "!/foo", "/foo/*", "!/foo/bar"],
        "foo/bar",
        true,
        Says::Kept,
    ),
    (
        &["/*", "!/foo", "/foo/*", "!/foo/bar"],
        "foo/bar/deep",
        false,
        Says::Kept,
    ),
    // The examples: vmlinux* but not vmlinux.lds.S, whatever the case of letters.
    (
        &["vmlinux*", "!vmlinux.lds.S"],
        "vmlinux.o",
        false,
        Says::Ignored,
    ),
    (
        &["vmlinux*", "!vmlinux.lds.S"],
        "arch/vmlinux.lds.S",
        false,
        Says::Kept,
    ),
    (&["*.[oa]"], "lib.A", false, Says::Nothing),
];

#[test]
fn the_documented_cases_hold() {
    let read = |said: &str| match said.split(' ').next() {
        Some("ignore") => Says::Ignored,
        Some("whitelist") => Says::Kept,
        _ => Says::Nothing,
    };
    for &(lines, path, is_dir, says) in DOCUMENTED {
        let mut theirs = ignore::gitignore::GitignoreBuilder::new("/r/t");
        let mut ours = mine::gitignore::GitignoreBuilder::new("/r/t");
        for line in lines {
            theirs.add_line(None, line).unwrap();
            ours.add_line(None, line).unwrap();
        }
        let theirs = theirs.build().unwrap();
        let ours = ours.build().unwrap();
        let want = crate_said(&theirs.matched_path_or_any_parents(path, is_dir));
        let got = shim_said(&ours.matched_path_or_any_parents(path, is_dir));
        assert_eq!(got, want, "{lines:?}: {path:?}");
        assert_eq!(
            read(&got),
            says,
            "{lines:?}: {path:?}, a directory: {is_dir}"
        );
    }
}

/// Where the crate, and so the shim, reads a line otherwise than git does.
#[test]
fn the_lines_git_reads_otherwise_are_read_as_the_crate_does() {
    let cases: &[(&str, &str, bool)] = &[
        // Braces are an alternation; to git they are plain characters.
        ("{a,b}", "a", true),
        ("{a,b}", "{a,b}", false),
        // A class matches a byte: no character of two.
        ("[\u{e9}]", "\u{e9}", false),
        ("?", "\u{e9}", false),
        ("??", "\u{e9}", true),
        // A class may match a separator.
        ("a[!b]c", "a/c", true),
    ];
    for &(line, path, matches) in cases {
        let mut theirs = ignore::gitignore::GitignoreBuilder::new("/r/t");
        let mut ours = mine::gitignore::GitignoreBuilder::new("/r/t");
        theirs.add_line(None, line).unwrap();
        ours.add_line(None, line).unwrap();
        let want = theirs.build().unwrap().matched(path, false).is_ignore();
        let got = ours.build().unwrap().matched(path, false).is_ignore();
        assert_eq!((got, want), (matches, matches), "{line:?}: {path:?}");
    }
}

#[test]
fn an_empty_matcher_says_nothing() {
    let ours = mine::gitignore::Gitignore::empty();
    assert!(ours.is_empty());
    assert!(ours.matched("a", true).is_none());
    assert!(
        ours.matched_path_or_any_parents("/anywhere/a", false)
            .is_none()
    );
    let theirs = ignore::gitignore::Gitignore::empty();
    assert!(
        theirs
            .matched_path_or_any_parents("/anywhere/a", false)
            .is_none()
    );
}

#[test]
fn a_file_of_lines_is_read_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let files: &[(&str, &[u8])] = &[
        ("plain", b"a\n!b\n\n# c\n*.txt\n"),
        ("crlf", b"a\r\n!b\r\n"),
        ("bom", b"\xEF\xBB\xBFa\nb\n"),
        ("two-boms", b"\xEF\xBB\xBF\xEF\xBB\xBFa\n\xEF\xBB\xBFb\n"),
        ("one-bad", b"a\n{b\nc\n"),
        ("two-bad", b"a\n{b\nc}\n[z-a]\nd\\\n"),
        ("not-utf8", b"a\n\xFF\nb\n"),
        ("bad-then-not-utf8", b"{a\n\xFF\nb\n"),
        ("no-newline", b"a/"),
        ("empty", b""),
    ];
    for (name, bytes) in files {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        let mut theirs = ignore::gitignore::GitignoreBuilder::new(dir.path());
        let mut ours = mine::gitignore::GitignoreBuilder::new(dir.path());
        let want = theirs.add(&path).as_ref().map(crate_error);
        let got = ours.add(&path).as_ref().map(shim_error);
        assert_eq!(got, want, "{name}");
        let (theirs, ours) = (theirs.build().unwrap(), ours.build().unwrap());
        for asked in ["a", "b", "c", "x.txt", "\u{feff}b", "x/a"] {
            for is_dir in [false, true] {
                let asked = dir.path().join(asked);
                let want = crate_said(&theirs.matched(&asked, is_dir));
                let got = shim_said(&ours.matched(&asked, is_dir));
                assert_eq!(got, want, "{name}: {asked:?}");
            }
        }
    }
    let missing = dir.path().join("missing");
    let want = ignore::gitignore::GitignoreBuilder::new(dir.path()).add(&missing);
    let got = mine::gitignore::GitignoreBuilder::new(dir.path()).add(&missing);
    assert_eq!(got.as_ref().map(shim_error), want.as_ref().map(crate_error));
}

#[test]
fn patterns_too_large_to_compile_are_refused() {
    // The crate bounds its compiled patterns too, elsewhere: the shim's bound is its own.
    let mut ours = mine::gitignore::GitignoreBuilder::new("/r/t");
    let line = "*a".repeat(20_000);
    for _ in 0..80 {
        ours.add_line(None, &line).unwrap();
    }
    let error = ours.build().unwrap_err();
    assert!(error.io_error().is_none());
    assert!(error.to_string().contains("steps"), "{error}");
}

/// How a walk is set up: as the workspaces' scan sets it, as their bootstrap does, and with two
/// ignore files of other names.
#[derive(Clone, Copy, Debug)]
enum Setup {
    Scan,
    Bootstrap,
    TwoNames,
}

/// What the test's filter refuses below `root`, as SwarmOps' filters do: `.git` directories,
/// `.swarmws` at the root, and one more name.
fn refused(root: &Path, path: &Path, name: &std::ffi::OsStr, is_dir: bool, also: &str) -> bool {
    (is_dir && name == ".git")
        || (path.parent() == Some(root) && name == ".swarmws")
        || name == also
}

fn kind(kind: Option<fs::FileType>) -> &'static str {
    match kind {
        None => "none",
        Some(kind) if kind.is_dir() => "dir",
        Some(kind) if kind.is_file() => "file",
        Some(kind) if kind.is_symlink() => "link",
        Some(_) => "other",
    }
}

/// One walker of each, set up alike, and what their walks list. `$krate` is the crate or the
/// shim.
macro_rules! walkers {
    ($builder:ident, $serial:ident, $parallel:ident, $line:ident, $krate:ident, $error:ident) => {
        /// An entry as a line: its path, kind, depth and name, then what its metadata says or
        /// how reading it failed.
        fn $line(entry: &$krate::DirEntry) -> String {
            let meta = match entry.metadata() {
                Ok(meta) => format!(
                    "{} {} {:o}",
                    kind(Some(meta.file_type())),
                    meta.len(),
                    meta.permissions().mode()
                ),
                Err(error) => $error(&error),
            };
            format!(
                "{:?} {} {} {:?} [{meta}]",
                entry.path(),
                kind(entry.file_type()),
                entry.depth(),
                entry.file_name()
            )
        }

        fn $builder(root: &Path, setup: Setup, also: &'static str) -> $krate::WalkBuilder {
            let mut builder = $krate::WalkBuilder::new(root);
            match setup {
                Setup::Scan => {
                    builder
                        .standard_filters(false)
                        .git_ignore(true)
                        .require_git(false)
                        .add_custom_ignore_filename(".swarmignore")
                        .hidden(false)
                        .parents(false)
                        .git_global(false)
                        .git_exclude(false)
                        .ignore(false)
                        .follow_links(false);
                }
                Setup::Bootstrap => {
                    builder
                        .standard_filters(false)
                        .hidden(false)
                        .parents(false)
                        .follow_links(false);
                }
                Setup::TwoNames => {
                    builder
                        .standard_filters(false)
                        .git_ignore(true)
                        .require_git(false)
                        .add_custom_ignore_filename(".swarmignore")
                        .add_custom_ignore_filename(".other");
                }
            }
            let top = root.to_path_buf();
            builder.filter_entry(move |entry| {
                let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
                !refused(&top, entry.path(), entry.file_name(), is_dir, also)
            });
            builder
        }

        /// The serial walk's entries and errors, in its order.
        fn $serial(root: &Path, setup: Setup, also: &'static str) -> Vec<String> {
            $builder(root, setup, also)
                .build()
                .map(|step| match step {
                    Ok(entry) => $line(&entry),
                    Err(error) => $error(&error),
                })
                .collect()
        }

        /// The parallel walk's entries and errors, sorted, and how many visitors it asked for.
        /// A directory named `skip` is listed and not entered.
        fn $parallel(
            root: &Path,
            setup: Setup,
            also: &'static str,
            threads: usize,
            skip: &str,
        ) -> (Vec<String>, usize) {
            let seen = Mutex::new(Vec::new());
            let visitors = AtomicUsize::new(0);
            let mut builder = $builder(root, setup, also);
            builder.threads(threads);
            builder.build_parallel().run(|| {
                visitors.fetch_add(1, Ordering::Relaxed);
                Box::new(|step| {
                    let (line, state) = match step {
                        Ok(entry) => {
                            let line = $line(&entry);
                            let state = if entry.file_name().as_bytes() == skip.as_bytes() {
                                $krate::WalkState::Skip
                            } else {
                                $krate::WalkState::Continue
                            };
                            (line, state)
                        }
                        Err(error) => ($error(&error), $krate::WalkState::Continue),
                    };
                    seen.lock().unwrap().push(line);
                    state
                })
            });
            let mut seen = seen.into_inner().unwrap();
            seen.sort();
            (seen, visitors.into_inner())
        }
    };
}

walkers!(
    crate_builder,
    crate_serial,
    crate_parallel,
    crate_line,
    ignore,
    crate_error
);
walkers!(
    shim_builder,
    shim_serial,
    shim_parallel,
    shim_line,
    mine,
    shim_error
);

/// A tree on disk, and what has to be put right before it can be removed.
struct Tree {
    dir: tempfile::TempDir,
    /// The directories of the tree, the root first.
    dirs: Vec<PathBuf>,
    /// What was made unreadable.
    locked: Vec<PathBuf>,
}

impl Tree {
    fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        // What was locked last is nearest the root: it is put right first.
        for path in self.locked.iter().rev() {
            let mode = if path.is_dir() { 0o755 } else { 0o644 };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
}

/// Writes an ignore file of random lines, now and then with a mark, other line ends, a line that
/// is not UTF-8, or as a directory.
fn ignore_file(rng: &mut Rng, path: &Path) {
    if rng.one_in(30) {
        fs::create_dir(path).unwrap();
        return;
    }
    let mut bytes = Vec::new();
    if rng.one_in(20) {
        bytes.extend_from_slice("\u{feff}".as_bytes());
    }
    let end: &[u8] = if rng.one_in(8) { b"\r\n" } else { b"\n" };
    for _ in 0..=rng.below(5) {
        if rng.one_in(25) {
            bytes.extend_from_slice(b"a\xFFb");
        } else {
            bytes.extend_from_slice(line(rng).as_bytes());
        }
        bytes.extend_from_slice(end);
    }
    fs::write(path, bytes).unwrap();
}

/// Fills `dir`, `depth` below the root, with files, directories, links and ignore files.
fn grow(rng: &mut Rng, tree: &mut Tree, dir: &Path, depth: usize) {
    tree.dirs.push(dir.to_path_buf());
    for (name, one_in) in [(".gitignore", 3), (".swarmignore", 4), (".other", 12)] {
        if rng.one_in(one_in) {
            ignore_file(rng, &dir.join(name));
        }
    }
    if rng.one_in(12) {
        fs::create_dir(dir.join(".git")).unwrap();
        fs::write(dir.join(".git/HEAD"), b"ref").unwrap();
    }
    if rng.one_in(10) {
        fs::create_dir(dir.join(".swarmws")).unwrap();
        fs::write(dir.join(".swarmws/state"), b"{}").unwrap();
    }
    for _ in 0..rng.below(7) {
        let path = dir.join(rng.pick(NAMES));
        if path.symlink_metadata().is_ok() {
            continue;
        }
        match rng.below(20) {
            0..=6 if depth < 3 => {
                fs::create_dir(&path).unwrap();
                grow(rng, tree, &path, depth + 1);
                if rng.one_in(25) {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
                    tree.locked.push(path);
                }
            }
            7..=8 => {
                let target = rng.pick(&["a", "../b", "nowhere", ".", "d.txt", ".."]);
                std::os::unix::fs::symlink(target, &path).unwrap();
            }
            _ => fs::write(&path, b"x").unwrap(),
        }
    }
    let ignore = dir.join(".gitignore");
    if rng.one_in(40) && ignore.is_file() {
        fs::set_permissions(&ignore, fs::Permissions::from_mode(0o000)).unwrap();
        tree.locked.push(ignore);
    }
}

/// How many walks a run compared, and how much they listed.
#[derive(Default)]
struct Walked {
    walks: usize,
    entries: usize,
    errors: usize,
    left_out: usize,
}

/// Grows `trees` random trees and walks each with both, every way SwarmOps walks: from the
/// root, from a directory below it and through a link to it, one entry after the other and on
/// several threads.
fn random_walks(seed: u64, trees: usize) -> Walked {
    let mut rng = Rng(seed);
    let mut walked = Walked::default();
    for _ in 0..trees {
        // 1. The tree, with a link to its root beside it.
        let mut tree = Tree {
            dir: tempfile::tempdir().unwrap(),
            dirs: Vec::new(),
            locked: Vec::new(),
        };
        let root = tree.root();
        fs::create_dir(&root).unwrap();
        grow(&mut rng, &mut tree, &root, 0);
        let link = tree.dir.path().join("link");
        std::os::unix::fs::symlink("root", &link).unwrap();
        let everything = crate_serial(&root, Setup::Bootstrap, "").len();

        // 2. The walks.
        let inside = tree.dirs[rng.below(tree.dirs.len())].clone();
        for from in [root.clone(), inside, link] {
            for setup in [Setup::Scan, Setup::Bootstrap, Setup::TwoNames] {
                let also = ["", "b", "target"][rng.below(3)];
                let want = crate_serial(&from, setup, also);
                let got = shim_serial(&from, setup, also);
                assert_eq!(
                    got,
                    want,
                    "{setup:?} from {}, refusing {also:?}",
                    from.display()
                );
                walked.walks += 1;
                walked.entries += want.len();
                walked.errors += want.iter().filter(|line| line.contains('<')).count();
                if from == root {
                    walked.left_out += everything.saturating_sub(want.len());
                }

                let threads = 1 + rng.below(4);
                let skip = ["", "a", "build"][rng.below(3)];
                let want = crate_parallel(&from, setup, also, threads, skip);
                let got = shim_parallel(&from, setup, also, threads, skip);
                assert_eq!(
                    got,
                    want,
                    "{setup:?} from {} on {threads}, skipping {skip:?}",
                    from.display()
                );
                assert!(
                    want.1 == threads + 1 || want.0.len() == 1,
                    "{} visitors",
                    want.1
                );
                walked.walks += 1;
            }
        }
    }
    walked
}

#[test]
fn random_trees_walk_the_same() {
    let walked = random_walks(0x9E37_79B9_7F4A_7C15, 150);
    assert_eq!(walked.walks, 150 * 18);
    assert!(walked.entries > 10_000, "{} entries", walked.entries);
    assert!(walked.errors > 20, "{} errors", walked.errors);
    assert!(
        walked.left_out > 300,
        "{} entries left out",
        walked.left_out
    );
}

#[test]
#[ignore = "slow: 4 000 trees, 72 000 walks"]
fn many_random_trees_walk_the_same() {
    let walked = random_walks(0x2545_F491_4F6C_DD1D, 4_000);
    assert_eq!(walked.walks, 4_000 * 18);
}

#[test]
fn roots_that_are_no_directory_walk_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    fs::write(at("file"), b"x").unwrap();
    std::os::unix::fs::symlink("file", at("to-file")).unwrap();
    std::os::unix::fs::symlink("nowhere", at("dangling")).unwrap();
    fs::create_dir(at("dir")).unwrap();
    fs::write(at("dir/inside"), b"x").unwrap();
    fs::write(at("dir/.gitignore"), b"{bad\n").unwrap();
    std::os::unix::fs::symlink("dir", at("to-dir")).unwrap();
    fs::create_dir(at("locked")).unwrap();
    fs::set_permissions(at("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    for name in [
        "file",
        "to-file",
        "dangling",
        "missing",
        "dir",
        "to-dir",
        "locked",
        "dir/inside",
    ] {
        for setup in [Setup::Scan, Setup::Bootstrap] {
            let root = at(name);
            assert_eq!(
                shim_serial(&root, setup, ""),
                crate_serial(&root, setup, ""),
                "{name}, {setup:?}"
            );
            assert_eq!(
                shim_parallel(&root, setup, "", 2, ""),
                crate_parallel(&root, setup, "", 2, ""),
                "{name}, {setup:?}, in parallel"
            );
        }
    }
    fs::set_permissions(at("locked"), fs::Permissions::from_mode(0o755)).unwrap();
}

/// Every entry of each walk of `root`, kept past the walk: the crate's and the shim's, the
/// serial walks' in their order and the parallel walks' sorted by path.
macro_rules! kept {
    ($root:expr, $builder:ident, $krate:ident) => {{
        let serial: Vec<_> = ($builder($root, Setup::Bootstrap, "").build())
            .map(Result::unwrap)
            .collect();
        let found = Mutex::new(Vec::new());
        let mut builder = $builder($root, Setup::Bootstrap, "");
        builder.threads(2);
        builder.build_parallel().run(|| {
            Box::new(|step| {
                found.lock().unwrap().push(step.unwrap());
                $krate::WalkState::Continue
            })
        });
        let mut parallel = found.into_inner().unwrap();
        parallel.sort_by(|a, b| a.path().cmp(b.path()));
        (serial, parallel)
    }};
}

#[test]
fn metadata_of_an_entry_that_is_gone_fails_the_same() {
    // 1. A small tree, walked by both in both ways, the entries kept.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir_all(root.join("sub/deeper")).unwrap();
    fs::write(root.join("file"), b"x").unwrap();
    fs::write(root.join("sub/deeper/inner"), b"xy").unwrap();
    std::os::unix::fs::symlink("file", root.join("to-file")).unwrap();
    let (crate_serial, crate_parallel) = kept!(&root, crate_builder, ignore);
    let (shim_serial, shim_parallel) = kept!(&root, shim_builder, mine);
    assert_eq!(crate_serial.len(), 6);

    // 2. While the tree stands, every entry's metadata reads the same.
    let lines = |theirs: &[ignore::DirEntry], ours: &[mine::DirEntry]| {
        let theirs: Vec<String> = theirs.iter().map(crate_line).collect();
        let ours: Vec<String> = ours.iter().map(shim_line).collect();
        (theirs, ours)
    };
    let (theirs, ours) = lines(&crate_serial, &shim_serial);
    assert_eq!(ours, theirs);
    let (theirs, ours) = lines(&crate_parallel, &shim_parallel);
    assert_eq!(ours, theirs);

    // 3. The tree gone: every entry's metadata fails, each walk's in its own words.
    fs::remove_dir_all(&root).unwrap();
    let (theirs, ours) = lines(&crate_serial, &shim_serial);
    assert_eq!(ours, theirs);
    assert!(
        theirs.iter().all(|line| line.contains("NotFound")),
        "{theirs:?}"
    );
    assert!(
        theirs[1].contains("IO error for operation on"),
        "{}",
        theirs[1]
    );
    let (theirs, ours) = lines(&crate_parallel, &shim_parallel);
    assert_eq!(ours, theirs);
    assert!(
        theirs.iter().all(|line| line.contains("NotFound")),
        "{theirs:?}"
    );
    assert!(
        !theirs[1].contains("IO error for operation on"),
        "{}",
        theirs[1]
    );
}

#[test]
fn bad_lines_above_the_root_are_the_walks_first_error() {
    // The crate reads the ignore files above the root whenever it reads .gitignore files, and
    // reports their bad lines though their patterns do not apply: the scan fails on them.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("one/two/root");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("kept"), b"x").unwrap();
    fs::write(dir.path().join(".gitignore"), b"kept\n{a\nb}\n").unwrap();
    fs::write(dir.path().join("one/.swarmignore"), b"kept\n[z-a]\n").unwrap();
    fs::write(dir.path().join("one/two/.gitignore"), b"\\\n").unwrap();
    fs::write(dir.path().join("one/two/.swarmignore"), b"\xFF\n").unwrap();
    for setup in [Setup::Scan, Setup::Bootstrap, Setup::TwoNames] {
        let want = crate_serial(&root, setup, "");
        assert_eq!(shim_serial(&root, setup, ""), want, "{setup:?}");
        assert_eq!(want.iter().filter(|line| line.contains("kept")).count(), 1);
        assert_eq!(
            shim_parallel(&root, setup, "", 3, ""),
            crate_parallel(&root, setup, "", 3, ""),
            "{setup:?}, in parallel"
        );
    }
    assert!(shim_serial(&root, Setup::Scan, "")[0].starts_with("partial["));
}

#[test]
fn a_visitor_that_quits_ends_the_walk() {
    let dir = tempfile::tempdir().unwrap();
    for outer in 0..20 {
        let sub = dir.path().join(format!("d{outer}"));
        fs::create_dir(&sub).unwrap();
        for inner in 0..20 {
            fs::write(sub.join(format!("f{inner}")), b"x").unwrap();
        }
    }
    for threads in [1, 2, 8] {
        let visits = Arc::new(AtomicUsize::new(0));
        let mut builder = shim_builder(dir.path(), Setup::Scan, "");
        builder.threads(threads);
        builder.build_parallel().run(|| {
            let visits = Arc::clone(&visits);
            Box::new(move |_: Result<mine::DirEntry, mine::Error>| {
                if visits.fetch_add(1, Ordering::SeqCst) >= 30 {
                    mine::WalkState::Quit
                } else {
                    mine::WalkState::Continue
                }
            })
        });
        let visits = visits.load(Ordering::SeqCst);
        assert!(
            (31..421).contains(&visits),
            "{visits} visits on {threads} threads"
        );
    }
}

#[test]
fn a_visitor_that_panics_does_not_hang_the_walk() {
    let dir = tempfile::tempdir().unwrap();
    for name in 0..200 {
        fs::write(dir.path().join(format!("f{name}")), b"x").unwrap();
    }
    let walk = std::thread::spawn({
        let root = dir.path().to_path_buf();
        move || {
            let mut builder = shim_builder(&root, Setup::Scan, "");
            builder.threads(4);
            builder.build_parallel().run(|| {
                Box::new(|step| {
                    assert!(
                        step.is_ok_and(|entry| entry.depth() == 0),
                        "the visitor's own panic"
                    );
                    mine::WalkState::Continue
                })
            });
        }
    });
    assert!(walk.join().is_err());
}

#[test]
#[should_panic(expected = "the ignore shim walks only with")]
fn a_walk_with_the_crates_defaults_is_refused() {
    let _: mine::Walk = mine::WalkBuilder::new("/nowhere").build();
}

#[test]
#[should_panic(expected = "only with require_git off")]
fn a_walk_that_needs_a_repository_is_refused() {
    let _: mine::WalkParallel = mine::WalkBuilder::new("/nowhere")
        .standard_filters(false)
        .git_ignore(true)
        .build_parallel();
}
