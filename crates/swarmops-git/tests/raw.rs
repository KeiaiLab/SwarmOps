//! git's commit and tree bytes, parsed and rendered: every object of the fixtures renders back to
//! its own bytes, a commit written otherwise than git writes it parses but renders otherwise, and
//! what the fields cannot hold at all is malformed. A tag's head is parsed, its signature named,
//! and a native tag is one `git mktag` takes.

use std::path::Path;
use std::time::Instant;

use proptest::prelude::*;
use swarmops_git::{
    GitOid, GitSource, GixSource, RawCommit, RawError, RawIdent, RawKind, RawTag, RawTree,
    RawTreeEntry, SignatureKind, SourceError, git_hash, render_tag,
};
use swarmops_process::{Command, Stdio};
use swarmops_testkit::{child, git};

/// The fixtures whose commits git's own bytes do not reproduce, on purpose: their scripts craft
/// commits that the parse can hold only approximately (an ident with two spaces before its `<`,
/// a date git cannot read, a header without a value, no blank line before the message), which
/// the conversion classes `nonstandard`. Every other fixture's commits render back exactly.
const NOT_REPRODUCED: [&str; 1] = ["nonstandard"];

/// The empty tree's id, for the inline commits.
const TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn oid(hex: &str) -> GitOid {
    hex.parse().unwrap_or_else(|error| panic!("{hex}: {error}"))
}

/// `bytes`, printable, for an assertion's message.
fn shown(bytes: &[u8]) -> String {
    bytes.escape_ascii().to_string()
}

/// The ids in their order, each once.
fn each_once(ids: &[GitOid]) -> Vec<GitOid> {
    let mut seen = Vec::new();
    for id in ids {
        if !seen.contains(id) {
            seen.push(*id);
        }
    }
    seen
}

/// A commit from its lines, each ended by a newline, then a blank line and `message`.
fn commit(headers: &[&[u8]], message: &[u8]) -> Vec<u8> {
    let mut raw = Vec::new();
    for header in headers {
        raw.extend_from_slice(header);
        raw.push(b'\n');
    }
    raw.push(b'\n');
    raw.extend_from_slice(message);
    raw
}

fn tree_line() -> Vec<u8> {
    format!("tree {TREE}").into_bytes()
}

#[test]
fn every_fixture_commit_and_tree_renders_back_to_its_bytes() {
    let (mut commits, mut trees) = (0, 0);
    for name in git::names() {
        let fixture = git::fixture(&name);
        let Some(manifest) = &fixture.manifest else {
            continue;
        };
        // A SHA-256 repository's ids are not SHA-1s; the source refuses it before any read.
        if manifest.object_format != "sha1" {
            continue;
        }
        for commit in &manifest.commits {
            let id = oid(&commit.oid);
            assert_eq!(
                git_hash(RawKind::Commit, &commit.raw),
                id,
                "{name}: commit {id}"
            );
            let parsed = RawCommit::parse(&commit.raw)
                .unwrap_or_else(|error| panic!("{name}: commit {id}: {error}"));
            assert_eq!(parsed.tree, oid(&commit.tree), "{name}: commit {id}'s tree");
            // git lists no parent for a shallow clone's oldest commits, whose bytes name theirs:
            // its `shallow` file grafts them away.
            if !manifest.shallow {
                let parents: Vec<GitOid> = commit.parents.iter().map(|p| oid(p)).collect();
                assert_eq!(
                    each_once(&parsed.parents),
                    each_once(&parents),
                    "{name}: commit {id}'s parents"
                );
            }
            if !NOT_REPRODUCED.contains(&name.as_str()) {
                let rendered = parsed.render();
                assert!(
                    rendered == commit.raw,
                    "{name}: commit {id} renders as\n{}\nnot as\n{}",
                    shown(&rendered),
                    shown(&commit.raw)
                );
            }
            commits += 1;
        }
        for (hex, bytes) in &manifest.trees {
            let id = oid(hex);
            assert_eq!(git_hash(RawKind::Tree, bytes), id, "{name}: tree {id}");
            let parsed =
                RawTree::parse(bytes).unwrap_or_else(|error| panic!("{name}: tree {id}: {error}"));
            assert!(
                parsed.render() == *bytes,
                "{name}: tree {id} renders otherwise"
            );
            trees += 1;
        }
    }
    assert!(
        commits > 0 && trees > 0,
        "no fixture commit or tree was read"
    );
}

