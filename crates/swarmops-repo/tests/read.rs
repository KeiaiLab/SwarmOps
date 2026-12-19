//! Reading a repository without a checkout: files and directories at a revision, revisions
//! resolved from refs, ids and prefixes with `~N`, the first-parent log, and refs moved
//! through the repository. Also the store's lifecycle: `create` (which resumes after a crash
//! at any of its filesystem calls, `FORMAT` written last), `open` and `info`.
//!
//! Every test owns a fresh store (`tempfile::tempdir()`). The crash sweep runs this test
//! binary again as its children (selected by [`CHILD_ROOT`]).

use std::fs;
#[cfg(feature = "test-hooks")]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(feature = "test-hooks")]
use std::thread;

use swarmops_core::{ChangesetId, EntryKind, LeafKind, ObjectId, ObjectKind, hash_object};
use swarmops_repo::{CasOutcome, CasResult, Depth, LocalRepo, RefState, RepoError, RepoInfo};
use swarmops_store::utf8_path;
#[cfg(feature = "test-hooks")]
use swarmops_store::{CRASH_AT_ENV, ORDER_CHECK_ENV, RealFs};
use swarmops_store::{ChangesetMeta, MetaStore, Recovered, StoreError, StoreFormat};
#[cfg(feature = "test-hooks")]
use swarmops_testkit::child::{SIGABRT, run, this_test};
#[cfg(feature = "test-hooks")]
use swarmops_testkit::faults::checked;
use swarmops_testkit::fs::{NoSyncFs, RecordingFs};
use swarmops_testkit::repo::{blob, commit, new_repo, new_repo_as, path, put, put_as, request};
use swarmops_testkit::store::layout_of;
#[cfg(feature = "test-hooks")]
use swarmops_testkit::test_name;

/// Set only in the children of the crash sweep: the store root.
#[cfg(feature = "test-hooks")]
const CHILD_ROOT: &str = "SWARMOPS_TEST_REPO_READ_CHILD_ROOT";

fn unknown_id() -> ChangesetId {
    ChangesetId::new(hash_object(ObjectKind::Changeset, b"never committed"))
}

/// The names, kinds and ids of directory `dir`'s entries at changeset `id`.
fn listing(
    repo: &LocalRepo,
    id: ChangesetId,
    dir: Option<&str>,
) -> Option<Vec<(String, EntryKind, ObjectId)>> {
    let dir = dir.map(path);
    repo.list_tree(id, dir.as_ref()).unwrap().map(|entries| {
        entries
            .into_iter()
            .map(|e| (e.name, e.target.kind(), e.target.id()))
            .collect()
    })
}

#[track_caller]
fn assert_not_found<T: std::fmt::Debug>(got: Result<T, RepoError>, what: &str) {
    match got {
        Err(RepoError::NotFound(missing)) => assert_eq!(missing, what),
        other => panic!("expected NotFound({what:?}), got {other:?}"),
    }
}

#[test]
fn read_blob_at_and_list_tree_without_checkout() {
    let (_dir, root, repo) = new_repo();
    let script = b"#!/bin/sh\necho hi\n";
    let id = commit(
        &repo,
        &[],
        vec![
            put("README.md", b"# demo\n"),
            put_as("bin/run", LeafKind::Exec, script),
            put_as("bin/link", LeafKind::Symlink, b"run"),
            put("src/lib.rs", b"pub fn f() {}\n"),
        ],
    );

    // Each file with its kind, its blob's id and its bytes, read from the objects alone.
    let read = |p: &str| repo.read_blob_at(id, &path(p)).unwrap();
    let file = |kind: LeafKind, content: &[u8]| Some((kind, blob(content), content.to_vec()));
    assert_eq!(read("README.md"), file(LeafKind::File, b"# demo\n"));
    assert_eq!(read("bin/run"), file(LeafKind::Exec, script));
    assert_eq!(read("bin/link"), file(LeafKind::Symlink, b"run"));
    assert_eq!(read("src/lib.rs"), file(LeafKind::File, b"pub fn f() {}\n"));
    assert_eq!(read("bin"), None, "a directory is no file");

    // Directories list in canonical order, each entry with its object id.
    let top = listing(&repo, id, None).unwrap();
    let kinds: Vec<(&str, EntryKind)> = top.iter().map(|(n, k, _)| (n.as_str(), *k)).collect();
    assert_eq!(
        kinds,
        [
            ("README.md", EntryKind::File),
            ("bin", EntryKind::Dir),
            ("src", EntryKind::Dir)
        ]
    );
    assert_eq!(top[0].2, blob(b"# demo\n").0);
    assert_eq!(
        listing(&repo, id, Some("bin")),
        Some(vec![
            ("link".to_owned(), EntryKind::Symlink, blob(b"run").0),
            ("run".to_owned(), EntryKind::Exec, blob(script).0),
        ])
    );
    // The store holds no working copy: only its own files are there.
    let mut entries: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    entries.sort();
    assert_eq!(entries, ["FORMAT", "REPO", "meta", "objects"]);
}

#[test]
fn list_tree_of_missing_dir_is_none() {
    let (_dir, _root, repo) = new_repo();
    let id = commit(
        &repo,
        &[],
        vec![put("README.md", b"r"), put("src/lib.rs", b"l")],
    );
    for missing in [
        "nope",
        "src/nope",
        "README.md",
        "README.md/under",
        "src/lib.rs",
    ] {
        assert_eq!(listing(&repo, id, Some(missing)), None, "{missing}");
    }
    for missing in ["nope", "src", "src/nope", "README.md/under"] {
        assert_eq!(
            repo.read_blob_at(id, &path(missing)).unwrap(),
            None,
            "{missing}"
        );
    }
    // An unknown changeset is an error, not an empty tree.
    let unknown = unknown_id();
    assert_not_found(repo.list_tree(unknown, None), &unknown.to_string());
    assert_not_found(
        repo.read_blob_at(unknown, &path("README.md")),
        &unknown.to_string(),
    );
    assert_eq!(repo.changeset(unknown).unwrap(), None);
}

/// Inserts two changesets whose ids share their first 12 hex digits (`ab` × 6), with no
/// objects, straight into the metadata store: only an index lookup can tell them apart.
fn insert_prefix_twins(root: &Path) -> [ChangesetId; 2] {
    let twins = [1u8, 2].map(|last| {
        let mut id = [0xab; 32];
        id[31] = last;
        ChangesetId::new(ObjectId::new(id))
    });
    let meta = MetaStore::open(root).unwrap();
    let mut write = meta.write().unwrap();
    for (n, id) in (0u8..).zip(twins) {
        write
            .insert_changeset(ChangesetMeta::new(id, 0, 0, [n; 32], Vec::new()))
            .unwrap();
    }
    write.commit().unwrap();
    twins
}

#[test]
fn resolve_ref_full_prefix_and_tilde() {
    let (_dir, root, repo) = new_repo_as(StoreFormat::V1);
    let c1 = commit(&repo, &[], vec![put("f", b"1")]);
    let c2 = commit(&repo, &[c1], vec![put("f", b"2")]);
    let c3 = commit(&repo, &[c2], vec![put("f", b"3")]);
    repo.cas_ref("main", None, Some(c3), "test/agent").unwrap();
    repo.cas_ref("release/1.0", None, Some(c1), "test/agent")
        .unwrap();

    let resolve = |rev: &str| repo.resolve(rev).unwrap();
    assert_eq!(resolve("main"), c3);
    assert_eq!(resolve("release/1.0"), c1);
    assert_eq!(resolve("main~0"), c3);
    assert_eq!(resolve("main~1"), c2);
    assert_eq!(resolve("main~2"), c1);
    assert_eq!(resolve("main~1~1"), c1, "suffixes add up");
    let hex = c2.to_string();
    assert_eq!(resolve(&hex), c2);
    assert_eq!(resolve(&hex.to_uppercase()), c2);
    assert_eq!(resolve(&hex[..12]), c2, "a 12-digit prefix");
    assert_eq!(
        resolve(&hex[..20].to_uppercase()),
        c2,
        "an uppercase prefix"
    );
    assert_eq!(resolve(&format!("{}~1", &hex[..40])), c1);

    // Revisions that name nothing.
    let unknown = unknown_id().to_string();
    let absent_prefix = (0..16)
        .map(|n| format!("{n:x}").repeat(12))
        .find(|prefix| {
            ![c1, c2, c3]
                .iter()
                .any(|id| id.to_string().starts_with(prefix.as_str()))
        })
        .unwrap();
    for rev in ["main~3", "release/2.0", &unknown, &absent_prefix] {
        assert_not_found(repo.resolve(rev), rev);
    }

    // A prefix two changesets share is ambiguous; one digit more tells them apart.
    let twins = insert_prefix_twins(&root);
    match repo.resolve("abababababab") {
        Err(RepoError::Ambiguous(rev)) => assert_eq!(rev, "abababababab"),
        other => panic!("expected Ambiguous, got {other:?}"),
    }
    assert_eq!(resolve(&format!("{}01", "ab".repeat(31))), twins[0]);

    // Anything else is no revision at all.
    let too_short = &hex[..11];
    let too_long = format!("{hex}0");
    for rev in [
        "",
        "bogus",
        "HEAD",
        "main~",
        "main~x",
        "main~-1",
        "main~+1",
        "~1",
        "main^",
        "release/",
        "release/.hidden",
        "gggggggggggg",
        too_short,
        too_long.as_str(),
    ] {
        match repo.resolve(rev) {
            Err(RepoError::BadRev(bad)) => assert_eq!(bad, rev),
            other => panic!("expected BadRev({rev:?}), got {other:?}"),
        }
    }
}

#[test]
fn resolve_through_a_dangling_ref_is_not_found() {
    let (_dir, root, repo) = new_repo_as(StoreFormat::V1);
    commit(&repo, &[], vec![put("f", b"1")]);
    // main's file names a changeset the store does not hold (damage verify reports).
    let nowhere = unknown_id();
    fs::write(root.join("meta/refs/main"), format!("{nowhere}\n1\n")).unwrap();
    for rev in ["main", "main~1"] {
        match repo.resolve(rev) {
            Err(RepoError::NotFound(what)) => {
                assert!(what.starts_with(&format!("{rev} ")), "{what}");
                assert!(what.contains(&nowhere.to_string()), "{what}");
            }
            other => panic!("{rev}: expected NotFound, got {other:?}"),
        }
    }
}

