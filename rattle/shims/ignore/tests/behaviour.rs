//! What SwarmOps relies on from `ignore`, said with the crate's name alone: the same file runs
//! over the `ignore` crate under Cargo and over the shim (`rattle/shims/ignore`) under Rattle.
//! The comparison of the two on random lines and trees is Cargo's
//! (`crates/swarmops-ws/tests/shim_ignore.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ignore::gitignore::GitignoreBuilder;
use ignore::{WalkBuilder, WalkState};

/// A directory of the test's own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ignore-shim-{}-{name}", std::process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(&dir).unwrap())
    }

    /// Writes `text` to the file `rel`, making the directories above it.
    fn file(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The walker the workspaces' scan sets up.
fn scan(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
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
    let top = root.to_path_buf();
    builder.filter_entry(move |entry| {
        let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
        let state = entry.path().parent() == Some(&top) && entry.file_name() == ".swarmws";
        !(state || (is_dir && entry.file_name() == ".git"))
    });
    builder
}

/// A path below `root`, with its kind.
fn listed(root: &Path, entry: &ignore::DirEntry) -> String {
    let rel = entry.path().strip_prefix(root).unwrap();
    let kind = match entry.file_type() {
        Some(kind) if kind.is_dir() => "dir",
        Some(kind) if kind.is_symlink() => "link",
        Some(kind) if kind.is_file() => "file",
        _ => "other",
    };
    format!("{kind} {}", rel.display())
}

/// The tree the walks below list.
fn tree(name: &str) -> Scratch {
    let scratch = Scratch::new(name);
    scratch.file(
        ".gitignore",
        "*.log\n/build/\n!keep.log\ndocs/**/draft\n# a comment\n\n",
    );
    scratch.file(".swarmignore", "secret\n!build/\n");
    scratch.file(".hidden", "");
    scratch.file("a.log", "");
    scratch.file("keep.log", "");
    scratch.file("secret", "");
    scratch.file("build/out", "");
    scratch.file("src/main.rs", "");
    scratch.file("src/b.log", "");
    scratch.file("src/.gitignore", "!b.log\n/gen\n");
    scratch.file("src/gen/x", "");
    scratch.file("src/deep/gen/x", "");
    scratch.file("docs/draft", "");
    scratch.file("docs/v1/draft", "");
    scratch.file("docs/v1/final", "");
    scratch.file(".git/HEAD", "");
    scratch.file("sub/.git/HEAD", "");
    scratch.file("sub/tracked", "");
    scratch.file(".swarmws/state", "");
    scratch.file("sub/.swarmws/state", "");
    std::os::unix::fs::symlink("src", scratch.0.join("to-src")).unwrap();
    std::os::unix::fs::symlink("nowhere", scratch.0.join("dangling")).unwrap();
    scratch
}

/// What a scan of [`tree`] lists: `.swarmignore` wins over `.gitignore`, a nearer file over a
/// farther one, and the filter leaves out `.git` and the root's `.swarmws`.
const LISTED: &[&str] = &[
    "dir ",
    "dir build",
    "dir docs",
    "dir docs/v1",
    "dir src",
    "dir src/deep",
    "dir src/deep/gen",
    "dir sub",
    "dir sub/.swarmws",
    "file .gitignore",
    "file .hidden",
    "file .swarmignore",
    "file build/out",
    "file docs/v1/final",
    "file keep.log",
    "file src/.gitignore",
    "file src/b.log",
    "file src/deep/gen/x",
    "file src/main.rs",
    "file sub/.swarmws/state",
    "file sub/tracked",
    "link dangling",
    "link to-src",
];

#[test]
fn a_scan_lists_what_no_ignore_file_names() {
    let scratch = tree("serial");
    let mut seen: Vec<String> = scan(&scratch.0)
        .build()
        .map(|entry| listed(&scratch.0, &entry.unwrap()))
        .collect();
    assert_eq!(seen[0], "dir ", "the root comes first");
    seen.sort();
    assert_eq!(seen, LISTED);
}

#[test]
fn a_directory_comes_before_what_is_in_it() {
    let scratch = tree("order");
    let seen: Vec<String> = scan(&scratch.0)
        .build()
        .map(|entry| listed(&scratch.0, &entry.unwrap()))
        .collect();
    let at = |line: &str| seen.iter().position(|seen| seen == line).unwrap();
    assert!(at("dir src") < at("file src/main.rs"));
    assert!(at("dir src/deep") < at("dir src/deep/gen"));
    assert!(at("dir src/deep/gen") < at("file src/deep/gen/x"));
}

#[test]
fn a_parallel_scan_lists_the_same() {
    let scratch = tree("parallel");
    for threads in [0, 1, 2, 5] {
        let seen = Mutex::new(Vec::new());
        let visitors = AtomicUsize::new(0);
        let mut builder = scan(&scratch.0);
        builder.threads(threads);
        builder.build_parallel().run(|| {
            visitors.fetch_add(1, Ordering::Relaxed);
            Box::new(|entry| {
                let line = listed(&scratch.0, &entry.unwrap());
                seen.lock().unwrap().push(line);
                WalkState::Continue
            })
        });
        let mut seen = seen.into_inner().unwrap();
        seen.sort();
        assert_eq!(seen, LISTED, "on {threads} threads");
        if threads > 0 {
            assert_eq!(visitors.into_inner(), threads + 1);
        }
    }
}

#[test]
fn a_skipped_directory_is_listed_and_not_entered() {
    let scratch = tree("skip");
    let seen = Mutex::new(Vec::new());
    scan(&scratch.0).build_parallel().run(|| {
        Box::new(|entry| {
            let line = listed(&scratch.0, &entry.unwrap());
            let skip = line == "dir src";
            seen.lock().unwrap().push(line);
            if skip {
                WalkState::Skip
            } else {
                WalkState::Continue
            }
        })
    });
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    let want: Vec<&str> = (LISTED.iter().copied())
        .filter(|line| !line.contains(" src/"))
        .collect();
    assert_eq!(seen, want);
}

#[test]
fn a_quit_ends_a_parallel_scan() {
    let scratch = Scratch::new("quit");
    for outer in 0..20 {
        for inner in 0..20 {
            scratch.file(&format!("d{outer}/f{inner}"), "");
        }
    }
    let visits = AtomicUsize::new(0);
    let mut builder = scan(&scratch.0);
    builder.threads(4);
    builder.build_parallel().run(|| {
        Box::new(|_| {
            if visits.fetch_add(1, Ordering::SeqCst) >= 30 {
                WalkState::Quit
            } else {
                WalkState::Continue
            }
        })
    });
    let visits = visits.into_inner();
    assert!((31..421).contains(&visits), "{visits} visits");
}

#[test]
fn a_walk_with_no_filter_of_its_own_lists_everything() {
    // The bootstrap's walker: no ignore file read.
    let scratch = tree("all");
    let mut builder = WalkBuilder::new(&scratch.0);
    builder
        .standard_filters(false)
        .hidden(false)
        .parents(false)
        .follow_links(false);
    let seen: Vec<String> = builder
        .build()
        .map(|entry| listed(&scratch.0, &entry.unwrap()))
        .collect();
    assert_eq!(seen.len(), 35, "{seen:?}");
    for line in [
        "file a.log",
        "file secret",
        "file src/gen/x",
        "file .git/HEAD",
    ] {
        assert!(seen.iter().any(|seen| seen == line), "{line}");
    }
}

/// Every entry a parallel scan of `root` lists, in no order.
fn found_in_parallel(root: &Path) -> Vec<ignore::DirEntry> {
    let found = Mutex::new(Vec::new());
    scan(root).build_parallel().run(|| {
        Box::new(|entry| {
            found.lock().unwrap().push(entry.unwrap());
            WalkState::Continue
        })
    });
    found.into_inner().unwrap()
}

#[test]
fn an_entrys_metadata_is_its_own_and_an_error_once_it_is_gone() {
    // 1. A file of five bytes and a link to it, found by both walks.
    let scratch = Scratch::new("metadata");
    scratch.file("five", "12345");
    std::os::unix::fs::symlink("five", scratch.0.join("to-five")).unwrap();
    let serial: Vec<_> = scan(&scratch.0).build().map(Result::unwrap).collect();
    let walks = [serial, found_in_parallel(&scratch.0)];

    // 2. Each entry's metadata is that of its own path: a link's is the link's.
    for entries in &walks {
        assert_eq!(entries.len(), 3);
        for entry in entries {
            let meta = entry.metadata().unwrap();
            if entry.file_name() == "five" {
                assert!(meta.is_file());
                assert_eq!(meta.len(), 5);
            } else if entry.file_name() == "to-five" {
                assert!(meta.file_type().is_symlink());
            } else {
                assert!(meta.is_dir());
            }
        }
    }

    // 3. A root that is a link to a file: the serial walk reads the file's, the parallel walk
    //    the link's.
    let link = scratch.0.join("to-five");
    let root = scan(&link).build().next().unwrap().unwrap();
    assert_eq!(root.metadata().unwrap().len(), 5);
    let roots = found_in_parallel(&link);
    assert_eq!(roots.len(), 1);
    assert!(roots[0].metadata().unwrap().file_type().is_symlink());

    // 4. The file gone: an error at the entry's depth that names its path.
    let gone = scratch.0.join("five");
    fs::remove_file(&gone).unwrap();
    for entries in &walks {
        let entry = entries.iter().find(|entry| entry.file_name() == "five");
        let error = entry.unwrap().metadata().unwrap_err();
        let ignore::Error::WithPath { path, err } = &error else {
            panic!("no path: {error:?}");
        };
        assert_eq!(*path, gone);
        assert!(matches!(**err, ignore::Error::WithDepth { depth: 1, .. }));
        let io = error.io_error().unwrap();
        assert_eq!(io.kind(), std::io::ErrorKind::NotFound);
        assert!(
            error
                .to_string()
                .starts_with(&format!("{}: ", gone.display()))
        );
    }
}

#[test]
fn a_missing_root_is_an_error_that_names_it() {
    let scratch = Scratch::new("missing");
    let root = scratch.0.join("gone");
    let steps: Vec<_> = scan(&root).build().collect();
    assert_eq!(steps.len(), 1);
    let error = steps[0].as_ref().unwrap_err();
    assert!(matches!(error, ignore::Error::WithPath { path, .. } if *path == root));
    let io = error.io_error().unwrap();
    assert_eq!(io.kind(), std::io::ErrorKind::NotFound);

    let errors = Mutex::new(Vec::new());
    scan(&root).build_parallel().run(|| {
        Box::new(|entry| {
            let error = entry.unwrap_err();
            let kind = error.io_error().map(std::io::Error::kind);
            errors.lock().unwrap().push((error.to_string(), kind));
            WalkState::Continue
        })
    });
    let errors = errors.into_inner().unwrap();
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].0.starts_with(&format!("{}: ", root.display())),
        "{}",
        errors[0].0
    );
    assert_eq!(errors[0].1, Some(std::io::ErrorKind::NotFound));
}