#[test]
fn a_continuation_line_and_an_encoding_round_trip() {
    let raw = commit(
        &[
            &tree_line(),
            b"author A <a@x> 1700000000 +0000",
            b"committer C <c@x> 1700000060 +0100",
            b"encoding ISO-8859-1",
            b"gpgsig -----BEGIN PGP SIGNATURE-----",
            b" ",
            b" iQEzBAABCAAdFiEE",
            b" -----END PGP SIGNATURE-----",
        ],
        b"caf\xe9\n",
    );
    let parsed = RawCommit::parse(&raw).unwrap();
    assert_eq!(
        parsed.extra_headers,
        vec![
            (b"encoding".to_vec(), b"ISO-8859-1".to_vec()),
            (
                b"gpgsig".to_vec(),
                b"-----BEGIN PGP SIGNATURE-----\n\niQEzBAABCAAdFiEE\n-----END PGP SIGNATURE-----"
                    .to_vec()
            ),
        ]
    );
    assert_eq!(parsed.message, b"caf\xe9\n");
    assert_eq!(parsed.committer.offset_secs, 3600);
    assert_eq!(parsed.render(), raw);
}

#[test]
fn negative_zero_and_a_negative_time_round_trip() {
    // (the ident's date, its seconds, its offset in seconds, whether it is git's `-0000`)
    let dates: [(&str, i64, i32, bool); 6] = [
        ("-1 -0000", -1, 0, true),
        ("-86400 +0000", -86_400, 0, false),
        ("0 +1400", 0, 50_400, false),
        ("1700000000 -1200", 1_700_000_000, -43_200, false),
        ("1700000000 +0530", 1_700_000_000, 19_800, false),
        ("-9223372036854775808 -0001", i64::MIN, -60, false),
    ];
    for (date, secs, offset_secs, negative_zero) in dates {
        let author = format!("author A <a@x> {date}");
        let raw = commit(
            &[
                &tree_line(),
                author.as_bytes(),
                b"committer C <c@x> 1 +0000",
            ],
            b"m\n",
        );
        let parsed = RawCommit::parse(&raw).unwrap();
        let expected = RawIdent::new(
            b"A".to_vec(),
            b"a@x".to_vec(),
            secs,
            offset_secs,
            negative_zero,
        );
        assert_eq!(parsed.author, expected, "{date}");
        assert_eq!(parsed.render(), raw, "{date}");
    }
}

#[test]
fn an_ident_it_cannot_reproduce_parses_but_renders_otherwise() {
    // (the author line, the ident it parses to, the author line it renders)
    let cases: [(&[u8], RawIdent, &[u8]); 5] = [
        (
            b"author A  <a@x> 1 +0000",
            ident(b"A", b"a@x", 1, 0),
            b"author A <a@x> 1 +0000",
        ),
        (
            b"author A <a@x> 1 +05:30",
            ident(b"A", b"a@x", 0, 0),
            b"author A <a@x> 0 +0000",
        ),
        (
            b"author A <a@x>",
            ident(b"A", b"a@x", 0, 0),
            b"author A <a@x> 0 +0000",
        ),
        (
            b"author nobody",
            ident(b"nobody", b"", 0, 0),
            b"author nobody <> 0 +0000",
        ),
        // No `>`: the e-mail runs to the end of the line.
        (
            b"author A <a@x 1 +0000",
            ident(b"A", b"a@x 1 +0000", 0, 0),
            b"author A <a@x 1 +0000> 0 +0000",
        ),
    ];
    for (line, expected, rendered_line) in cases {
        let raw = commit(&[&tree_line(), line, b"committer C <c@x> 1 +0000"], b"m\n");
        let parsed =
            RawCommit::parse(&raw).unwrap_or_else(|error| panic!("{}: {error}", shown(line)));
        assert_eq!(parsed.author, expected, "{}", shown(line));
        let expected_raw = commit(
            &[&tree_line(), rendered_line, b"committer C <c@x> 1 +0000"],
            b"m\n",
        );
        assert_eq!(parsed.render(), expected_raw, "{}", shown(line));
        assert_ne!(parsed.render(), raw, "{}", shown(line));
    }
}