/// Waits until the clock is past Unix second `ts`, so that the next move records a later `at`.
fn after_second(ts: i64) {
    loop {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        if i64::try_from(now).unwrap() > ts {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// `main` moved five times, to c1 .. c5 in order, with a second between the second move and
/// the third; and `release/x` set to c2, then deleted. Returns the store's root, the
/// changesets and the `at` of `main`'s moves, oldest first.
fn five_moves() -> (
    tempfile::TempDir,
    PathBuf,
    LocalRepo,
    [ChangesetId; 5],
    Vec<i64>,
) {
    let (dir, root, repo) = new_repo();

    // 1. A first-parent chain of five changesets.
    let mut ids = Vec::new();
    for n in 0..5u8 {
        let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
        ids.push(commit(&repo, &parents, vec![put("f", &[b'0' + n])]));
    }
    let ids: [ChangesetId; 5] = ids.try_into().unwrap();

    // 2. Five moves of `main`; the clock passes a second between the second and the third.
    let mut old = None;
    for (n, &id) in ids.iter().enumerate() {
        if n == 2 {
            let store = MetaStore::open(&root).unwrap();
            after_second(store.read().unwrap().reflog("main", 1).unwrap()[0].ts);
        }
        repo.cas_ref("main", old, Some(id), "test/agent").unwrap();
        old = Some(id);
    }

    // 3. A release ref set, then deleted.
    repo.cas_ref("release/x", None, Some(ids[1]), "test/agent")
        .unwrap();
    repo.cas_ref("release/x", Some(ids[1]), None, "test/agent")
        .unwrap();

    // 4. The `at` of `main`'s moves, oldest first.
    let store = MetaStore::open(&root).unwrap();
    let mut at: Vec<i64> = store
        .read()
        .unwrap()
        .reflog("main", 10)
        .unwrap()
        .iter()
        .map(|entry| entry.ts)
        .collect();
    at.reverse();
    assert_eq!(at.len(), 5);
    assert!(at[1] < at[2], "a second between moves 2 and 3: {at:?}");
    (dir, root, repo, ids, at)
}

#[test]
fn revisions_by_move_and_instant() {
    let (_dir, root, repo, [c1, c2, c3, c4, c5], at) = five_moves();
    let resolve = |rev: &str| repo.resolve(rev).unwrap();

    // By move: `@{0}` is the current value, `@{N}` the one N moves before it.
    assert_eq!(resolve("main@{0}"), c5);
    assert_eq!(resolve("main@{1}"), c4);
    assert_eq!(resolve("main@{2}"), c3, "after 5 moves, the third value");
    assert_eq!(resolve("main@{4}"), c1);
    assert_eq!(resolve("main@{1}~2"), c2, "then `~N`");
    assert_eq!(resolve("main@{1}~1~1"), c2, "suffixes add up");

    // By instant: the value of the newest move recorded at or before it.
    let between = at[1];
    assert_eq!(resolve(&format!("main@{{at={between}}}")), c2);
    assert_eq!(resolve(&format!("main@{{at={}}}", at[2] - 1)), c2);
    assert_eq!(resolve(&format!("main@{{at={}}}", at[4])), c5);
    assert_eq!(resolve(&format!("main@{{at={}}}", i64::MAX)), c5);
    assert_eq!(resolve(&format!("main@{{at={between}}}~1")), c1);

    // A deleted ref's earlier values are still named.
    assert_eq!(resolve("release/x@{1}"), c2);

    // Past the first page of moves read at a time (256): 300 moves between c1 and c2, with no
    // flush, to keep the test fast.
    let unsynced = LocalRepo::open_with_fs(&root, Arc::new(NoSyncFs)).unwrap();
    let mut old = None;
    for n in 0..300 {
        let new = [c1, c2][n % 2];
        unsynced
            .cas_ref("release/many", old, Some(new), "test/agent")
            .unwrap();
        old = Some(new);
    }
    assert_eq!(resolve("release/many@{0}"), c2);
    assert_eq!(resolve("release/many@{298}"), c2);
    assert_eq!(resolve("release/many@{299}"), c1, "the oldest move");
    assert_not_found(repo.resolve("release/many@{300}"), "release/many@{300}");
}

#[test]
fn revisions_by_move_refuse_what_they_cannot_name() {
    let (_dir, _root, repo, [c1, ..], at) = five_moves();

    // 1. Past the oldest move, before the first, a deletion, a ref that never moved (an id is
    // a branch name to this format, and no branch moved), a walk past the root: no changeset.
    let before_first = format!("main@{{at={}}}", at[0] - 1);
    let id_moved = format!("{c1}@{{0}}");
    for rev in [
        "main@{5}",
        "main@{99}",
        before_first.as_str(),
        "main@{at=0}",
        "release/x@{0}",
        "release/never@{0}",
        "release/never@{at=0}",
        id_moved.as_str(),
        "main@{4}~1",
    ] {
        assert_not_found(repo.resolve(rev), rev);
    }

    // 2. Malformed forms are no revision at all.
    for rev in [
        "main@",
        "main@{",
        "main@{}",
        "main@0",
        "main@{x}",
        "main@{-1}",
        "main@{+1}",
        "main@{ 1}",
        "main@{1",
        "main@{1}x",
        "main@{1}@{1}",
        "main@{18446744073709551616}",
        "main@{at=}",
        "main@{at=x}",
        "main@{at=-1}",
        "main@{at=1",
        "main@{at=99999999999999999999}",
        "main@{AT=1}",
        "main@{0}~",
        "main~1@{0}",
        "@{0}",
        "release/@{0}",
    ] {
        match repo.resolve(rev) {
            Err(RepoError::BadRev(bad)) => assert_eq!(bad, rev),
            other => panic!("expected BadRev({rev:?}), got {other:?}"),
        }
    }
}

#[test]
fn log_first_parent_order_and_limit() {
    let (_dir, _root, repo) = new_repo();
    let c1 = commit(&repo, &[], vec![put("a", b"a")]);
    let c2 = commit(&repo, &[c1], vec![put("b", b"b")]);
    let side = commit(&repo, &[c1], vec![put("side", b"side")]);
    let merge = repo
        .commit(request(&[c2, side], vec![put("m", b"m")], "merge"))
        .unwrap()
        .id;

    let log = repo.log_first_parent(merge, 10).unwrap();
    let ids: Vec<ChangesetId> = log.iter().map(|cs| cs.id).collect();
    assert_eq!(ids, [merge, c2, c1], "first parents only");
    let numbers: Vec<(u64, u64)> = log.iter().map(|cs| (cs.seq, cs.generation)).collect();
    assert_eq!(numbers, [(3, 3), (1, 2), (0, 1)]);
    assert_eq!(log[0].changeset.parents, [c2, side]);
    assert_eq!(log[0].changeset.message, b"merge");

    let first_two: Vec<ChangesetId> = repo
        .log_first_parent(merge, 2)
        .unwrap()
        .iter()
        .map(|cs| cs.id)
        .collect();
    assert_eq!(first_two, [merge, c2]);
    assert_eq!(repo.log_first_parent(merge, 0).unwrap(), []);
    let side_log: Vec<ChangesetId> = repo
        .log_first_parent(side, 10)
        .unwrap()
        .iter()
        .map(|cs| cs.id)
        .collect();
    assert_eq!(side_log, [side, c1]);
    let unknown = unknown_id();
    assert_not_found(repo.log_first_parent(unknown, 10), &unknown.to_string());

    // The merge's delta is against its first parent: its tree is c2's plus m.
    let names: Vec<String> = listing(&repo, merge, None)
        .unwrap()
        .into_iter()
        .map(|(name, _, _)| name)
        .collect();
    assert_eq!(names, ["a", "b", "m"]);
}

/// `changeset_meta` gives the record the metadata holds for a changeset (its seq, generation,
/// delta hash and parents in their order) without reading its object: with the object file gone,
/// the record still reads, where `changeset` fails. An id the store does not hold is `None`.
#[test]
fn changeset_meta_reads_the_index_record() {
    let (_dir, root, repo) = new_repo();
    let c1 = commit(&repo, &[], vec![put("a", b"a")]);
    let c2 = commit(&repo, &[c1], vec![put("b", b"b")]);
    let side = commit(&repo, &[c1], vec![put("side", b"side")]);
    let merge = commit(&repo, &[c2, side], vec![put("m", b"m")]);

    let record = |id: ChangesetId, seq: u64, generation: u64, parents: &[ChangesetId]| {
        let stored = repo
            .changeset(id)
            .unwrap()
            .expect("the changeset is stored");
        ChangesetMeta::new(
            id,
            seq,
            generation,
            stored.changeset.delta_hash().unwrap(),
            parents.to_vec(),
        )
    };
    let meta = |id: ChangesetId| repo.changeset_meta(id).unwrap();
    assert_eq!(meta(c1), Some(record(c1, 0, 1, &[])));
    assert_eq!(meta(c2), Some(record(c2, 1, 2, &[c1])));
    assert_eq!(meta(side), Some(record(side, 2, 2, &[c1])));
    let merged = record(merge, 3, 3, &[c2, side]);
    assert_eq!(meta(merge), Some(merged.clone()));
    assert_eq!(meta(unknown_id()), None);

    fs::remove_file(layout_of(&root).object_path(merge.0)).unwrap();
    assert!(
        matches!(repo.changeset(merge), Err(RepoError::MissingObject { .. })),
        "the object is gone"
    );
    assert_eq!(meta(merge), Some(merged), "read without the object");
}

/// `put_objects` stores objects in one batch and gives their ids in input order, each the hash
/// of its kind and payload; each reads back as it was put, and `contains_object` finds it and no
/// object that was never put. Putting them again gives the same ids.
#[test]
fn put_objects_then_contains_object() {
    use swarmops_core::{Tree, TreeEntry};
    use swarmops_store::{FsObjectStore, ObjectStore, RealFs};

    let (_dir, root, repo) = new_repo();
    let content = b"stored before any changeset names it\n".to_vec();
    let file = blob(&content);
    let entry = TreeEntry::leaf("file", LeafKind::File, file);
    let tree = Tree::new(vec![entry]).unwrap();
    let objects = vec![
        (ObjectKind::Blob, content),
        (ObjectKind::Tree, tree.encode()),
    ];
    let ids = repo.put_objects(objects.clone()).unwrap();
    assert_eq!(ids, [file.0, tree.id().0]);

    let store = FsObjectStore::open(layout_of(&root), Box::new(RealFs::new()));
    for (&id, object) in ids.iter().zip(&objects) {
        assert!(repo.contains_object(id).unwrap(), "{id}");
        assert_eq!(store.get(id).unwrap().as_ref(), Some(object), "{id}");
    }
    let never_put = hash_object(ObjectKind::Blob, b"never put");
    assert!(!repo.contains_object(never_put).unwrap());

    assert_eq!(repo.put_objects(objects).unwrap(), ids);
}

#[test]
fn cas_ref_through_repo_records_reflog() {
    let (_dir, root, repo) = new_repo();
    let c1 = commit(&repo, &[], vec![put("f", b"1")]);
    let c2 = commit(&repo, &[c1], vec![put("f", b"2")]);

    assert_eq!(repo.get_ref("main").unwrap(), None);
    assert_eq!(
        repo.cas_ref("main", None, Some(c1), "agent/one").unwrap(),
        CasOutcome::new(
            CasResult::Applied { old: None },
            Vec::new(),
            Recovered::default()
        ),
        "a move whose every step succeeds has no warnings, and repaired nothing first"
    );
    assert_eq!(
        repo.cas_ref("main", Some(c1), Some(c2), "agent/two")
            .unwrap()
            .result,
        CasResult::Applied { old: Some(c1) }
    );
    assert_eq!(
        repo.cas_ref("main", Some(c2), Some(c2), "agent/four")
            .unwrap()
            .result,
        CasResult::Applied { old: Some(c2) },
        "a move to the target it expects finds it there, under the lock"
    );
    assert_eq!(
        repo.cas_ref("main", Some(c1), Some(c1), "agent/three")
            .unwrap()
            .result,
        CasResult::Mismatch { actual: Some(c2) },
        "a stale expectation moves nothing"
    );
    let main = RefState::new(c2, 2);
    assert_eq!(repo.get_ref("main").unwrap(), Some(main));
    assert_eq!(repo.list_refs().unwrap(), [("main".to_owned(), main)]);

    // Every move is in the journal, newest first; the mismatch and the move to the target it
    // expects are not.
    let store = MetaStore::open(&root).unwrap();
    let log = store.read().unwrap().reflog("main", 10).unwrap();
    let moves: Vec<(Option<ChangesetId>, Option<ChangesetId>, &str)> = log
        .iter()
        .map(|entry| (entry.old, entry.new, entry.actor.as_str()))
        .collect();
    assert_eq!(
        moves,
        [
            (Some(c1), Some(c2), "agent/two"),
            (None, Some(c1), "agent/one")
        ]
    );

    match repo.cas_ref("main/x", None, Some(c1), "agent/one") {
        Err(RepoError::RefName(name)) => assert_eq!(name, "main/x"),
        other => panic!("expected RefName, got {other:?}"),
    }
    match repo.get_ref("HEAD/") {
        Err(RepoError::RefName(name)) => assert_eq!(name, "HEAD/"),
        other => panic!("expected RefName, got {other:?}"),
    }
    let unknown = unknown_id();
    assert_not_found(
        repo.cas_ref("release/1", None, Some(unknown), "agent/one"),
        &unknown.to_string(),
    );

    // `main` is never deleted; a release ref is.
    match repo.cas_ref("main", Some(c2), None, "agent/two") {
        Err(RepoError::Store(StoreError::RefProtected(name))) => assert_eq!(name, "main"),
        other => panic!("expected RefProtected, got {other:?}"),
    }
    assert_eq!(repo.get_ref("main").unwrap(), Some(main));
    repo.cas_ref("release/1", None, Some(c2), "agent/two")
        .unwrap();
    assert_eq!(
        repo.cas_ref("release/1", Some(c2), None, "agent/two")
            .unwrap()
            .result,
        CasResult::Applied { old: Some(c2) },
        "a delete"
    );
    assert_eq!(repo.get_ref("release/1").unwrap(), None);
    assert_eq!(repo.list_refs().unwrap(), [("main".to_owned(), main)]);
}

/// A create that crashed after it renamed `meta/` into place and before it linked `FORMAT`
/// leaves a whole `meta/` and no store. A create of the other format over it makes a store of
/// the format it was asked for: it sets the leftover aside, as `meta.tmp/`, and makes its own
/// `meta/`, never opening the leftover as one of its format. `REPO`, linked first, stays the
/// crashed create's, as for a create of the same format. Both ways round.
#[test]
fn a_create_over_another_format_s_crashed_create_makes_its_own_format() {
    let formats = [StoreFormat::V1, StoreFormat::V2];
    for (crashed, asked) in [(formats[0], formats[1]), (formats[1], formats[0])] {
        let what = format!("{crashed:?}, then {asked:?}");
        let dir = tempfile::tempdir().unwrap();
        let root = utf8_path::from_path_buf(dir.path().join("store")).unwrap();
        drop(LocalRepo::create_as(&root, "crashed", crashed).unwrap());
        // As a crash before the link of FORMAT leaves it.
        fs::remove_file(root.join("FORMAT")).unwrap();

        let repo =
            LocalRepo::create_as(&root, "asked", asked).unwrap_or_else(|e| panic!("{what}: {e}"));
        let info = repo.info().unwrap();
        assert_eq!(
            (info.name.as_str(), info.store_version),
            ("crashed", asked.version()),
            "{what}"
        );
        assert_eq!(
            fs::read(root.join("FORMAT")).unwrap(),
            asked.marker(),
            "{what}"
        );
        assert!(
            !root.join("meta.tmp").exists(),
            "{what}: the leftover removed"
        );
        let id = commit(&repo, &[], vec![put("f", b"1")]);
        assert_eq!(repo.verify(Depth::Deep).unwrap().problems, [], "{what}");
        let reopened = LocalRepo::open(&root).unwrap();
        assert_eq!(reopened.info().unwrap().changesets, 1, "{what}");
        assert!(
            reopened
                .snapshot()
                .unwrap()
                .changeset(id)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn create_open_and_info() {
    let dir = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(dir.path().to_path_buf()).unwrap();
    // create makes the directory, and the whole layout in it.
    let root = base.join("nested/store");
    let repo = LocalRepo::create(&root, "demo").unwrap();
    let info = repo.info().unwrap();
    assert_eq!(info.name, "demo");
    assert_eq!(info.repo_id.len(), 32);
    assert!(
        info.repo_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{}",
        info.repo_id
    );
    assert_eq!(
        info,
        RepoInfo::new(info.repo_id.clone(), "demo".to_owned(), 3, 0, 0, None)
    );
    assert_eq!(
        fs::read(root.join("FORMAT")).unwrap(),
        b"swarmops-store 3\n"
    );
    for byte in 0..=255u8 {
        assert!(
            root.join(format!("objects/{byte:02x}")).is_dir(),
            "{byte:02x}"
        );
    }
    assert!(root.join("objects/tmp").is_dir());

    let id = commit(&repo, &[], vec![put("f", b"1")]);
    repo.cas_ref("main", None, Some(id), "test/agent").unwrap();
    let info = repo.info().unwrap();
    assert_eq!((info.changesets, info.refs, info.main), (1, 1, Some(id)));
    assert_eq!(
        LocalRepo::open(&root).unwrap().info().unwrap(),
        info,
        "reopened"
    );

    // Any name round-trips, line breaks and all.
    let odd = "a name\nwith a line break and ünïcödé";
    let other = LocalRepo::create(&base.join("odd"), odd).unwrap();
    assert_eq!(other.info().unwrap().name, odd);
    assert_eq!(
        LocalRepo::open(&base.join("odd"))
            .unwrap()
            .info()
            .unwrap()
            .name,
        odd
    );

    // open refuses what is not a store.
    let empty = base.join("empty");
    fs::create_dir(&empty).unwrap();
    for not_a_store in [empty.clone(), base.join("missing")] {
        match LocalRepo::open(&not_a_store) {
            Err(RepoError::Store(StoreError::Format(_))) => {}
            other => panic!(
                "{not_a_store}: expected Format, got {:?}",
                other.map(|r| r.info()),
                not_a_store = not_a_store.display()
            ),
        }
    }
    // A later format's marker is a newer build's store.
    fs::write(root.join("FORMAT"), b"swarmops-store 4\n").unwrap();
    match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::TooNew { format: 4, .. })) => {}
        other => panic!("expected TooNew, got {:?}", other.map(|r| r.info())),
    }
}

#[test]
fn create_on_existing_store_is_exists() {
    let (_dir, root, repo) = new_repo();
    let id = commit(&repo, &[], vec![put("f", b"1")]);
    let info = repo.info().unwrap();
    // FORMAT is there: a store exists, and create changes nothing of it.
    match LocalRepo::create(&root, "other") {
        Err(RepoError::Exists) => {}
        other => panic!("expected Exists, got {:?}", other.map(|r| r.info())),
    }
    let reopened = LocalRepo::open(&root).unwrap();
    assert_eq!(reopened.info().unwrap(), info);
    assert!(reopened.changeset(id).unwrap().is_some());

    // Without FORMAT, the store is one a create left half done: a create finishes it, under
    // the identity its REPO holds, which no create replaces.
    fs::remove_file(root.join("FORMAT")).unwrap();
    let resumed = LocalRepo::create(&root, "other").unwrap();
    let identity = resumed.info().unwrap();
    assert_eq!(
        (identity.name.as_str(), identity.repo_id.as_str()),
        ("test", info.repo_id.as_str())
    );
    assert!(resumed.changeset(id).unwrap().is_some());
}

#[test]
fn open_requires_the_repo_file() {
    let (_dir, root, repo) = new_repo();
    let info = repo.info().unwrap();
    let repo_file = root.join("REPO");
    // A line with the id, then the name to the end of the file.
    assert_eq!(
        fs::read_to_string(&repo_file).unwrap(),
        format!("{}\ntest", info.repo_id)
    );
    let refused = |what: &str| match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::Format(_))) => {}
        other => panic!("{what}: expected Format, got {:?}", other.map(|r| r.info())),
    };
    for (bytes, what) in [
        (b"no line break".as_slice(), "no id line"),
        (b"0123\ntest", "an id that is not 32 hex digits"),
        (b"\xff\ntest", "not UTF-8"),
    ] {
        fs::write(&repo_file, bytes).unwrap();
        refused(what);
    }
    fs::remove_file(&repo_file).unwrap();
    refused("no REPO");
}