#[test]
fn a_bad_line_above_the_root_is_the_scans_first_error() {
    let scratch = Scratch::new("above");
    scratch.file(".gitignore", "fine\n{bad\n");
    scratch.file("root/fine", "");
    let root = scratch.0.join("root");
    let steps: Vec<_> = scan(&root).build().collect();
    let error = steps[0].as_ref().unwrap_err();
    let ignore_file = scratch.0.join(".gitignore");
    assert_eq!(
        error.to_string(),
        format!(
            "{}: line 2: error parsing glob '{{bad': unclosed alternate group; missing '}}' \
             (maybe escape '{{' with '[{{]'?)",
            ignore_file.display()
        )
    );
    assert!(error.io_error().is_none());
    assert!(matches!(error, ignore::Error::WithPath { path, .. } if *path == ignore_file));
    // The line's file is above the root, and its other lines do not apply.
    let seen: Vec<String> = (steps[1..].iter())
        .map(|entry| listed(&root, entry.as_ref().unwrap()))
        .collect();
    assert_eq!(seen, ["dir ", "file fine"]);
}

/// A matcher's answer, without its pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    Ignored,
    Kept,
    Nothing,
}

/// Lines of one ignore file, a path below it, whether the path is a directory, and what the
/// lines say of it or of a directory above it: the cases of git's documentation.
const DOCUMENTED: &[(&[&str], &str, bool, Says)] = &[
    (&["", "# comment"], "# comment", false, Says::Nothing),
    (&["\\#name"], "#name", false, Says::Ignored),
    (&["name   "], "name", false, Says::Ignored),
    (&["name\\ "], "name ", false, Says::Ignored),
    (&["*.a", "!lib.a"], "foo.a", false, Says::Ignored),
    (&["*.a", "!lib.a"], "lib.a", false, Says::Kept),
    (
        &["\\!important!.txt"],
        "!important!.txt",
        false,
        Says::Ignored,
    ),
    (&["hello.*"], "a/hello.java", false, Says::Ignored),
    (&["/hello.*"], "hello.c", false, Says::Ignored),
    (&["/hello.*"], "a/hello.java", false, Says::Nothing),
    (&["doc/frotz"], "doc/frotz", false, Says::Ignored),
    (&["doc/frotz"], "a/doc/frotz", false, Says::Nothing),
    (&["foo/"], "foo", true, Says::Ignored),
    (&["foo/"], "foo", false, Says::Nothing),
    (&["foo/"], "foo/under", false, Says::Ignored),
    (&["frotz/"], "a/frotz", true, Says::Ignored),
    (&["doc/frotz/"], "a/doc/frotz", true, Says::Nothing),
    (&["foo/*"], "foo/test.json", false, Says::Ignored),
    (&["a?c"], "abc", false, Says::Ignored),
    (&["a?c"], "a/c", false, Says::Nothing),
    (&["[a-zA-Z].txt"], "Q.txt", false, Says::Ignored),
    (&["[a-zA-Z].txt"], "1.txt", false, Says::Nothing),
    (&["**/foo"], "a/b/foo", true, Says::Ignored),
    (&["**/foo/bar"], "x/foo/bar", false, Says::Ignored),
    (&["**/foo/bar"], "foo/x/bar", false, Says::Nothing),
    (&["abc/**"], "abc/x/y", false, Says::Ignored),
    (&["abc/**"], "abc", true, Says::Nothing),
    (&["a/**/b"], "a/b", false, Says::Ignored),
    (&["a/**/b"], "a/x/y/b", false, Says::Ignored),
    (&["a/**/b"], "x/a/b", false, Says::Nothing),
    (&["a**b"], "a/b", false, Says::Nothing),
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
        "foo/bar/deep",
        false,
        Says::Kept,
    ),
    (&["*.[oa]"], "lib.A", false, Says::Nothing),
    // Where the crate is not git: braces are an alternation.
    (&["*.{o,a}"], "lib.a", false, Says::Ignored),
];