fn ident(name: &[u8], email: &[u8], secs: i64, offset_secs: i32) -> RawIdent {
    RawIdent::new(name.to_vec(), email.to_vec(), secs, offset_secs, false)
}

#[test]
fn a_header_without_a_space_and_a_missing_blank_line_parse_but_render_otherwise() {
    let author: &[u8] = b"author A <a@x> 1 +0000";
    let committer: &[u8] = b"committer C <c@x> 1 +0000";

    // A header line without a space: its key alone, an empty value, rendered with the space.
    let raw = commit(&[&tree_line(), author, committer, b"x-flag"], b"m\n");
    let parsed = RawCommit::parse(&raw).unwrap();
    assert_eq!(parsed.extra_headers, vec![(b"x-flag".to_vec(), Vec::new())]);
    assert_eq!(
        parsed.render(),
        commit(&[&tree_line(), author, committer, b"x-flag "], b"m\n")
    );

    // No blank line: every line a header, an empty message, rendered with the blank line.
    let mut raw = [
        tree_line().as_slice(),
        b"\n",
        author,
        b"\n",
        committer,
        b"\nx-key v\n",
    ]
    .concat();
    let parsed = RawCommit::parse(&raw).unwrap();
    assert_eq!(
        parsed.extra_headers,
        vec![(b"x-key".to_vec(), b"v".to_vec())]
    );
    assert_eq!(parsed.message, b"");
    raw.push(b'\n');
    assert_eq!(parsed.render(), raw);
}

/// Each refusal names its rule (`what`), so that a rule removed is seen even where a later one
/// would refuse the same bytes.
#[test]
fn a_commit_it_cannot_hold_is_malformed() {
    let parent = format!("parent {TREE}");
    let author: &[u8] = b"author A <a@x> 1 +0000";
    let committer: &[u8] = b"committer C <c@x> 1 +0000";
    let not_first = "the first line is not the tree";
    let after_author = "a parent after the author";
    let tree_hex = "a tree id is not 40 hex digits";
    let cases: [(&str, Vec<u8>, &str); 10] = [
        ("no tree", commit(&[author, committer], b"m\n"), not_first),
        (
            "the tree not first",
            commit(
                &[parent.as_bytes(), &tree_line(), author, committer],
                b"m\n",
            ),
            not_first,
        ),
        (
            "a parent after the author",
            commit(
                &[&tree_line(), author, parent.as_bytes(), committer],
                b"m\n",
            ),
            after_author,
        ),
        (
            "a parent after the committer",
            commit(
                &[&tree_line(), author, committer, parent.as_bytes()],
                b"m\n",
            ),
            after_author,
        ),
        (
            "a 39-digit tree id",
            commit(&[&tree_line()[..44], author, committer], b"m\n"),
            tree_hex,
        ),
        (
            "a tree id that is not hex",
            commit(
                &[
                    b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee490g",
                    author,
                    committer,
                ],
                b"m\n",
            ),
            tree_hex,
        ),
        (
            "a parent id that is not hex",
            commit(
                &[
                    &tree_line(),
                    b"parent 4b825dc642cb6eb9a060e54bf8d69288fbee490g",
                    author,
                    committer,
                ],
                b"m\n",
            ),
            "a parent id is not 40 hex digits",
        ),
        (
            "no author",
            commit(&[&tree_line(), committer], b"m\n"),
            "no author after the tree and the parents",
        ),
        (
            "no committer",
            commit(&[&tree_line(), author], b"m\n"),
            "no committer after the author",
        ),
        ("nothing", Vec::new(), not_first),
    ];
    for (case, raw, what) in cases {
        assert_eq!(
            RawCommit::parse(&raw),
            Err(RawError::Malformed { what }),
            "{case}"
        );
    }
}