#[test]
fn a_huge_format_file_is_not_a_store_and_is_not_read_whole() {
    // FORMAT holds 17 bytes; one of any other length names no layout this build reads. A
    // crafted one of huge length (a sparse file, which costs no disk) is refused by its length,
    // before any of it is read, with the Format error a foreign FORMAT gets (E_NOT_A_REPO).
    let (_dir, root, repo) = new_repo();
    drop(repo);
    let format = root.join("FORMAT");
    fs::OpenOptions::new()
        .write(true)
        .open(&format)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let started = std::time::Instant::now();
    match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::Format(what))) => assert_eq!(
            what,
            format!(
                "{root}/FORMAT is 1073741824 bytes long, not a store layout this build reads",
                root = root.display()
            )
        ),
        other => panic!("expected Format, got {:?}", other.map(|r| r.info())),
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "read whole: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_format_file_one_byte_too_long_is_refused_by_its_length() {
    // The length check's boundary: a FORMAT of its 17 bytes is read, and refused for what it
    // names when that is another layout; one byte more is refused by its length, before it is
    // read.
    let (_dir, root, repo) = new_repo_as(StoreFormat::V1);
    drop(repo);
    let format = root.join("FORMAT");
    let refused = |what: String| match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::Format(said))) => assert_eq!(said, what),
        other => panic!("{what}: expected Format, got {:?}", other.map(|r| r.info())),
    };
    fs::write(&format, b"swarmops-store x\n").unwrap();
    refused(format!(
        "{root}/FORMAT names a store layout this build does not read",
        root = root.display()
    ));
    // A later format's marker is a newer build's store: `TooNew`, not a layout it cannot read.
    fs::write(&format, b"swarmops-store 4\n").unwrap();
    match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::TooNew { format, features })) => {
            assert_eq!((format, features), (4, Vec::new()));
        }
        other => panic!("expected TooNew, got {:?}", other.map(|r| r.info())),
    }
    fs::write(&format, b"swarmops-store 1\n\n").unwrap();
    refused(format!(
        "{root}/FORMAT is 18 bytes long, not a store layout this build reads",
        root = root.display()
    ));
    fs::write(&format, b"swarmops-store 1\n").unwrap();
    assert_eq!(
        LocalRepo::open(&root).unwrap().info().unwrap().changesets,
        0
    );
}