#[test]
fn lines_say_what_gits_documentation_says() {
    for &(lines, path, is_dir, says) in DOCUMENTED {
        let mut builder = GitignoreBuilder::new("/r/t");
        for line in lines {
            builder.add_line(None, line).unwrap();
        }
        let matcher = builder.build().unwrap();
        let said = matcher.matched_path_or_any_parents(path, is_dir);
        let said = if said.is_ignore() {
            Says::Ignored
        } else if said.is_whitelist() {
            Says::Kept
        } else {
            Says::Nothing
        };
        assert_eq!(said, says, "{lines:?}: {path:?}, a directory: {is_dir}");
    }
}

#[test]
fn a_line_that_is_no_pattern_is_refused_in_the_crates_words() {
    let refused: &[(&str, &str)] = &[
        (
            "{a",
            "error parsing glob '{a': unclosed alternate group; missing '}' (maybe escape '{' \
             with '[{]'?)",
        ),
        (
            "a}",
            "error parsing glob 'a}': unopened alternate group; missing '{' (maybe escape '}' \
             with '[}]'?)",
        ),
        (
            "[z-a]",
            "error parsing glob '[z-a]': invalid range; 'z' > 'a'",
        ),
        ("a\\", "error parsing glob 'a\\': dangling '\\'"),
    ];
    for (line, text) in refused {
        let mut builder = GitignoreBuilder::new("/r/t");
        let error = builder.add_line(None, line).map(|_| ()).unwrap_err();
        assert_eq!(error.to_string(), *text);
        assert!(matches!(&error, ignore::Error::Glob { glob: Some(glob), .. } if glob == line));
    }
    // An unclosed class is a literal bracket.
    let mut builder = GitignoreBuilder::new("/r/t");
    builder.add_line(None, "a[b").unwrap();
    assert!(builder.build().unwrap().matched("x/a[b", false).is_ignore());
}