#[test]
fn tree_modes_and_order_are_kept_as_stored() {
    let (b, a) = ([0xbb; 20], [0xaa; 20]);
    let raw = [&b"100664 b\0"[..], &b, b"040000 a\0", &a].concat();
    let parsed = RawTree::parse(&raw).unwrap();
    assert_eq!(
        parsed.entries,
        vec![
            RawTreeEntry::new(b"100664".to_vec(), b"b".to_vec(), GitOid::new(b)),
            RawTreeEntry::new(b"040000".to_vec(), b"a".to_vec(), GitOid::new(a)),
        ]
    );
    assert_eq!(parsed.render(), raw);
}

#[test]
fn a_tree_it_cannot_read_is_malformed() {
    let id = [0x11; 20];
    let cases: [(&str, Vec<u8>); 5] = [
        ("no NUL after the name", b"100644 a".to_vec()),
        ("an id cut short", [&b"100644 a\0"[..], &id[..19]].concat()),
        (
            "a mode that is not octal",
            [&b"100844 a\0"[..], &id].concat(),
        ),
        ("an empty mode", [&b" a\0"[..], &id].concat()),
        ("no space after the mode", [&b"100644\0"[..], &id].concat()),
    ];
    for (case, raw) in cases {
        assert!(
            matches!(RawTree::parse(&raw), Err(RawError::Malformed { .. })),
            "{case}: {:?}",
            RawTree::parse(&raw)
        );
    }
}

/// An ident whose parse gives it back: a name or e-mail of any bytes but `<`, `>` and a newline,
/// the name not ending in the white space git's ident parse trims; any time; an offset of whole
/// minutes up to `±9959`, and `-0000` only at offset zero.
fn arb_ident() -> impl Strategy<Value = RawIdent> {
    let text = || {
        proptest::collection::vec(any::<u8>(), 0..12).prop_map(|bytes| {
            bytes
                .into_iter()
                .filter(|b| !b"<>\n".contains(b))
                .collect::<Vec<u8>>()
        })
    };
    (
        text().prop_filter("a name git's parse keeps", |name: &Vec<u8>| {
            !name.last().is_some_and(|b| b" \t\r".contains(b))
        }),
        text(),
        any::<i64>(),
        (any::<bool>(), 0..100_i32, 0..60_i32),
        any::<bool>(),
    )
        .prop_map(
            |(name, email, secs, (west, hours, minutes), negative_zero)| {
                let offset_secs = (hours * 3600 + minutes * 60) * if west { -1 } else { 1 };
                RawIdent::new(
                    name,
                    email,
                    secs,
                    offset_secs,
                    negative_zero && offset_secs == 0,
                )
            },
        )
}

/// A header the parse gives back: a key of lowercase letters, digits and dashes that is not
/// `parent`, and a value of any bytes, newlines included (continuation lines).
fn arb_header() -> impl Strategy<Value = (Vec<u8>, Vec<u8>)> {
    (
        "[a-z][a-z0-9-]{0,10}".prop_filter("not a parent", |key| key != "parent"),
        proptest::collection::vec(any::<u8>(), 0..40),
    )
        .prop_map(|(key, value)| (key.into_bytes(), value))
}

fn arb_oid() -> impl Strategy<Value = GitOid> {
    any::<[u8; 20]>().prop_map(GitOid::new)
}