/// A `FORMAT` or `REPO` that is not a regular file (a directory here) is refused as not a regular
/// file by its read, which names it by its place in the store, and not by its length: a
/// directory's size says nothing of a file that is too long. The directory holds twenty empty
/// files of long names, so that it is longer than either file may be where a directory's size
/// grows with its entries too (20 bytes an entry on tmpfs; an empty one is 4,096 bytes on ext4
/// already).
#[test]
fn a_format_or_repo_that_is_a_directory_is_not_a_regular_file() {
    use swarmops_store::{FileOp, FsMethod};

    for file in ["FORMAT", "REPO"] {
        let (_dir, root, repo) = new_repo();
        drop(repo);
        fs::remove_file(root.join(file)).unwrap();
        fs::create_dir(root.join(file)).unwrap();
        for n in 0..20 {
            let pad = format!("pad-{n:02}-{}", "x".repeat(33));
            fs::write(root.join(file).join(pad), b"").unwrap();
        }
        let len = fs::metadata(root.join(file)).unwrap().len();
        assert!(len > 288, "{file}: a directory of {len} bytes");

        match LocalRepo::open(&root) {
            Err(RepoError::Store(StoreError::Io(failure))) => {
                assert_eq!(
                    (failure.op, failure.file.as_deref()),
                    (FileOp::Fs(FsMethod::Read), Some(Path::new(file))),
                    "{failure}"
                );
                assert_eq!(
                    failure.to_string(),
                    format!("read {file}: {file} is not a regular file")
                );
            }
            other => panic!(
                "{file} a directory: expected the read's refusal, got {:?}",
                other.map(|r| r.info())
            ),
        }
    }
}

#[test]
fn a_huge_repo_file_is_not_a_store_and_is_not_read_whole() {
    // REPO holds an id line and a name of at most 255 bytes, 288 bytes in all. A crafted one
    // of huge length (a sparse file, which costs no disk, and whose zeros after the id line are
    // UTF-8, so they would read as a name) is refused by its length, before any of it is read,
    // with the Format error a malformed REPO gets (E_NOT_A_REPO).
    let (_dir, root, repo) = new_repo();
    drop(repo);
    fs::OpenOptions::new()
        .write(true)
        .open(root.join("REPO"))
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let started = std::time::Instant::now();
    match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::Format(what))) => assert_eq!(
            what,
            format!(
                "{root}/REPO is 1073741824 bytes long, more than a repository id and a name of \
                 at most 255 bytes",
                root = root.display()
            )
        ),
        // The name's length, not the name: one read whole is a gigabyte long.
        other => panic!(
            "expected Format, got {:?}",
            other.map(|r| r.info().map(|info| info.name.len()))
        ),
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "read whole: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_repo_file_holds_a_name_of_at_most_255_bytes() {
    // The length check's boundary: a REPO of the id line and a 255-byte name (288 bytes) opens
    // with that name; one byte more is refused by its length, before it is read.
    let (_dir, root, repo) = new_repo();
    let repo_id = repo.info().unwrap().repo_id;
    drop(repo);
    let repo_file = root.join("REPO");
    let name = "n".repeat(255);
    fs::write(&repo_file, format!("{repo_id}\n{name}")).unwrap();
    let info = LocalRepo::open(&root).unwrap().info().unwrap();
    assert_eq!((&info.repo_id, &info.name), (&repo_id, &name));
    fs::write(&repo_file, format!("{repo_id}\n{name}n")).unwrap();
    match LocalRepo::open(&root) {
        Err(RepoError::Store(StoreError::Format(what))) => assert_eq!(
            what,
            format!(
                "{root}/REPO is 289 bytes long, more than a repository id and a name of at most \
                 255 bytes",
                root = root.display()
            )
        ),
        other => panic!("expected Format, got {:?}", other.map(|r| r.info())),
    }
}

#[test]
fn create_refuses_a_name_of_more_than_255_bytes_before_touching_anything() {
    // A name is counted in bytes, not characters: 128 "é" are 256 bytes. One past the limit is
    // refused before create makes any filesystem call, so nothing is made; one of 255 bytes
    // fills REPO to its 288 bytes and reads back whole.
    let dir = tempfile::tempdir().unwrap();
    let store = utf8_path::from_path_buf(dir.path().join("store")).unwrap();
    for name in ["n".repeat(256), "é".repeat(128)] {
        let chars = name.chars().count();
        let (recording, calls) = RecordingFs::new();
        match LocalRepo::create_with_fs(&store, &name, Arc::new(recording)) {
            Err(RepoError::Store(StoreError::Limit {
                what: swarmops_store::LimitKind::RepoNameBytes,
                max: 255,
                got: 256,
            })) => {}
            other => panic!(
                "{chars} characters: expected Limit, got {:?}",
                other.map(|r| r.info())
            ),
        }
        assert_eq!(calls(), Vec::<String>::new(), "{chars} characters");
        assert!(
            !store.exists(),
            "{chars} characters: {store} was made",
            store = store.display()
        );
    }
    let name = "n".repeat(255);
    let (recording, _calls) = RecordingFs::new();
    LocalRepo::create_with_fs(&store, &name, Arc::new(recording)).unwrap();
    assert_eq!(fs::metadata(store.join("REPO")).unwrap().len(), 288);
    assert_eq!(LocalRepo::open(&store).unwrap().info().unwrap().name, name);
}

#[test]
fn create_refuses_mnt_paths_before_touching_them() {
    // WSL mounts Windows drives under /mnt/ (drvfs): no store may live there. The check is
    // made before anything is created, so this test leaves no trace on the drive.
    for store in ["/mnt/c/swarmops-test-store", "/mnt/z/no/such/drive/store"] {
        match LocalRepo::create(Path::new(store), "x") {
            Err(RepoError::Store(StoreError::UnsupportedFs(refused))) => {
                assert_eq!(refused, Path::new(store));
            }
            other => panic!(
                "{store}: expected UnsupportedFs, got {:?}",
                other.map(|r| r.info())
            ),
        }
        assert!(!Path::new(store).exists(), "{store} was created");
    }
}

/// The entries of directory `dir`, sorted; `None` if it does not exist.
fn entries(dir: &str) -> Option<Vec<String>> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .ok()?
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    Some(names)
}

#[test]
fn create_refuses_a_path_that_leads_under_mnt_before_touching_it() {
    // As given, the path is not under /mnt/, but it leads there: the check resolves it one
    // component at a time, as the kernel will once its missing directories exist (a `..` takes
    // back the name before it, there or not), and refuses before anything is created.
    let before = entries("/mnt");
    // The directory the path starts from must be one itself: macOS's /tmp is a symlink to
    // /private/tmp, so `/tmp/..` is /private there, and /usr takes its place.
    #[cfg(not(target_os = "macos"))]
    let stores = [
        ("/tmp/../mnt/x", "/mnt/x"),
        ("/tmp/../mnt/no/such/../drive/store", "/mnt/no/drive/store"),
    ];
    #[cfg(target_os = "macos")]
    let stores = [
        ("/usr/../mnt/x", "/mnt/x"),
        ("/usr/../mnt/no/such/../drive/store", "/mnt/no/drive/store"),
    ];
    for (store, leads_to) in stores {
        match LocalRepo::create(Path::new(store), "x") {
            Err(RepoError::Store(StoreError::UnsupportedFs(refused))) => {
                assert_eq!(refused, Path::new(leads_to));
            }
            other => panic!(
                "{store}: expected UnsupportedFs, got {:?}",
                other.map(|r| r.info())
            ),
        }
    }
    assert_eq!(entries("/mnt"), before, "nothing was created under /mnt");
}