proptest! {
    #[test]
    fn rendered_commits_parse_back_unchanged(
        tree in arb_oid(),
        parents in proptest::collection::vec(arb_oid(), 0..4),
        author in arb_ident(),
        committer in arb_ident(),
        extra_headers in proptest::collection::vec(arb_header(), 0..5),
        message in proptest::collection::vec(any::<u8>(), 0..60),
    ) {
        let commit = RawCommit::new(tree, parents, author, committer, extra_headers, message);
        prop_assert_eq!(RawCommit::parse(&commit.render()), Ok(commit));
    }

    #[test]
    fn rendered_trees_parse_back_unchanged(
        entries in proptest::collection::vec(
            ("[0-7]{1,7}", proptest::collection::vec(any::<u8>(), 0..12), arb_oid()),
            0..6,
        ),
    ) {
        let tree = RawTree::new(
            entries
                .into_iter()
                .map(|(mode, name, oid)| {
                    RawTreeEntry::new(
                        mode.into_bytes(),
                        name.into_iter().filter(|&b| b != 0).collect(),
                        oid,
                    )
                })
                .collect(),
        );
        prop_assert_eq!(RawTree::parse(&tree.render()), Ok(tree));
    }

    #[test]
    fn any_bytes_that_parse_as_a_tree_render_back_and_no_bytes_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..200),
    ) {
        if let Ok(tree) = RawTree::parse(&bytes) {
            prop_assert_eq!(tree.render(), bytes.clone());
        }
        let _ = RawCommit::parse(&bytes);
    }
}

/// A tag of `object`'s `kind`, named `name`, by `tagger` (none when empty), its message `message`.
fn tag(object: &str, kind: &str, name: &str, tagger: &str, message: &[u8]) -> Vec<u8> {
    let mut raw = format!("object {object}\ntype {kind}\ntag {name}\n").into_bytes();
    if !tagger.is_empty() {
        raw.extend_from_slice(format!("tagger {tagger}\n").as_bytes());
    }
    raw.push(b'\n');
    raw.extend_from_slice(message);
    raw
}

/// The commit every inline tag names.
const COMMIT: &str = "1111111111111111111111111111111111111111";

/// The tagger of the inline tags.
const TAGGER: &str = "T <t@x> 1700000000 +0100";

/// A PGP signature block, as `git tag -s` appends it to the message.
const PGP_BLOCK: &[u8] = b"-----BEGIN PGP SIGNATURE-----\n\niQEz\n-----END PGP SIGNATURE-----\n";

/// An SSH signature block, as `git tag -s` with `gpg.format=ssh` appends it.
const SSH_BLOCK: &[u8] = b"-----BEGIN SSH SIGNATURE-----\nU1NIU0lH\n-----END SSH SIGNATURE-----\n";

#[test]
fn a_tag_parses_its_head() {
    let raw = tag(COMMIT, "commit", "v1", TAGGER, b"release\n");
    let parsed = RawTag::parse(&raw).unwrap();
    assert_eq!(parsed.object(), oid(COMMIT));
    assert_eq!(parsed.kind(), RawKind::Commit);
    assert_eq!(parsed.name(), b"v1");
    assert_eq!(
        parsed.tagger(),
        Some(&RawIdent::new(
            b"T".to_vec(),
            b"t@x".to_vec(),
            1_700_000_000,
            3600,
            false
        ))
    );
    assert_eq!(RawTag::signature(&raw), None);
}

#[test]
fn a_tag_without_a_tagger_parses() {
    // git's oldest tags carry no tagger line.
    let raw = tag(COMMIT, "commit", "v2.6.11", "", b"old\n");
    let parsed = RawTag::parse(&raw).unwrap();
    assert_eq!(parsed.name(), b"v2.6.11");
    assert_eq!(parsed.tagger(), None);
}

#[test]
fn a_tag_with_an_unknown_header_parses() {
    // A header the parse does not know, multi-line or not, after the tagger or in its place.
    let header: &[u8] = b"x-custom some value\nmergetag a\n b\n";
    for tagger in [TAGGER, ""] {
        let mut raw = tag(COMMIT, "commit", "v1", tagger, b"m\n");
        let head_end = raw.windows(2).position(|pair| pair == b"\n\n").unwrap() + 1;
        raw.splice(head_end..head_end, header.iter().copied());
        let parsed = RawTag::parse(&raw).unwrap_or_else(|error| panic!("{tagger:?}: {error}"));
        assert_eq!(parsed.object(), oid(COMMIT), "{tagger:?}");
        assert_eq!(parsed.name(), b"v1", "{tagger:?}");
        assert_eq!(parsed.tagger().is_some(), !tagger.is_empty(), "{tagger:?}");
    }
}

#[test]
fn a_signed_tag_names_its_signature() {
    // A block in the message, as git appends it.
    let pgp = tag(
        COMMIT,
        "commit",
        "v1",
        TAGGER,
        &[b"m\n", PGP_BLOCK].concat(),
    );
    assert_eq!(RawTag::signature(&pgp), Some(SignatureKind::Pgp));
    let ssh = tag(
        COMMIT,
        "commit",
        "v1",
        TAGGER,
        &[b"m\n", SSH_BLOCK].concat(),
    );
    assert_eq!(RawTag::signature(&ssh), Some(SignatureKind::Ssh));
    let x509 = tag(
        COMMIT,
        "commit",
        "v1",
        TAGGER,
        b"m\n-----BEGIN SIGNED MESSAGE-----\nMIAG\n-----END SIGNED MESSAGE-----\n",
    );
    assert_eq!(RawTag::signature(&x509), Some(SignatureKind::X509));

    // A `gpgsig-sha256` header, as literal bytes (`git mktag` 2.39.5 may refuse it).
    let mut header = b"gpgsig-sha256 ".to_vec();
    for (at, line) in PGP_BLOCK
        .trim_ascii_end()
        .split(|&byte| byte == b'\n')
        .enumerate()
    {
        if at > 0 {
            header.extend_from_slice(b"\n ");
        }
        header.extend_from_slice(line);
    }
    header.push(b'\n');
    let mut raw = tag(COMMIT, "commit", "v1", TAGGER, b"m\n");
    let head_end = raw.windows(2).position(|pair| pair == b"\n\n").unwrap() + 1;
    raw.splice(head_end..head_end, header);
    assert!(RawTag::parse(&raw).is_ok());
    assert_eq!(RawTag::signature(&raw), Some(SignatureKind::Pgp));

    // A marker inside a line is no signature.
    let quoted = tag(
        COMMIT,
        "commit",
        "v1",
        TAGGER,
        b"see > -----BEGIN PGP SIGNATURE-----\n",
    );
    assert_eq!(RawTag::signature(&quoted), None);
}

#[test]
fn a_tag_of_a_tag_names_its_kind() {
    for (name, kind) in [
        ("commit", RawKind::Commit),
        ("tag", RawKind::Tag),
        ("tree", RawKind::Tree),
        ("blob", RawKind::Blob),
    ] {
        let parsed = RawTag::parse(&tag(COMMIT, name, "v1", TAGGER, b"m\n")).unwrap();
        assert_eq!(parsed.kind(), kind, "{name}");
    }
}