#[test]
fn create_follows_symlinks_below_a_missing_directory_before_touching_anything() {
    let dir = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
    // Each link leads under /mnt/: one to a path that does not exist (where a directory
    // would be made all the same), one to /mnt itself. `nope/..` cancels a directory that does
    // not exist, so a walk up to the nearest existing ancestor would not see the link.
    std::os::unix::fs::symlink("/mnt/swarmops-test-nowhere", base.join("dangling")).unwrap();
    std::os::unix::fs::symlink("/mnt", base.join("mnt")).unwrap();
    for (store, leads_to) in [
        ("nope/../dangling/x", "/mnt/swarmops-test-nowhere/x"),
        ("nope/../mnt/x", "/mnt/x"),
        ("dangling/deeper/x", "/mnt/swarmops-test-nowhere/deeper/x"),
    ] {
        match LocalRepo::create(&base.join(store), "x") {
            Err(RepoError::Store(StoreError::UnsupportedFs(refused))) => {
                assert_eq!(refused, Path::new(leads_to), "{store}");
            }
            other => panic!(
                "{store}: expected UnsupportedFs, got {:?}",
                other.map(|r| r.info())
            ),
        }
    }
    assert_eq!(
        entries(utf8_path::text(&base)),
        Some(vec!["dangling".to_owned(), "mnt".to_owned()]),
        "nothing was created here"
    );
    assert!(!Path::new("/mnt/swarmops-test-nowhere").exists());

    // A symlink loop is an error, not a hang: one of working out where the path leads, which
    // names no file of a store (there is none yet).
    std::os::unix::fs::symlink(base.join("loop"), base.join("loop")).unwrap();
    match LocalRepo::create(&base.join("loop/x"), "x") {
        Err(RepoError::Store(StoreError::Io(swarmops_store::IoFailure {
            op: swarmops_store::FileOp::Resolve,
            file: None,
            ..
        }))) => {}
        other => panic!(
            "expected an I/O error resolving the path, got {:?}",
            other.map(|r| r.info())
        ),
    }
}

#[test]
fn open_refuses_a_path_that_leads_under_mnt() {
    // A store copied, moved or linked under /mnt/ (drvfs, whose locking and sync semantics the
    // refusal keeps out) is refused on open as on create: by where the path leads, before
    // FORMAT is read, so nothing under /mnt/ need exist, and nothing is made there.
    let before = entries("/mnt");
    let dir = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
    std::os::unix::fs::symlink("/mnt/swarmops-test-nowhere", base.join("dangling")).unwrap();
    let linked = base.join("dangling/x");
    for (store, leads_to) in [
        ("/mnt/c/swarmops-test-store", "/mnt/c/swarmops-test-store"),
        (utf8_path::text(&linked), "/mnt/swarmops-test-nowhere/x"),
    ] {
        match LocalRepo::open(Path::new(store)) {
            Err(RepoError::Store(StoreError::UnsupportedFs(refused))) => {
                assert_eq!(refused, Path::new(leads_to));
            }
            other => panic!(
                "{store}: expected UnsupportedFs, got {:?}",
                other.map(|r| r.info())
            ),
        }
    }
    assert_eq!(entries("/mnt"), before, "nothing was created under /mnt");
    assert!(!Path::new("/mnt/swarmops-test-nowhere").exists());
}

#[test]
fn a_store_path_that_leads_to_non_utf8_is_refused_without_a_host_path() {
    use std::os::unix::ffi::OsStrExt;

    // A symlink on the store's path whose target is not UTF-8: create and open refuse it as a
    // failure of working out where the path leads, an `E_IO`, not damage (`InvalidData`, which
    // is `E_STORE_CORRUPT`), and its text names no host path.
    let dir = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
    let target = std::ffi::OsStr::from_bytes(b"not-utf8-\xff");
    std::os::unix::fs::symlink(target, base.join("bad")).unwrap();
    let store = base.join("bad/x");
    let results = [
        ("create", LocalRepo::create(&store, "x").map(|_| ())),
        ("open", LocalRepo::open(&store).map(|_| ())),
    ];
    for (call, result) in results {
        match result {
            Err(RepoError::Store(StoreError::Io(failure))) => {
                assert_eq!(failure.op, swarmops_store::FileOp::Resolve, "{call}");
                assert_eq!(failure.file, None, "{call}");
                assert_ne!(
                    failure.source.kind(),
                    std::io::ErrorKind::InvalidData,
                    "{call}: {failure}"
                );
                let text = failure.to_string();
                assert!(!text.contains(utf8_path::text(&base)), "{call}: {text}");
                assert!(!text.contains("not-utf8"), "{call}: {text}");
            }
            other => panic!("{call}: expected an I/O error resolving the path, got {other:?}"),
        }
    }
    assert_eq!(
        entries(utf8_path::text(&base)),
        Some(vec!["bad".to_owned()]),
        "nothing was created here"
    );
}

#[test]
fn create_syncs_each_directory_it_makes() {
    // create makes the store root and the missing directories above it: each new entry is
    // made durable, by syncing the directory that holds it, outermost first.
    let dir = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
    let (fs, calls) = RecordingFs::new();
    let fs = fs.naming_paths_in(base.clone());
    LocalRepo::create_with_fs(&base.join("a/b/store"), "demo", Arc::new(fs)).unwrap();
    let recorded = calls();
    assert_eq!(
        recorded[..5],
        [
            "create_dir_all a/b/store",
            "fsync_dir .",
            "fsync_dir a",
            "fsync_dir a/b",
            "exists a/b/store/FORMAT",
        ]
    );

    // A store directory that exists already (made by hand, or by a create that crashed) has
    // its entry synced once all the same.
    fs::create_dir(base.join("made")).unwrap();
    let (fs, calls) = RecordingFs::new();
    let fs = fs.naming_paths_in(base.clone());
    LocalRepo::create_with_fs(&base.join("made"), "demo", Arc::new(fs)).unwrap();
    let recorded = calls();
    assert_eq!(
        recorded[..3],
        ["create_dir_all made", "fsync_dir .", "exists made/FORMAT"]
    );
}

/// Where `create` and `open` name a call of theirs that fails (storage spec §3, operations spec
/// §0): a file of the store relative to the store's root, the store's directory as `.`, and a
/// directory above it as no file of the store; never the host path, which a `StoreFs` rooted
/// anywhere but at the store would give, relative and free of `..` all the same
/// (`tmp/…/store/FORMAT`). One call fails at each of the three places that root one: the making
/// of the store's directory and the sync of its parent (where `create` works out the store's
/// path), the link of `FORMAT` (`create`), and the reads of `FORMAT` and `REPO` (`open`).
#[test]
fn create_and_open_name_a_failed_call_relative_to_the_store() {
    use swarmops_store::{FileOp, FsMethod, FsOps, IoFailure};
    use swarmops_testkit::fs::FailingFs;

    let dir = tempfile::tempdir().unwrap();
    let base = utf8_path::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
    let store = base.join("store");
    // The real filesystem, but that its calls of `method` on `path` fail.
    let failing = |method: &'static str, path: PathBuf| -> Arc<dyn FsOps> {
        Arc::new(FailingFs::new(move |called, at| {
            called == method && at == path
        }))
    };
    let located = |result: Result<LocalRepo, RepoError>| match result {
        Err(RepoError::Store(StoreError::Io(IoFailure { op, file, .. }))) => (op, file),
        other => panic!("expected an I/O failure, got {:?}", other.map(|r| r.info())),
    };
    let named = |method, file: Option<&str>| (FileOp::Fs(method), file.map(PathBuf::from));

    let create = |fs| LocalRepo::create_with_fs(&store, "demo", fs);
    assert_eq!(
        located(create(failing("create_dir_all", store.clone()))),
        named(FsMethod::CreateDirAll, Some("."))
    );
    assert_eq!(
        located(create(failing("fsync_dir", base.clone()))),
        named(FsMethod::FsyncDir, None)
    );
    assert_eq!(
        located(create(failing("link_noclobber", store.join("FORMAT")))),
        named(FsMethod::LinkNoclobber, Some("FORMAT"))
    );

    drop(LocalRepo::create(&store, "demo").unwrap());
    for file in ["FORMAT", "REPO"] {
        let open = LocalRepo::open_with_fs(&store, failing("read", store.join(file)));
        assert_eq!(located(open), named(FsMethod::Read, Some(file)));
    }
}

/// The filesystem calls of `LocalRepo::create`, in order, on a fresh store.
fn create_calls() -> Vec<String> {
    create_calls_over(|_| {})
}

/// The filesystem calls of a FORMAT 1 `LocalRepo::create`, in order, at a store path where
/// `leave` first left what an earlier create that crashed did.
fn create_calls_over(leave: impl FnOnce(&Path)) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let root = utf8_path::from_path_buf(dir.path().join("store")).unwrap();
    leave(&root);
    // create canonicalizes the store path; record paths against the canonical root.
    let canonical_dir = dir.path().canonicalize().unwrap();
    let (fs, calls) = RecordingFs::new();
    let fs = fs.naming_paths_in(canonical_dir.join("store"));
    LocalRepo::create_with_fs_as(&root, "demo", StoreFormat::V1, Arc::new(fs)).unwrap();
    assert!(!root.join("meta.tmp").exists(), "the staging removed");
    calls()
}

/// Where in [`create_calls`] the metadata store's own create runs: after `exists meta`, up to
/// and including its rename of `meta.tmp/meta` to `meta`.
fn meta_create_span(calls: &[String]) -> (usize, usize) {
    let start = calls.iter().position(|c| c == "exists meta").unwrap() + 1;
    let end = calls
        .iter()
        .position(|c| c == "rename_durable meta")
        .unwrap();
    (start, end)
}