#[test]
fn a_malformed_tag_is_refused() {
    let object = format!("object {COMMIT}\n");
    let kind = "type commit\n";
    let name = "tag v1\n";
    let cases: [(&str, Vec<u8>); 7] = [
        ("no object", format!("{kind}{name}\nm\n").into_bytes()),
        (
            "bad hex",
            format!("object {}g\n{kind}{name}\nm\n", &COMMIT[..39]).into_bytes(),
        ),
        (
            "a 39-digit object",
            format!("object {}\n{kind}{name}\nm\n", &COMMIT[..39]).into_bytes(),
        ),
        (
            "unknown type",
            format!("{object}type branch\n{name}\nm\n").into_bytes(),
        ),
        ("no tag line", format!("{object}{kind}\nm\n").into_bytes()),
        (
            "no blank line",
            format!("{object}{kind}{name}tagger {TAGGER}\n").into_bytes(),
        ),
        ("nothing", Vec::new()),
    ];
    for (case, raw) in cases {
        assert!(
            matches!(RawTag::parse(&raw), Err(RawError::Malformed { .. })),
            "{case}: {:?}",
            RawTag::parse(&raw)
        );
    }

    // The peel refuses such a tag: its first line names a commit, but it has no `tag` line.
    let repo = git::empty_repository();
    let commit = loose(
        &repo.dir,
        RawKind::Commit,
        &commit(
            &[
                &tree_line(),
                b"author A <a@x> 1 +0000",
                b"committer C <c@x> 1 +0000",
            ],
            b"m\n",
        ),
    );
    let bad = loose(
        &repo.dir,
        RawKind::Tag,
        format!("object {commit}\n{kind}\nm\n").as_bytes(),
    );
    std::fs::write(repo.dir.join("refs/tags/bad"), format!("{bad}\n")).unwrap();
    let source = GixSource::open(&repo.dir).unwrap();
    assert!(
        matches!(
            source.resolve("refs/tags/bad"),
            Err(SourceError::Corrupt { oid, .. }) if oid == bad
        ),
        "{:?}",
        source.resolve("refs/tags/bad")
    );
}

#[test]
fn a_native_tag_is_what_git_mktag_takes() {
    let repo = git::empty_repository();
    let commit = loose(
        &repo.dir,
        RawKind::Commit,
        &commit(
            &[
                &tree_line(),
                b"author A <a@x> 1 +0000",
                b"committer C <c@x> 1 +0000",
            ],
            b"m\n",
        ),
    );
    let tagger = RawIdent::new(
        b"agent".to_vec(),
        b"inst@fam.swarmops.local".to_vec(),
        1_700_000_000,
        0,
        false,
    );
    for message in [&b"release one"[..], b"release\n\nbody\n", b""] {
        let bytes = render_tag("v1", commit, &tagger, message);
        let parsed = RawTag::parse(&bytes).unwrap();
        assert_eq!(parsed.object(), commit);
        assert_eq!(parsed.name(), b"v1");
        assert_eq!(parsed.tagger(), Some(&tagger));
        let printed = mktag(&repo.dir, &bytes);
        assert_eq!(
            printed,
            git_hash(RawKind::Tag, &bytes).to_string(),
            "{}",
            shown(&bytes)
        );
    }
}

/// Writes `content` into the git directory `repo` as a loose object of `kind`: its id.
fn loose(repo: &Path, kind: RawKind, content: &[u8]) -> GitOid {
    let id = git_hash(kind, content);
    let mut bytes = format!("{kind} {}\0", content.len()).into_bytes();
    bytes.extend_from_slice(content);
    git::write_loose_object(repo, &id.to_string(), &bytes);
    id
}

/// What `git mktag` prints, trimmed, for the tag `bytes` in the git directory `repo`, by the git
/// `SWARMOPS_GIT` names (else `git` on `PATH`), without any configuration.
fn mktag(repo: &Path, bytes: &[u8]) -> String {
    let input = repo.join("mktag-input");
    std::fs::write(&input, bytes).unwrap();
    let program = std::env::var_os(git::GIT_ENV).unwrap_or_else(|| "git".into());
    let child = Command::new(program)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("LC_ALL", "C")
        .arg("--git-dir")
        .arg(repo)
        .arg("mktag")
        .stdin(std::fs::File::open(&input).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git mktag");
    let output = child::Child::adopt(child).wait(Instant::now() + child::CHILD_TIMEOUT);
    assert!(output.status.success(), "git mktag: {output:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8")
        .trim()
        .to_owned()
}