#[test]
fn create_makes_the_documented_fs_calls() {
    let calls = create_calls();
    // The store root made, and its entry in its parent made durable.
    let mut want = ["create_dir_all .", "fsync_dir ..", "exists FORMAT"]
        .map(str::to_owned)
        .to_vec();
    want.extend((0..=255u8).map(|byte| format!("create_dir_all objects/{byte:02x}")));
    // Then REPO, linked never replacing one, made durable with objects/ by the root's sync;
    // FORMAT checked again under REPO's lock.
    want.extend(
        [
            "create_dir_all objects/tmp",
            "fsync_dir objects",
            "write_durable_temp objects/tmp",
            "link_noclobber REPO",
            "fsync_dir .",
            "exists FORMAT",
            "exists meta",
        ]
        .map(str::to_owned),
    );
    // Then the metadata store's create, staged in meta.tmp/ and renamed into place: the
    // journal and its checkpoint, the index (four columns, parents.log, the four sorted view
    // files), refs/ and the lock file, each directory synced.
    let (start, end) = meta_create_span(&calls);
    assert_eq!(calls[..start], want[..]);
    let staged = [
        "create_dir_all meta.tmp/meta",
        "append_durable meta.tmp/meta/journal.log",
        "append_durable meta.tmp/meta/journal.off",
        "fsync_dir meta.tmp/meta",
        "fsync_dir meta.tmp",
        "atomic_replace meta.tmp/meta/journal.ckpt",
        "create_dir_all meta.tmp/meta/idx",
        "create_dir_all meta.tmp/meta/sorted",
        "append meta.tmp/meta/idx/ids.col",
        "append meta.tmp/meta/idx/gen.col",
        "append meta.tmp/meta/idx/dh.col",
        "append meta.tmp/meta/idx/par.col",
        "append meta.tmp/meta/parents.log",
        "append meta.tmp/meta/sorted/ids.key",
        "append meta.tmp/meta/sorted/ids.rec",
        "append meta.tmp/meta/sorted/dh.key",
        "append meta.tmp/meta/sorted/dh.rec",
        "fsync_dir meta.tmp/meta/idx",
        "fsync_dir meta.tmp/meta/sorted",
        "fsync_dir meta.tmp/meta",
        "create_dir_all meta.tmp/meta/refs",
        "append meta.tmp/meta/lock",
        "fsync_dir meta.tmp/meta",
    ];
    assert_eq!(calls[start..end], staged);
    // Then FORMAT last of all: linked into place, never half written.
    assert_eq!(
        calls[end..],
        [
            "rename_durable meta",
            "write_durable_temp objects/tmp",
            "link_noclobber FORMAT",
            "fsync_dir .",
        ]
    );
}

/// A create removes the `meta.tmp/` an earlier create left through the filesystem seam, where
/// the fault doubles and the crash sweeps reach it (a `remove` of the directory, as the doubles
/// name `FsOps::remove_dir_all`): the staging of a create that crashed before its rename, and
/// the `meta/` of another format's crashed create, which is set aside as `meta.tmp/` over an
/// older staging first. A create without leftovers makes no such call.
#[test]
fn a_create_removes_leftover_staging_through_the_seam() {
    let fresh = create_calls();
    assert!(!fresh.contains(&"remove meta.tmp".to_owned()), "{fresh:?}");

    // 1. Staging alone: removed where the metadata store's create starts, and nothing else
    //    differs from a create without it.
    let staged = create_calls_over(|root| {
        fs::create_dir_all(root.join("meta.tmp/meta")).unwrap();
        fs::write(root.join("meta.tmp/meta/left"), b"a crashed create's").unwrap();
    });
    let (start, _) = meta_create_span(&fresh);
    let mut want = fresh;
    want.insert(start, "remove meta.tmp".to_owned());
    assert_eq!(staged, want);

    // 2. Another format's meta/ beside an older staging: the staging removed, meta/ renamed
    //    over its name, and that removed in turn, before the create stages its own.
    let aside = create_calls_over(|root| {
        drop(LocalRepo::create_as(root, "crashed", StoreFormat::V2).unwrap());
        fs::remove_file(root.join("FORMAT")).unwrap();
        fs::create_dir_all(root.join("meta.tmp/meta")).unwrap();
        fs::write(root.join("meta.tmp/meta/left"), b"an older create's").unwrap();
    });
    let staged = aside
        .iter()
        .position(|call| call == "create_dir_all meta.tmp/meta")
        .unwrap();
    let of_staging: Vec<&str> = aside[..staged]
        .iter()
        .map(String::as_str)
        .filter(|call| call.ends_with(" meta.tmp"))
        .collect();
    assert_eq!(
        of_staging,
        [
            "remove meta.tmp",
            "rename_durable meta.tmp",
            "remove meta.tmp"
        ]
    );
}

/// One run of the create crash sweep: a child creates a store until its k-th filesystem call
/// (of `total`) aborts it. A store must then open only if `FORMAT` is in place, and a create
/// must otherwise pick up where the crashed one stopped; either way the store is fresh and
/// takes a commit. This process opens, creates and commits under the order checker
/// ([`checked`]), as the child ran.
#[cfg(feature = "test-hooks")]
fn create_crashing_at(k: u64, total: u64) {
    let dir = tempfile::tempdir().unwrap();
    let root = utf8_path::from_path_buf(dir.path().join("store")).unwrap();
    let child = run(
        this_test(&test_name!("create_resumes_after_a_crash_at_any_call"))
            .env(CHILD_ROOT, &root)
            .env(CRASH_AT_ENV, k.to_string())
            .env(ORDER_CHECK_ENV, "1"),
    );
    let finished = child.status.success();
    assert_eq!(
        finished,
        k > total,
        "k={k}: {:?}\n{}",
        child.status,
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(finished || child.status.signal() == Some(SIGABRT), "k={k}");

    // The crash at the last call (the store root's sync) comes after FORMAT's link.
    let repo = match LocalRepo::open_with_fs(&root, checked(RealFs::new())) {
        Ok(repo) => {
            assert!(k >= total, "k={k}: a store opened before FORMAT was linked");
            repo
        }
        Err(RepoError::Store(StoreError::Format(_))) => {
            assert!(k < total, "k={k}");
            LocalRepo::create_with_fs(&root, "demo", checked(RealFs::new())).unwrap()
        }
        Err(e) => panic!("k={k}: {e}"),
    };
    let info = repo.info().unwrap();
    assert_eq!((info.name.as_str(), info.changesets), ("demo", 0), "k={k}");
    let id = commit(&repo, &[], vec![put("f", b"after the crash")]);
    assert_eq!(repo.verify(Depth::Deep).unwrap().problems, [], "k={k}");
    let reopened = LocalRepo::open_with_fs(&root, checked(RealFs::new())).unwrap();
    assert_eq!(reopened.info().unwrap(), repo.info().unwrap(), "k={k}");
    assert!(reopened.changeset(id).unwrap().is_some(), "k={k}");
}

#[test]
#[cfg(feature = "test-hooks")]
fn create_resumes_after_a_crash_at_any_call() {
    if let Some(root) = std::env::var(CHILD_ROOT).ok().map(PathBuf::from) {
        // SWARMOPS_TEST_CRASH_AT is set: create's k-th filesystem call aborts the process. The
        // create of the format whose calls `create_calls` counts.
        LocalRepo::create_as(&root, "demo", StoreFormat::V1).unwrap();
        return;
    }
    let calls = create_calls();
    let total = u64::try_from(calls.len()).unwrap();
    // Every call (k counts from 1), except in two runs of alike calls, where the sweep takes
    // the first, the middle and the last two: the 257 directory creations of objects/, and
    // the metadata store's own create, whose own crash sweep covers it call by call. Past the
    // last call, the child finishes.
    let k_of = |call: &str| {
        let at = calls.iter().position(|c| c == call).unwrap();
        u64::try_from(at + 1).unwrap()
    };
    let (meta_start, meta_end) = meta_create_span(&calls);
    let runs = [
        (
            k_of("create_dir_all objects/00"),
            k_of("create_dir_all objects/tmp"),
        ),
        (
            u64::try_from(meta_start + 1).unwrap(),
            u64::try_from(meta_end + 1).unwrap(),
        ),
    ];
    let sampled = |k: u64| {
        runs.iter().all(|&(first, last)| {
            !(first..=last).contains(&k)
                || [first, first.midpoint(last), last - 1, last].contains(&k)
        })
    };
    let ks: Vec<u64> = (1..=total + 1).filter(|&k| sampled(k)).collect();
    // Eight runs at a time, each with a child and a store of its own.
    for at_once in ks.chunks(8) {
        thread::scope(|scope| {
            for &k in at_once {
                scope.spawn(move || create_crashing_at(k, total));
            }
        });
    }
}

/// One snapshot per request (storage spec §8, operations spec §4): what a [`RepoRead`] reads,
/// it reads in one view of the metadata, which later commits and ref moves do not change.
///
/// [`RepoRead`]: swarmops_repo::RepoRead
mod snapshot {
    use swarmops_core::{BlobId, EntryTarget, TreeId};

    use super::*;

    /// A snapshot taken before another handle commits on `main` and moves it still resolves
    /// `main` (with `~N`) to the old head, shows the refs as they were, reads the old head's files
    /// and history, and holds none of what came after; a new snapshot sees the commit and the
    /// move.
    #[test]
    fn a_snapshot_reads_every_revision_of_a_request_in_one_view() {
        let (_dir, root, repo) = new_repo();
        let c1 = commit(&repo, &[], vec![put("f", b"1")]);
        let c2 = commit(&repo, &[c1], vec![put("f", b"2")]);
        repo.cas_ref("main", None, Some(c2), "test/agent").unwrap();

        let snap = repo.snapshot().unwrap();
        // Another handle on the store commits on main and moves it.
        let other = LocalRepo::open(&root).unwrap();
        let c3 = commit(&other, &[c2], vec![put("f", b"3")]);
        other
            .cas_ref("main", Some(c2), Some(c3), "test/other")
            .unwrap();

        assert_eq!(
            snap.resolve("main").unwrap(),
            c2,
            "main as the snapshot saw it"
        );
        assert_eq!(snap.resolve("main~1").unwrap(), c1);
        let main = RefState::new(c2, 1);
        assert_eq!(snap.get_ref("main").unwrap(), Some(main));
        assert_eq!(snap.list_refs().unwrap(), [("main".to_owned(), main)]);
        let info = snap.info().unwrap();
        assert_eq!((info.changesets, info.main), (2, Some(c2)));
        assert_eq!(
            snap.read_blob_at(c2, &path("f")).unwrap(),
            Some((LeafKind::File, blob(b"2"), b"2".to_vec()))
        );
        let log: Vec<ChangesetId> = (snap.log_first_parent(c2, 10).unwrap().iter())
            .map(|cs| cs.id)
            .collect();
        assert_eq!(log, [c2, c1]);
        // What came after the snapshot is not in it.
        assert_eq!(snap.changeset(c3).unwrap(), None);
        let after = c3.to_string();
        assert_not_found(snap.resolve(&after), &after);
        assert_not_found(snap.read_blob_at(c3, &path("f")), &after);

        let fresh = repo.snapshot().unwrap();
        assert_eq!(fresh.resolve("main").unwrap(), c3);
        assert_eq!(fresh.resolve("main~1").unwrap(), c2);
        assert_eq!(fresh.changeset(c3).unwrap().map(|cs| cs.id), Some(c3));
        assert_eq!(fresh.info().unwrap().main, Some(c3));
    }

    /// `entry_at` names what a path holds at a changeset: a file with its kind and blob, a
    /// directory with its tree (the one its parent's listing gives), or nothing, also below a
    /// file or a missing directory. A changeset the store does not hold is `NotFound`.
    #[test]
    fn entry_at_names_what_a_path_holds() {
        let (_dir, _root, repo) = new_repo();
        let id = commit(
            &repo,
            &[],
            vec![
                put("src/lib.rs", b"pub fn f() {}\n"),
                put_as("bin/run", LeafKind::Exec, b"#!/bin/sh\n"),
            ],
        );
        let snap = repo.snapshot().unwrap();
        let at = |p: &str| snap.entry_at(id, &path(p)).unwrap();
        assert_eq!(
            at("src/lib.rs"),
            Some(EntryTarget::Leaf(LeafKind::File, blob(b"pub fn f() {}\n")))
        );
        assert_eq!(
            at("bin/run"),
            Some(EntryTarget::Leaf(LeafKind::Exec, blob(b"#!/bin/sh\n")))
        );
        let listed = snap.list_tree(id, None).unwrap().unwrap();
        let src = listed.iter().find(|entry| entry.name == "src").unwrap();
        assert!(matches!(src.target, EntryTarget::Dir(_)), "{src:?}");
        assert_eq!(at("src"), Some(src.target));
        for nothing in ["README.md", "src/main.rs", "src/lib.rs/x", "docs/a.md"] {
            assert_eq!(at(nothing), None, "{nothing}");
        }
        let unknown = unknown_id();
        assert_not_found(snap.entry_at(unknown, &path("src")), &unknown.to_string());
    }

    /// `tree` and `blob` read an object by id, verified as every object read is: a tree decoded,
    /// a blob's bytes; an id the store lacks, or that names an object of the other kind, is
    /// `MissingObject` with the kind asked for.
    #[test]
    fn tree_and_blob_read_verified_objects_by_id() {
        let (_dir, _root, repo) = new_repo();
        let id = commit(&repo, &[], vec![put("src/lib.rs", b"pub fn f() {}\n")]);
        let snap = repo.snapshot().unwrap();
        let Some(EntryTarget::Dir(src)) = snap.entry_at(id, &path("src")).unwrap() else {
            panic!("src is a directory");
        };
        let tree = snap.tree(src).unwrap();
        let names: Vec<&str> = tree.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["lib.rs"]);
        let lib = blob(b"pub fn f() {}\n");
        assert_eq!(snap.blob(lib).unwrap(), b"pub fn f() {}\n");

        match snap.blob(BlobId::new(src.0)) {
            Err(RepoError::MissingObject { id, kind }) => {
                assert_eq!((id, kind), (src.0, ObjectKind::Blob));
            }
            other => panic!("expected MissingObject, got {other:?}"),
        }
        match snap.tree(TreeId::new(lib.0)) {
            Err(RepoError::MissingObject { id, kind }) => {
                assert_eq!((id, kind), (lib.0, ObjectKind::Tree));
            }
            other => panic!("expected MissingObject, got {other:?}"),
        }
        let absent = hash_object(ObjectKind::Blob, b"never stored");
        match snap.blob(BlobId::new(absent)) {
            Err(RepoError::MissingObject { id, .. }) => assert_eq!(id, absent),
            other => panic!("expected MissingObject, got {other:?}"),
        }
    }
}

/// `read_file_span` and `list_tree_depth`: a part of a file, of which only what is returned is
/// kept while the whole blob is verified, and a listing to a depth, with sizes, that reads the
/// trees it enters and no more.
mod span {
    use swarmops_core::{EntryTarget, TreeId};
    use swarmops_repo::{FileSpan, FileSpanRead, ListedEntry};
    use swarmops_store::Layout;

    use super::*;

    /// `len` bytes that zstd cannot shrink, so that the store keeps them raw.
    fn incompressible(len: usize) -> Vec<u8> {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_le_bytes()[0]
            })
            .collect()
    }

    /// A mebibyte of 16-byte lines numbered from 1 (`line 0000000001\n`): text zstd shrinks.
    fn numbered_lines() -> Vec<u8> {
        (1..=65_536_u32)
            .flat_map(|n| format!("line {n:010}\n").into_bytes())
            .collect()
    }

    /// A repository at `root`, made by `new_repo`, opened again on a `RecordingFs` that names
    /// each call by its path in the store; and the function that returns the calls made since it
    /// last ran.
    fn recorded(root: &Path) -> (LocalRepo, impl Fn() -> Vec<String>) {
        let (recording, calls) = RecordingFs::new();
        let recording = recording.naming_paths_in(root.to_path_buf());
        (
            LocalRepo::open_with_fs(root, Arc::new(recording)).unwrap(),
            calls,
        )
    }

    /// `read objects/<2hex>/<62hex>`: how the recorder names a read of object `id`'s file.
    fn read_of(id: ObjectId) -> String {
        format!("read {}", Layout::new("").object_path(id).display())
    }

    /// Bytes 1000 to 1099 of a mebibyte stored raw and of one stored zstd: those bytes alone, with
    /// the file's kind, blob and size, from one read of the blob's object file (after the
    /// changeset's and the root tree's, which find it). A byte flipped far outside the span is
    /// `Corrupt` all the same: the whole blob is verified.
    #[test]
    fn read_range_keeps_only_what_it_returns_and_verifies_the_whole() {
        let (_dir, root, _) = new_repo();
        let (repo, calls) = recorded(&root);
        let raw = incompressible(1 << 20);
        let text = numbered_lines();
        let cs = commit(
            &repo,
            &[],
            vec![put("raw.bin", &raw), put("text.txt", &text)],
        );
        let layout = layout_of(root.clone());
        let snap = repo.snapshot().unwrap();
        let tree = snap.changeset(cs).unwrap().unwrap().changeset.root;
        for (name, content, enc) in [("raw.bin", &raw, 0_u8), ("text.txt", &text, 1)] {
            let id = blob(content);
            let file = layout.object_path(id.0);
            assert_eq!(fs::read(&file).unwrap()[5], enc, "{name}: raw 0, zstd 1");
            calls();
            let span = FileSpan::Bytes { start: 1000 };
            let got = snap.read_file_span(cs, &path(name), span, 100).unwrap();
            let bytes = content[1000..1100].to_vec();
            let want = FileSpanRead::new(LeafKind::File, id, 1 << 20, 1000, bytes, None);
            assert_eq!(got, Some(want), "{name}");
            assert_eq!(
                calls(),
                [read_of(cs.0), read_of(tree.0), read_of(id.0)],
                "{name}: one FsOps::read of the blob's file"
            );

            let pristine = fs::read(&file).unwrap();
            let mut damaged = pristine.clone();
            let far = damaged.len() * 3 / 4;
            damaged[far] ^= 0x01;
            fs::write(&file, &damaged).unwrap();
            let got = snap.read_file_span(cs, &path(name), span, 100);
            fs::write(&file, &pristine).unwrap();
            match got {
                Err(RepoError::Store(StoreError::Corrupt { id: bad })) => assert_eq!(bad, id.0),
                other => panic!("{name}: expected Corrupt, got {other:?}"),
            }
        }
        // No file there: a directory, or nothing.
        let dir = commit(&repo, &[cs], vec![put("src/lib.rs", b"pub fn f() {}\n")]);
        let snap = repo.snapshot().unwrap();
        for nothing in ["src", "src/main.rs", "raw.bin/x"] {
            let got = snap.read_file_span(dir, &path(nothing), FileSpan::Bytes { start: 0 }, 9);
            assert_eq!(got.unwrap(), None, "{nothing}");
        }
    }

    /// Lines of a zstd mebibyte whose 64 KiB pieces end inside them, and the lines of a range that
    /// exist, by the pieces they came in: the bytes, where they start, and which lines they are.
    #[test]
    fn a_line_span_is_read_across_the_pieces_of_a_stream() {
        let (_dir, _root, repo) = new_repo();
        let text = numbered_lines();
        let short = b"one\ntwo\nthree".to_vec();
        let cs = commit(
            &repo,
            &[],
            vec![put("text.txt", &text), put("short.txt", &short)],
        );
        let snap = repo.snapshot().unwrap();
        let read = |name: &str, first: u64, last: u64, max: u64| {
            let span = FileSpan::Lines { first, last };
            let got = snap.read_file_span(cs, &path(name), span, max).unwrap();
            let got = got.expect("a file");
            (got.start, got.bytes, got.lines)
        };
        // Line n of the text starts at (n - 1) * 16: lines 4095 to 4097 cross 65,536.
        assert_eq!(
            read("text.txt", 4095, 4097, u64::MAX),
            (65_504, text[65_504..65_552].to_vec(), Some((4095, 4097)))
        );
        // Kept up to `max`, while the lines are still counted to the range's end.
        assert_eq!(
            read("text.txt", 4095, 4097, 20),
            (65_504, text[65_504..65_524].to_vec(), Some((4095, 4097)))
        );
        assert_eq!(
            read("text.txt", 65_535, 70_000, u64::MAX),
            (
                1_048_544,
                text[1_048_544..].to_vec(),
                Some((65_535, 65_536))
            )
        );
        assert_eq!(
            read("text.txt", 65_537, 65_537, 9),
            (1 << 20, Vec::new(), None)
        );
        // A last line without a newline is a line; a range before its start holds none.
        assert_eq!(
            read("short.txt", 2, 9, u64::MAX),
            (4, b"two\nthree".to_vec(), Some((2, 3)))
        );
        assert_eq!(read("short.txt", 3, 2, u64::MAX), (13, Vec::new(), None));
    }

    /// A line that a piece's end cuts in two is one line: of 15-byte lines, which no 64 KiB
    /// piece ends on, the lines after the first cut are still numbered by their newlines (line n
    /// starts at (n - 1) * 15), raw and zstd. A reader that counted a line at each piece's end
    /// would be one line ahead from byte 65,536 on.
    #[test]
    fn a_line_cut_by_a_piece_s_end_is_counted_once() {
        let (_dir, _root, repo) = new_repo();
        let text: Vec<u8> = (1..=70_000_u32)
            .flat_map(|n| format!("line {n:09}\n").into_bytes())
            .collect();
        assert_eq!(text.len(), 70_000 * 15);
        assert_ne!((1_usize << 16) % 15, 0, "a piece ends inside a line");
        let cs = commit(&repo, &[], vec![put("text.txt", &text)]);
        let snap = repo.snapshot().unwrap();
        let lines = |first: u64, last: u64| {
            let span = FileSpan::Lines { first, last };
            let got = snap.read_file_span(cs, &path("text.txt"), span, u64::MAX);
            let got = got.unwrap().expect("a file");
            (got.start, got.bytes, got.lines)
        };

        // Line 4370 holds byte 65,536: lines 5000 and 5001 come after the first cut.
        assert_eq!(
            lines(5000, 5001),
            (74_985, text[74_985..75_015].to_vec(), Some((5000, 5001)))
        );
        // The cut line itself, and the last line, after every cut.
        assert_eq!(
            lines(4370, 4370),
            (65_535, text[65_535..65_550].to_vec(), Some((4370, 4370)))
        );
        assert_eq!(
            lines(70_000, 70_001),
            (
                1_049_985,
                text[1_049_985..].to_vec(),
                Some((70_000, 70_000))
            )
        );
    }

    /// A tree made by hand whose file entry names an object of another kind (a tree here) holds
    /// no blob there: the span read and the length are `MissingObject` for a blob of that id,
    /// never the other object's payload or size.
    #[test]
    fn a_file_entry_naming_an_object_of_another_kind_is_a_missing_blob() {
        use swarmops_core::{BlobId, Tree, TreeEntry};
        use swarmops_repo::RawChangeset;
        use swarmops_testkit::repo::signature;

        // 1. A root tree whose file `odd` names the id of a tree the store holds.
        let (_dir, _root, repo) = new_repo();
        let inner = Tree::new(vec![TreeEntry::leaf("f", LeafKind::File, blob(b"f"))]).unwrap();
        let not_a_blob = BlobId::new(inner.id().0);
        let entries = vec![
            TreeEntry::leaf("fine", LeafKind::File, blob(b"f")),
            TreeEntry::leaf("odd", LeafKind::File, not_a_blob),
        ];
        let root = Tree::new(entries).unwrap();
        repo.put_objects(vec![
            (ObjectKind::Blob, b"f".to_vec()),
            (ObjectKind::Tree, inner.encode()),
            (ObjectKind::Tree, root.encode()),
        ])
        .unwrap();
        let raw = RawChangeset::new(
            Vec::new(),
            root.id(),
            signature(),
            signature(),
            b"a tree made by hand".to_vec(),
            Vec::new(),
            Vec::new(),
        );
        let cs = repo.commit_raw(raw).unwrap().outcomes[0].id;
        let snap = repo.snapshot().unwrap();
        let missing_blob = |got: RepoError, what: &str| match got {
            RepoError::MissingObject { id, kind } => {
                assert_eq!((id, kind), (not_a_blob.0, ObjectKind::Blob), "{what}");
            }
            other => panic!("{what}: expected MissingObject, got {other:?}"),
        };

        // 2. Its span and its length are refused; the file beside it reads.
        for span in [
            FileSpan::Bytes { start: 0 },
            FileSpan::Lines { first: 1, last: 1 },
        ] {
            let got = snap.read_file_span(cs, &path("odd"), span, 64);
            missing_blob(got.unwrap_err(), "read_file_span");
            let fine = snap.read_file_span(cs, &path("fine"), span, 64).unwrap();
            assert_eq!(fine.expect("a file").bytes, b"f");
        }
        missing_blob(snap.blob_len(not_a_blob).unwrap_err(), "blob_len");
        assert_eq!(snap.blob_len(blob(b"f")).unwrap(), 1);

        // 3. A listing of the directory, which gives each leaf's size, is refused too.
        let page = snap.list_tree_depth(cs, None, 1, None, 10);
        missing_blob(page.unwrap_err(), "list_tree_depth");
    }

    /// A page of a depth listing reads the changeset, the trees on the way to the listed
    /// directory and those of the directories it enters: none beyond the page to learn that more
    /// follows, and no blob (a leaf's size comes from its object's header). A page that resumes
    /// after a path reads the trees on that path the listing enters.
    #[test]
    fn a_listing_page_reads_the_trees_it_enters_and_no_more() {
        let (_dir, root, _) = new_repo();
        let (repo, calls) = recorded(&root);
        let cs = commit(
            &repo,
            &[],
            vec![
                put("a.txt", b"12345"),
                put("a/b.rs", b"fn b() {}\n"),
                put("a/c/d.md", b"# d\n"),
                put_as("bin/run", LeafKind::Exec, b"#!/bin/sh\n"),
            ],
        );
        let snap = repo.snapshot().unwrap();
        let root_tree = snap.changeset(cs).unwrap().unwrap().changeset.root;
        let dir = |p: &str| match snap.entry_at(cs, &path(p)).unwrap() {
            Some(EntryTarget::Dir(tree)) => tree,
            other => panic!("{p}: {other:?}"),
        };
        let (a, c): (TreeId, TreeId) = (dir("a"), dir("a/c"));
        let listed = |after: Option<&str>, limit: usize| {
            calls();
            let after = after.map(path);
            let page = (snap.list_tree_depth(cs, None, 3, after.as_ref(), limit))
                .unwrap()
                .expect("the root is a directory");
            let paths: Vec<String> = (page.entries.iter())
                .map(|entry| entry.path.to_string())
                .collect();
            (paths, page.truncated, calls())
        };

        // A page that ends at a directory the listing enters: more follow, its tree unread.
        assert_eq!(
            listed(None, 1),
            (
                vec!["a".to_owned()],
                true,
                vec![read_of(cs.0), read_of(root_tree.0)]
            )
        );
        assert_eq!(
            listed(None, 2),
            (
                vec!["a".to_owned(), "a/b.rs".to_owned()],
                true,
                vec![read_of(cs.0), read_of(root_tree.0), read_of(a.0)]
            )
        );
        assert_eq!(
            listed(Some("a/b.rs"), 2),
            (
                vec!["a/c".to_owned(), "a/c/d.md".to_owned()],
                true,
                vec![
                    read_of(cs.0),
                    read_of(root_tree.0),
                    read_of(a.0),
                    read_of(c.0)
                ]
            )
        );
        let page = snap
            .list_tree_depth(cs, Some(&path("a")), 2, None, 10)
            .unwrap()
            .expect("a directory");
        assert!(!page.truncated);
        assert_eq!(
            page.entries,
            [
                ListedEntry::new(
                    path("b.rs"),
                    EntryTarget::Leaf(LeafKind::File, blob(b"fn b() {}\n")),
                    Some(10),
                ),
                ListedEntry::new(path("c"), EntryTarget::Dir(c), None),
                ListedEntry::new(
                    path("c/d.md"),
                    EntryTarget::Leaf(LeafKind::File, blob(b"# d\n")),
                    Some(4),
                ),
            ]
        );
        // A file, or nothing, at the listed path.
        for nothing in ["a.txt", "zz"] {
            let got = snap.list_tree_depth(cs, Some(&path(nothing)), 1, None, 10);
            assert_eq!(got.unwrap(), None, "{nothing}");
        }
    }

    /// `blob_len` says a blob's length from its object's header: no read of the object file, so
    /// not the payload; a blob the store lacks is `MissingObject`.
    #[test]
    fn blob_len_reads_the_header_only() {
        let (_dir, root, _) = new_repo();
        let (repo, calls) = recorded(&root);
        let text = numbered_lines();
        commit(&repo, &[], vec![put("text.txt", &text)]);
        let snap = repo.snapshot().unwrap();
        let id = blob(&text);
        calls();
        assert_eq!(snap.blob_len(id).unwrap(), 1 << 20);
        assert!(!calls().contains(&read_of(id.0)), "the payload was read");
        let missing = blob(b"never stored");
        assert!(matches!(
            snap.blob_len(missing),
            Err(RepoError::MissingObject { .. })
        ));
    }

    /// A window of a 64 MiB blob: the object file is read once, its payload goes by in pieces,
    /// and what comes back is the window, whatever the blob's size (no copy of the payload).
    #[test]
    fn a_window_of_a_big_blob_keeps_only_the_window() {
        let (_dir, root, _) = new_repo();
        let (repo, calls) = recorded(&root);
        let line = "line 0123456789\n";
        let big: Vec<u8> = line.bytes().cycle().take(64 << 20).collect();
        let cs = commit(&repo, &[], vec![put("big.txt", &big)]);
        let snap = repo.snapshot().unwrap();
        let id = blob(&big);
        calls();
        for (span, want_start) in [
            (FileSpan::Bytes { start: 1 << 25 }, 1_u64 << 25),
            (
                FileSpan::Lines {
                    first: 1_000_001,
                    last: 1_000_003,
                },
                16_000_000,
            ),
        ] {
            let got = snap
                .read_file_span(cs, &path("big.txt"), span, 4096)
                .unwrap();
            let got = got.expect("a file");
            assert_eq!((got.size, got.start), (64 << 20, want_start));
            assert!(got.bytes.len() <= 4096, "kept {} bytes", got.bytes.len());
        }
        let reads = calls().into_iter().filter(|c| *c == read_of(id.0)).count();
        assert_eq!(reads, 2, "one read of the object file per window");
    }
}
