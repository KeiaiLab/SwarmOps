//! Materialisation: what an update writes, what it never overwrites, and the volume's rules.

use swarmops_api::{
    StatusAfter, WsCommitReq, WsCreateReq, WsDiscardReq, WsListReq, WsMaterializeReq,
};
use swarmops_ws::state::{self, SWARMWS_DIR, Volume};
use swarmops_ws::{RealFs, lock, materialize};

use crate::fixture::{BARE, Fixture, Put, exec, file, link, tree_holds, tree_of, write};

/// A volume as this host's, which holds all three.
const LINUX: Volume = Volume::new(false, true, true);

/// The request of `ws materialize` adding `paths` to workspace `name`.
fn expand(name: &str, paths: &[&str]) -> WsMaterializeReq {
    let mut out = WsMaterializeReq::new(
        name.to_owned(),
        paths.iter().map(|p| (*p).to_owned()).collect(),
    );
    out.status_after = StatusAfter::None;
    out
}

/// Moves workspace `name` to changeset `to`, under its lock, as a rebase or a land does.
fn update(ctx: &swarmops_ws::Ctx<'_>, name: &str, to: &str) -> Result<(), String> {
    let mut ws = Fixture::open(ctx, name);
    let _held = lock::acquire(&ws.dir).unwrap();
    materialize::update(ctx, &mut ws, to)
        .map(|_| ())
        .map_err(|e| format!("{} {}", e.code, serde_json::Value::Object(e.details)))
}

/// A create writes the tree of its base under its prefixes, and nothing outside them: no other
/// top-level directory, no file of a sibling directory, its own state aside.
#[test]
fn create_materialises_the_prefixes_and_nothing_else() {
    // 1. A tree with three top-level directories and a file at the root.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/lib.rs", "lib\n"),
            Put::Exec("src/bin/run.sh", "#!/bin/sh\n"),
            Put::Link("src/current", "lib.rs"),
            Put::File("docs/a.md", "a\n"),
            Put::File("docs-old/b.md", "b\n"),
            Put::File("README", "readme\n"),
        ],
    );

    // 2. A workspace of `src` and `docs`.
    let info = f.create("w", &base, &["src", "docs/"]);
    assert!(info.created);
    assert_eq!((info.base.as_str(), info.head.as_str()), (&*base, &*base));
    assert_eq!(info.prefixes, ["docs", "src"]);

    // 3. Exactly their files, each of its kind.
    let dir = f.beside("w");
    assert_eq!(
        tree_of(&dir),
        [
            file("docs/a.md", "a\n"),
            exec("src/bin/run.sh", "#!/bin/sh\n"),
            link("src/current", "lib.rs"),
            file("src/lib.rs", "lib\n"),
        ]
    );

    // 4. Its state names the base as what the files stand for, and no intent is left.
    let saved = state::read(&RealFs::new(), &dir).unwrap();
    assert_eq!(saved.materialized, base);
    assert_eq!(saved.target, "main");
    assert!(
        !dir.join(SWARMWS_DIR)
            .join("journal/materialize.json")
            .exists()
    );

    // 5. The same request again is the same workspace.
    let again = f.create("w", &base, &["src", "docs/"]);
    assert!(!again.created);
}

/// An update from one changeset to the next writes the files that changed and removes the ones
/// that went, and touches nothing else: counted by the recording host.
#[test]
#[cfg(feature = "test-hooks")]
fn an_update_writes_only_what_changed() {
    use std::sync::Arc;

    use swarmops_ws::RealHost;
    use swarmops_ws::hostfs::{HostMethod, RecordingHost};

    // 1. A tree of 50 files, a workspace of all of it.
    let f = Fixture::new();
    let names: Vec<String> = (0..50).map(|i| format!("src/m{i:02}.rs")).collect();
    let puts: Vec<Put<'_>> = names.iter().map(|n| Put::File(n, "same\n")).collect();
    let base = f.commit(None, &puts);
    f.create("w", &base, &[]);

    // 2. The next changeset: one file changed, one added, one removed.
    let next = f.commit(
        Some(&base),
        &[
            Put::File("src/m07.rs", "changed\n"),
            Put::File("src/new/added.rs", "new\n"),
            Put::Gone("src/m31.rs"),
        ],
    );

    // 3. The update over a recording host.
    let host = Arc::new(RecordingHost::new(RealHost::default()));
    let ctx = f.ctx_on(host.clone());
    update(&ctx, "w", &next).unwrap();

    // 4. Two writes and one removal, of exactly those paths.
    let dir = f.beside("w");
    let mut written: Vec<String> = host
        .calls_of(HostMethod::WriteFile)
        .iter()
        .map(|p| p.strip_prefix(&dir).unwrap().display().to_string())
        .collect();
    written.sort();
    assert_eq!(written, ["src/m07.rs", "src/new/added.rs"]);
    let removed: Vec<String> = host
        .calls_of(HostMethod::RemoveFile)
        .iter()
        .map(|p| p.strip_prefix(&dir).unwrap().display().to_string())
        .collect();
    assert_eq!(removed, ["src/m31.rs"]);

    // 5. The tree is the new changeset's, and the state says so.
    let tree = tree_of(&dir);
    assert_eq!(tree.len(), 50);
    assert!(tree.contains(&file("src/m07.rs", "changed\n")));
    assert!(tree.contains(&file("src/new/added.rs", "new\n")));
    assert_eq!(
        state::read(&RealFs::new(), &dir).unwrap().materialized,
        next
    );
}

/// An update that would overwrite or remove a file the agent edited, or replace a file the agent
/// added, is `E_WS_DIRTY` naming the paths, and writes nothing.
#[test]
fn an_update_never_overwrites_an_edit() {
    // 1. A workspace, and a next changeset that changes `a`, removes `b` and adds `c`.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("a", "a\n"),
            Put::File("b", "b\n"),
            Put::File("k", "k\n"),
        ],
    );
    f.create("w", &base, &[]);
    let next = f.commit(
        Some(&base),
        &[
            Put::File("a", "a2\n"),
            Put::Gone("b"),
            Put::File("c", "c\n"),
        ],
    );

    // 2. The agent edits `a` and `b`, and adds its own `c`.
    let dir = f.beside("w");
    std::fs::write(dir.join("a"), "mine\n").unwrap();
    std::fs::write(dir.join("b"), "mine too\n").unwrap();
    std::fs::write(dir.join("c"), "my own\n").unwrap();
    let before = tree_of(&dir);

    // 3. Refused, naming the three, and nothing changed on disk or in the state.
    let refused = update(&f.ctx(), "w", &next).unwrap_err();
    assert!(refused.starts_with("E_WS_DIRTY"), "{refused}");
    for path in ["\"a\"", "\"b\"", "\"c\""] {
        assert!(refused.contains(path), "{refused}");
    }
    assert!(!refused.contains("\"k\""), "{refused}");
    assert_eq!(tree_of(&dir), before);
    assert_eq!(
        state::read(&RealFs::new(), &dir).unwrap().materialized,
        base
    );
    assert!(
        !dir.join(SWARMWS_DIR)
            .join("journal/materialize.json")
            .exists()
    );
}

/// A symlink the agent put where the tree has a directory is never written through: the update
/// stops with `E_WS_DIRTY` before writing, and the symlink's target is untouched. A symlink the
/// tree itself had there, which the new tree replaces by a directory, is removed first.
#[test]
#[cfg(unix)]
fn no_write_follows_a_symlink_the_agent_made() {
    // 1. A workspace of `src`; a directory outside it that a link could lead to.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/a/x", "x\n"), Put::Link("src/b", "a")],
    );
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    let outside = f.beside("outside");
    std::fs::create_dir_all(&outside).unwrap();

    // 2. The agent replaces `src/a` with a symlink to the outside directory.
    std::fs::remove_dir_all(dir.join("src/a")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("src/a")).unwrap();

    // 3. An update that writes below `src/a`: refused, nothing written through the link.
    let next = f.commit(Some(&base), &[Put::File("src/a/y", "y\n")]);
    let refused = update(&f.ctx(), "w", &next).unwrap_err();
    assert!(refused.starts_with("E_WS_DIRTY"), "{refused}");
    assert!(refused.contains("src/a"), "{refused}");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

    // 4. The tree's own symlink `src/b`, replaced by a directory: removed, then written.
    std::fs::remove_file(dir.join("src/a")).unwrap();
    std::fs::create_dir(dir.join("src/a")).unwrap();
    std::fs::write(dir.join("src/a/x"), "x\n").unwrap();
    let third = f.commit(
        Some(&next),
        &[Put::Gone("src/b"), Put::File("src/b/z", "z\n")],
    );
    update(&f.ctx(), "w", &third).unwrap();
    assert_eq!(
        tree_of(&dir),
        [
            file("src/a/x", "x\n"),
            file("src/a/y", "y\n"),
            file("src/b/z", "z\n"),
        ]
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

/// An update that removes a file below a symlink the agent made does not remove through it: it
/// stops with `E_WS_DIRTY` naming the link, and the file the link leads to is kept.
#[test]
#[cfg(unix)]
fn no_removal_follows_a_symlink_the_agent_made() {
    // 1. A workspace of `src`; outside it, a file of the same name the link will lead to.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("src/a/x", "x\n")]);
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    let outside = f.beside("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("x"), "x\n").unwrap();

    // 2. The agent replaces `src/a` with a symlink to the outside directory.
    std::fs::remove_dir_all(dir.join("src/a")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("src/a")).unwrap();

    // 3. An update that removes `src/a/x`: refused, the outside file kept.
    let next = f.commit(Some(&base), &[Put::Gone("src/a/x")]);
    let refused = update(&f.ctx(), "w", &next).unwrap_err();
    assert!(refused.starts_with("E_WS_DIRTY"), "{refused}");
    assert!(refused.contains("src/a"), "{refused}");
    assert_eq!(std::fs::read_to_string(outside.join("x")).unwrap(), "x\n");
}

/// On a case-insensitive volume (its record simulated on this host) a tree with two paths that
/// differ only in case is refused before anything is written, naming both: as the prefixes a
/// `ws materialize` adds, and as an update adds them.
#[test]
fn a_case_collision_is_refused_on_a_case_insensitive_volume_naming_both_paths() {
    // 1. A workspace of `src`, on a volume that folds case.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/readme", "r\n"),
            Put::File("lib/Makefile", "a\n"),
            Put::File("lib/makefile", "b\n"),
        ],
    );
    f.create("w", &base, &["src"]);
    let mut volume = LINUX;
    volume.case_insensitive = true;
    f.simulate("w", volume);
    let dir = f.beside("w");
    let before = tree_of(&dir);

    // 2. Adding `lib`: refused, naming both, nothing written, the prefixes unchanged.
    let refused = swarmops_ws::materialize(&f.ctx(), expand("w", &["lib"])).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert_eq!(refused.details["reason"], "case_collision");
    assert_eq!(
        refused.details["paths"],
        serde_json::json!([["lib/Makefile", "lib/makefile"]])
    );
    assert_eq!(tree_of(&dir), before);
    assert_eq!(state::read(&RealFs::new(), &dir).unwrap().prefixes, ["src"]);

    // 3. An update that adds `src/README` beside `src/readme`: refused the same way.
    let next = f.commit(Some(&base), &[Put::File("src/README", "R\n")]);
    let refused = update(&f.ctx(), "w", &next).unwrap_err();
    assert!(refused.starts_with("E_WS_UNPORTABLE"), "{refused}");
    assert!(
        refused.contains("src/README") && refused.contains("src/readme"),
        "{refused}"
    );
    assert_eq!(tree_of(&dir), before);
}

/// On Windows a name the platform cannot hold is refused before anything is written.
#[test]
#[cfg(windows)]
fn a_windows_name_is_refused_before_anything_is_written() {
    // 1. A tree with a device name below a prefix.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/ok", "ok\n"), Put::File("src/aux.txt", "x\n")],
    );

    // 2. Refused at create, naming it, and no file written.
    let refused = f.create_in(&f.ctx(), "w", &base, &["src"]).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert_eq!(refused.details["reason"], "windows_name");
    assert_eq!(refused.details["paths"], serde_json::json!(["src/aux.txt"]));
    assert!(!f.beside("w").join("src").exists());
}

/// Where symlinks cannot be made (Windows by default), a symlink is a plain file holding its
/// target.
#[test]
#[cfg(windows)]
fn a_symlink_is_a_plain_file_holding_its_target_where_links_cannot_be_made() {
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("a", "a\n"), Put::Link("l", "a")]);
    f.create("w", &base, &[]);
    assert_eq!(tree_of(&f.beside("w")), [file("a", "a\n"), file("l", "a")]);
}

/// The same rule on a volume record without symlinks, simulated on this host: the symlink a
/// `ws materialize` adds is a plain file holding its target, and an update over it is no edit.
#[test]
fn a_symlink_is_a_plain_file_on_a_volume_without_links() {
    // 1. A workspace of `src`, on a volume without symlinks.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/a", "a\n"), Put::Link("lib/l", "../src/a")],
    );
    f.create("w", &base, &["src"]);
    let mut volume = LINUX;
    volume.symlinks = false;
    f.simulate("w", volume);

    // 2. `lib` added: its link is a file holding the target.
    swarmops_ws::materialize(&f.ctx(), expand("w", &["lib"])).unwrap();
    let dir = f.beside("w");
    assert_eq!(
        tree_of(&dir),
        [file("lib/l", "../src/a"), file("src/a", "a\n")]
    );

    // 3. The link retargeted: the file is the tree's, so the update rewrites it.
    let next = f.commit(Some(&base), &[Put::Link("lib/l", "../src")]);
    update(&f.ctx(), "w", &next).unwrap();
    assert!(tree_of(&dir).contains(&file("lib/l", "../src")));
}

/// On a volume without the executable bit (simulated), an executable is written as a plain file:
/// its mode lives in the tree the workspace records, not on the host, so the host's mode is no
/// edit and an update over it goes through.
#[test]
#[cfg(unix)]
fn exec_mode_lives_in_the_index_on_a_volume_without_the_bit() {
    // 1. A workspace of `src`, on a volume without the bit.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/a", "a\n"),
            Put::Exec("tools/run", "#!/bin/sh\n"),
        ],
    );
    f.create("w", &base, &["src"]);
    let mut volume = LINUX;
    volume.exec_bit = false;
    f.simulate("w", volume);

    // 2. `tools` added: the executable is a plain file there.
    swarmops_ws::materialize(&f.ctx(), expand("w", &["tools"])).unwrap();
    let dir = f.beside("w");
    assert!(tree_of(&dir).contains(&file("tools/run", "#!/bin/sh\n")));

    // 3. Its content changed, its mode kept: the update writes it, still without the bit.
    let next = f.commit(
        Some(&base),
        &[Put::Exec("tools/run", "#!/bin/sh\nexit 0\n")],
    );
    update(&f.ctx(), "w", &next).unwrap();
    assert!(tree_of(&dir).contains(&file("tools/run", "#!/bin/sh\nexit 0\n")));

    // 4. On this host's own volume the bit is written.
    f.create("x", &next, &["tools"]);
    assert_eq!(
        tree_of(&f.beside("x")),
        [exec("tools/run", "#!/bin/sh\nexit 0\n")]
    );
}

/// The three trees the reserved name must refuse: at the top, below a directory, and in another
/// ASCII case, each as its path to the reserved directory and the file it holds.
const RESERVED_TREES: [(&str, &str); 3] = [
    (".SWARMWS", ".SWARMWS/x"),
    ("src/.swarmws", "src/.swarmws/y"),
    ("src/.SwarmWs", "src/.SwarmWs/z"),
];

/// A tree holding `.swarmws` as a component, at any depth and in any ASCII case, is refused on
/// every platform, before anything is written; a name that only resembles it is an ordinary
/// directory.
#[test]
fn the_swarmws_name_is_reserved_at_any_depth_and_case() {
    // 1. Each reserved tree alone, in a store of its own: refused, naming the path, with no
    //    directory made and no workspace registered.
    for (_, path) in RESERVED_TREES {
        let f = Fixture::new();
        let base = f.commit(None, &[Put::File(path, "x\n"), Put::File("lib/a", "a\n")]);
        let name = "w";
        let refused = f.create_in(&f.ctx(), name, &base, &[]).unwrap_err();
        assert_eq!(refused.code, "E_WS_UNPORTABLE", "{path}: {refused:?}");
        assert_eq!(refused.details["reason"], "reserved_name", "{path}");
        assert_eq!(
            refused.details["paths"],
            serde_json::json!([path]),
            "{path}"
        );
        assert!(!f.beside(name).exists(), "{path}");
        let listed = swarmops_ws::list(&f.ctx(), WsListReq::default()).unwrap();
        assert!(listed.workspaces.is_empty(), "{path}: {listed:?}");
    }

    // 2. Names that only resemble it are written.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/swarmws/y", "y\n"),
            Put::File("src/.swarmws.bak/y", "b\n"),
        ],
    );
    f.create("ok", &base, &[]);
    assert_eq!(
        tree_of(&f.beside("ok")),
        [
            file("src/.swarmws.bak/y", "b\n"),
            file("src/swarmws/y", "y\n"),
        ]
    );
}

/// A workspace moved onto a tree holding the reserved name, by a rebase's update or by
/// `ws materialize` of the directory, is refused with its files and its state unchanged.
#[test]
fn moving_onto_a_reserved_tree_is_refused() {
    // Each tree in a store of its own: `main` moves along with every commit.
    for (i, (dir_path, path)) in RESERVED_TREES.iter().enumerate() {
        // 1. A workspace of the whole clean base, to be moved onto a tree that holds the reserved
        //    name.
        let f = Fixture::new();
        let clean = f.commit(None, &[Put::File("lib/a", "a\n")]);
        let reserved = f.commit(Some(&clean), &[Put::File(path, "x\n")]);
        let name = format!("u{i}");
        f.create(&name, &clean, &[]);
        let dir = f.beside(&name);
        let files = tree_of(&dir);
        let saved = state::read(&RealFs::new(), &dir).unwrap();

        // 2. An update onto it, as a rebase does: refused, nothing changed.
        let err = update(&f.ctx(), &name, &reserved).unwrap_err();
        assert!(err.starts_with("E_WS_UNPORTABLE"), "{path}: {err}");
        assert!(err.contains("reserved_name"), "{path}: {err}");
        assert_eq!(tree_of(&dir), files, "{path}");
        assert_eq!(state::read(&RealFs::new(), &dir).unwrap(), saved, "{path}");

        // 3. A workspace of the clean prefix on that tree, widened onto the reserved directory.
        let wide = format!("m{i}");
        f.create(&wide, &reserved, &["lib"]);
        let dir = f.beside(&wide);
        let files = tree_of(&dir);
        let saved = state::read(&RealFs::new(), &dir).unwrap();
        let err = swarmops_ws::materialize(&f.ctx(), expand(&wide, &[dir_path])).unwrap_err();
        assert_eq!(err.code, "E_WS_UNPORTABLE", "{path}: {err:?}");
        assert_eq!(err.details["reason"], "reserved_name", "{path}");
        assert_eq!(tree_of(&dir), files, "{path}");
        assert_eq!(state::read(&RealFs::new(), &dir).unwrap(), saved, "{path}");
    }
}

/// A materialisation killed at any call of the host or of the durable files' layer is finished
/// by the next open (or, killed before the workspace's state exists, by the same create again):
/// afterwards the tree is the base's, whole, and no intent is left.
#[test]
#[cfg(feature = "test-hooks")]
#[ignore = "slow, ~30 s: a child process per host and fs call of a 100-file create"]
fn a_killed_materialisation_finishes_on_the_next_open() {
    let test = swarmops_testkit::test_name!("a_killed_materialisation_finishes_on_the_next_open");
    killed::sweep(&test, 1);
}

/// The same sweep at every call of the durable files' layer and every 25th of the host's (and
/// its last): the share of it the gate runs.
#[test]
#[cfg(feature = "test-hooks")]
fn a_killed_materialisation_finishes_on_the_next_open_sampled() {
    let test =
        swarmops_testkit::test_name!("a_killed_materialisation_finishes_on_the_next_open_sampled");
    killed::sweep(&test, 25);
}

/// The crash sweep of a create, run by the two tests above.
#[cfg(feature = "test-hooks")]
mod killed {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use swarmops_api::{Identity, WsCreateReq};
    use swarmops_ops::LocalOps;
    use swarmops_store::utf8_path;
    use swarmops_store::{CrashAtFs, FsOps};
    use swarmops_testkit::child;
    use swarmops_ws::hostfs::CrashAtHost;
    use swarmops_ws::workspace::{Locate, Workspace};
    use swarmops_ws::{Ctx, HostFs, RealHost};

    use super::*;
    use crate::fixture::AGENT;

    /// The variables that make a run of a sweep's test the child that crashes.
    const STORE: &str = "SWARMOPS_WS_TEST_STORE";
    const CUT: &str = "SWARMOPS_WS_TEST_CUT";

    /// How many children run at once.
    const PARALLEL: usize = 8;

    /// A tree row of [`tree_of`].
    type Row = (String, char, String);

    /// Kills a create of 100 files at each call (every `stride`-th of the host's, and its last)
    /// in a child process, a run of `test`, then finishes it; in that child, makes the create
    /// and dies.
    pub(super) fn sweep(test: &str, stride: u64) {
        // 1. In the child: the create, over a layer that aborts at call k.
        if let (Ok(root), Ok(cut)) = (std::env::var(STORE), std::env::var(CUT)) {
            crash(&root, &cut);
            return;
        }

        // 2. A store with 100 files in 10 directories, and the tree a workspace of it holds.
        let f = Fixture::new();
        let names: Vec<String> = (0..100).map(|i| format!("d{}/f{i:03}", i % 10)).collect();
        let puts: Vec<Put<'_>> = names.iter().map(|n| Put::File(n, n)).collect();
        let base = f.commit(None, &puts);
        f.create("probe", &base, &[]);
        let expected = tree_of(&f.beside("probe"));

        // 3. How many calls a create makes on each layer, counted by the doubles with no cut.
        let counting_host = Arc::new(CrashAtHost::new(RealHost::default(), 0));
        let counting_fs = Arc::new(CrashAtFs::new(RealFs::new(), 0));
        let ctx = f.ctx_with(counting_host.clone(), counting_fs.clone());
        swarmops_ws::create(&ctx, request(utf8_path::text(&f.root), "count")).unwrap();
        let (host_calls, fs_calls) = (counting_host.calls(), counting_fs.calls());
        assert!(host_calls > 100 && fs_calls > 4, "{host_calls} {fs_calls}");

        // 4. A child killed at each cut, then the workspace finished: eight at a time, each
        //    thread with its own handle on the store.
        let cuts: Vec<(&str, u64)> = (1..=host_calls)
            .filter(|k| (k - 1) % stride == 0 || *k == host_calls)
            .map(|k| ("host", k))
            .chain((1..=fs_calls).map(|k| ("fs", k)))
            .collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..PARALLEL {
                scope.spawn(|| {
                    let ops = LocalOps::open(&f.root).unwrap();
                    let ctx = ctx_on(
                        &ops,
                        utf8_path::text(&f.root),
                        Arc::new(RealHost::default()),
                        Arc::new(RealFs::new()),
                    );
                    while let Some(&(layer, k)) = cuts.get(next.fetch_add(1, Ordering::SeqCst)) {
                        cut_and_recover(test, &f, &ctx, (layer, k), &expected);
                    }
                });
            }
        });
    }

    /// The child's part: the create of the workspace `cut` (`<layer>:<k>:<name>`) names, on the
    /// store at `root`, over `layer` aborting at its call `k`.
    fn crash(root: &str, cut: &str) {
        // 1. The cut.
        let mut parts = cut.splitn(3, ':');
        let layer = parts.next().unwrap();
        let k = parts.next().unwrap().parse().unwrap();
        let name = parts.next().unwrap();

        // 2. The create over the layer that aborts.
        let ops = LocalOps::open(Path::new(root)).unwrap();
        let (host, fs): (Arc<dyn HostFs>, Arc<dyn FsOps>) = match layer {
            "host" => (
                Arc::new(CrashAtHost::new(RealHost::default(), k)),
                Arc::new(RealFs::new()),
            ),
            _ => (
                Arc::new(RealHost::default()),
                Arc::new(CrashAtFs::new(RealFs::new(), k)),
            ),
        };
        let ctx = ctx_on(&ops, root, host, fs);
        let _ = swarmops_ws::create(&ctx, request(root, name));
    }

    /// Kills a child (a run of `test`) creating workspace `<layer>-<k>` at call `k` of `layer`,
    /// then opens the workspace (or creates it again) through `ctx` and finds the tree whole.
    fn cut_and_recover(test: &str, f: &Fixture, ctx: &Ctx<'_>, cut: (&str, u64), expected: &[Row]) {
        // 1. The child, killed.
        let (layer, k) = cut;
        let name = format!("{layer}-{k}");
        let out = child::run(
            child::this_test(test)
                .env(STORE, utf8_path::text(&f.root))
                .env(CUT, format!("{layer}:{k}:{name}")),
        );
        assert!(!out.status.success(), "{name}: the child was not killed");

        // 2. The next open finishes it; before its state exists, the same create does.
        let dir = f.beside(&name);
        if state::path_in(&dir).exists() {
            Workspace::open(ctx, Locate::Name(name.clone())).unwrap();
        } else {
            swarmops_ws::create(ctx, request(utf8_path::text(&f.root), &name)).unwrap();
        }
        assert_eq!(tree_of(&dir), expected, "{name}");
        let intent = dir.join(SWARMWS_DIR).join("journal/materialize.json");
        assert!(!intent.exists(), "{name}");
    }

    /// A context on the store `ops` at `root`, over `host` and `fs`.
    fn ctx_on<'a>(
        ops: &'a LocalOps,
        root: &str,
        host: Arc<dyn HostFs>,
        fs: Arc<dyn FsOps>,
    ) -> Ctx<'a> {
        Ctx::new(
            ops,
            root.into(),
            Some(Identity::parse(AGENT).unwrap()),
            fs,
            host,
        )
    }

    /// The create of workspace `name` beside the store at `root`, of the whole of `main`.
    fn request(root: &str, name: &str) -> WsCreateReq {
        let dir = Path::new(root).parent().unwrap().join(name);
        let mut out = WsCreateReq::new(name.to_owned());
        out.path = Some(dir.display().to_string());
        out.base = "main".into();
        out.all = true;
        out.status_after = StatusAfter::None;
        out
    }
}

/// While one mutation holds a workspace's lock, another waits its 5 s and fails with
/// `E_WS_LOCKED`, retryable, having changed nothing.
#[test]
fn the_lock_refuses_a_second_mutation_with_ws_locked() {
    // 1. A workspace with an edit, its lock held.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("a", "a\n")]);
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    std::fs::write(dir.join("a"), "edit\n").unwrap();
    let held = lock::acquire(&dir).unwrap();

    // 2. A discard meanwhile: locked out, the edit kept.
    let started = std::time::Instant::now();
    let mut req = WsDiscardReq::new("w".to_owned());
    req.paths = vec!["a".to_owned()];
    req.status_after = StatusAfter::None;
    let refused = swarmops_ws::discard(&f.ctx(), req.clone()).unwrap_err();
    assert_eq!(refused.code, "E_WS_LOCKED", "{refused:?}");
    assert!(refused.retryable);
    assert!(started.elapsed() >= lock::LOCK_WAIT);
    assert_eq!(std::fs::read_to_string(dir.join("a")).unwrap(), "edit\n");

    // 3. Once the lock is let go, the same discard goes through.
    drop(held);
    swarmops_ws::discard(&f.ctx(), req).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a")).unwrap(), "a\n");
}

/// `ws discard <path>` restores a file from the head: an edit, a removal, a mode change and a
/// file put where a directory was; a file the agent added and names is removed; other paths
/// are left as they are.
#[test]
#[cfg(unix)]
fn discard_restores_a_path_from_head() {
    use std::os::unix::fs::PermissionsExt;

    // 1. A workspace, and the agent's changes.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("a", "a\n"),
            Put::File("b", "b\n"),
            Put::Exec("x", "x\n"),
            Put::File("d/e", "e\n"),
            Put::File("keep", "k\n"),
        ],
    );
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    std::fs::write(dir.join("a"), "edit\n").unwrap();
    std::fs::remove_file(dir.join("b")).unwrap();
    std::fs::set_permissions(dir.join("x"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::remove_dir_all(dir.join("d")).unwrap();
    std::fs::write(dir.join("d"), "a file now\n").unwrap();
    std::fs::write(dir.join("new"), "added\n").unwrap();
    std::fs::write(dir.join("keep"), "kept edit\n").unwrap();

    // 2. Discarded by name: each restored, `keep` not named and left.
    let mut req = WsDiscardReq::new("w".to_owned());
    req.paths = ["a", "b", "x", "d", "new"].map(str::to_owned).to_vec();
    req.status_after = StatusAfter::None;
    let resp = swarmops_ws::discard(&f.ctx(), req).unwrap();
    assert_eq!(resp.discarded, ["a", "b", "d", "d/e", "new", "x"]);
    assert_eq!(
        tree_of(&dir),
        [
            file("a", "a\n"),
            file("b", "b\n"),
            file("d/e", "e\n"),
            file("keep", "kept edit\n"),
            exec("x", "x\n"),
        ]
    );

    // 3. Nothing to restore: nothing discarded.
    let mut req = WsDiscardReq::new("w".to_owned());
    req.paths = vec!["a".to_owned()];
    req.status_after = StatusAfter::None;
    let again = swarmops_ws::discard(&f.ctx(), req).unwrap();
    assert_eq!(again.discarded, Vec::<String>::new());
}

/// `ws discard <path>` of a file the head lacks, below a symlink the agent made, does not
/// remove through it: `E_WS_DIRTY` naming the link, and the file the link leads to is kept.
#[test]
#[cfg(unix)]
fn discard_follows_no_symlink_the_agent_made() {
    // 1. A workspace of `src`; outside it, a file the link will lead to.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("src/a/x", "x\n")]);
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    let outside = f.beside("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("precious"), "p\n").unwrap();

    // 2. The agent replaces `src/a` with a symlink to the outside directory.
    std::fs::remove_dir_all(dir.join("src/a")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("src/a")).unwrap();

    // 3. A discard of `src/a/precious`: refused, the outside file kept.
    let mut req = WsDiscardReq::new("w".to_owned());
    req.paths = vec!["src/a/precious".to_owned()];
    req.status_after = StatusAfter::None;
    let refused = swarmops_ws::discard(&f.ctx(), req).unwrap_err();
    assert_eq!(refused.code, "E_WS_DIRTY", "{refused:?}");
    assert_eq!(refused.details["paths"], serde_json::json!(["src/a"]));
    assert_eq!(
        std::fs::read_to_string(outside.join("precious")).unwrap(),
        "p\n"
    );
}

/// A tree deeper than one listing reaches (64 levels below a prefix) is listed again from the
/// deepest directory, so a create writes its deepest file, and an update reaches it too.
#[test]
fn an_update_lists_a_tree_deeper_than_64_levels() {
    // 1. A file 70 directories down.
    let f = Fixture::new();
    let dirs: Vec<String> = (0..70).map(|i| format!("d{i}")).collect();
    let deep = format!("{}/leaf", dirs.join("/"));
    let base = f.commit(None, &[Put::File(&deep, "deep\n"), Put::File("top", "t\n")]);

    // 2. A create of the whole tree writes it.
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    assert_eq!(tree_of(&dir), [file(&deep, "deep\n"), file("top", "t\n")]);

    // 3. So does an update that changes it, and a create below the first directory.
    let next = f.commit(Some(&base), &[Put::File(&deep, "deeper\n")]);
    update(&f.ctx(), "w", &next).unwrap();
    assert!(tree_of(&dir).contains(&file(&deep, "deeper\n")));
    f.create("v", &next, &["d0"]);
    assert_eq!(tree_of(&f.beside("v")), [file(&deep, "deeper\n")]);
}

/// A host path the workspace crate is handed that is not UTF-8 is `E_INVALID_ARG`, at its
/// boundary; a relative one too.
#[test]
#[cfg(unix)]
fn a_non_utf8_path_is_invalid_arg() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let raw = std::path::Path::new(OsStr::from_bytes(b"/tmp/ws-\xff"));
    let refused = swarmops_ws::workspace::host_path(raw).unwrap_err();
    assert_eq!(refused.code, "E_INVALID_ARG", "{refused:?}");
    let relative = swarmops_ws::workspace::host_path(std::path::Path::new("ws")).unwrap_err();
    assert_eq!(relative.code, "E_INVALID_ARG", "{relative:?}");
    let fine = swarmops_ws::workspace::host_path(std::path::Path::new("/tmp/ws")).unwrap();
    assert_eq!(fine, std::path::Path::new("/tmp/ws"));
}

/// `ws create` with neither prefixes nor `all` answers `all` and writes `"all": true` to
/// `workspace.json`, read raw.
#[test]
fn a_bare_create_answers_and_stores_all() {
    // 1. Made with no prefix and no `all`.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("src/a.txt", "a\n")]);
    let dir = f.beside("w");
    let mut req = WsCreateReq::new("w".to_owned());
    req.path = Some(dir.display().to_string());
    req.base = base.as_str().into();
    req.status_after = StatusAfter::None;
    let made = swarmops_ws::create(&f.ctx(), req).unwrap();

    // 2. The answer and the file both say the whole tree.
    assert_eq!(
        (made.created, made.all, made.prefixes.len()),
        (true, true, 0)
    );
    let wire: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state::path_in(&dir)).unwrap()).unwrap();
    assert_eq!(wire["all"], true, "{wire}");
    assert_eq!(wire["prefixes"], serde_json::json!([]), "{wire}");
}

/// A workspace with neither prefixes nor `all` asked for holds the whole tree, as `ws create`
/// wrote it, and so does one an older build wrote as `all` false: it reads as `all`, the same
/// create again is the same workspace, `ws materialize` adds nothing to it, `ws discard` takes
/// any path, a commit meets no outside edit, and the state it writes back says `all`.
#[test]
fn a_bare_workspace_holds_the_whole_tree() {
    for how in BARE {
        // 1. A workspace with no prefixes: read as the whole tree.
        let f = Fixture::new();
        let base = f.commit(
            None,
            &[
                Put::File("README", "readme\n"),
                Put::File("docs/d.md", "d\n"),
                Put::File("src/a.txt", "a\n"),
            ],
        );
        let dir = f.create_bare("w", &base, how);
        let saved = state::read(&RealFs::new(), &dir).unwrap();
        assert_eq!((saved.all, saved.prefixes.len()), (true, 0), "{how:?}");

        // 2. The same create again: the same workspace.
        let mut again = WsCreateReq::new("w".to_owned());
        again.path = Some(dir.display().to_string());
        again.base = base.as_str().into();
        again.status_after = StatusAfter::None;
        let again = swarmops_ws::create(&f.ctx(), again).unwrap();
        assert_eq!((again.created, again.all), (false, true), "{how:?}");

        // 3. `ws materialize src`: nothing added, the prefixes still none.
        let done = swarmops_ws::materialize(&f.ctx(), expand("w", &["src"])).unwrap();
        assert_eq!(done.materialized, Vec::<String>::new(), "{how:?}");
        let saved = state::read(&RealFs::new(), &dir).unwrap();
        assert_eq!((saved.all, saved.prefixes.len()), (true, 0), "{how:?}");

        // 4. `ws discard README`: restored.
        write(&dir, "README", "edited\n");
        let mut discard = WsDiscardReq::new("w".to_owned());
        discard.paths = vec!["README".to_owned()];
        discard.status_after = StatusAfter::None;
        let done = swarmops_ws::discard(&f.ctx(), discard).unwrap();
        assert_eq!(done.discarded, ["README"], "{how:?}");
        assert_eq!(
            std::fs::read_to_string(dir.join("README")).unwrap(),
            "readme\n"
        );

        // 5. An edit beside `src` commits, and the state written back says `all`.
        write(&dir, "docs/d.md", "edited\n");
        let mut commit = WsCommitReq::new("w".to_owned(), "docs".to_owned());
        commit.status_after = StatusAfter::None;
        let done = swarmops_ws::commit(&f.ctx(), commit).unwrap();
        assert_eq!(done.files_changed, 1, "{how:?}");
        let wire: serde_json::Value =
            serde_json::from_slice(&std::fs::read(state::path_in(&dir)).unwrap()).unwrap();
        assert_eq!(wire["all"], true, "{how:?}");
    }
}

/// The intent file of workspace `dir`.
fn intent_of(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join(SWARMWS_DIR).join("journal/materialize.json")
}

/// A sparse create holds the `.gitignore` and `.swarmignore` of each directory above its
/// prefixes, as prefixes, and no other file of those directories (the M15 design §5a).
#[test]
fn create_also_holds_the_ignore_files_above_its_prefixes() {
    // 1. Ignore files at the root, above the prefix, and in a sibling directory.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File(".gitignore", "*.log\n"),
            Put::File("crates/.swarmignore", "tmp/\n"),
            Put::File("crates/a/x.rs", "x\n"),
            Put::File("docs/.gitignore", "*.html\n"),
        ],
    );

    // 2. A workspace of `crates/a`: the two above it join the prefixes.
    let info = f.create("w", &base, &["crates/a"]);
    assert_eq!(
        info.prefixes,
        [".gitignore", "crates/.swarmignore", "crates/a"]
    );

    // 3. On disk: those two and the prefix's file; nothing of `docs`.
    let dir = f.beside("w");
    assert_eq!(
        tree_of(&dir),
        [
            file(".gitignore", "*.log\n"),
            file("crates/.swarmignore", "tmp/\n"),
            file("crates/a/x.rs", "x\n"),
        ]
    );
}

/// `ws materialize` of a new prefix adds the ignore files above it too, and writes them.
#[test]
fn materialize_adds_the_ignore_files_above_a_new_prefix() {
    // 1. A workspace of `src`; `docs/.gitignore` above `docs/api`.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/a.rs", "a\n"),
            Put::File("docs/.gitignore", "*.html\n"),
            Put::File("docs/api/a.md", "a\n"),
        ],
    );
    f.create("w", &base, &["src"]);

    // 2. `docs/api` added: with `docs/.gitignore`, both written.
    let done = swarmops_ws::materialize(&f.ctx(), expand("w", &["docs/api"])).unwrap();
    assert_eq!(done.materialized, ["docs/.gitignore", "docs/api"]);
    let dir = f.beside("w");
    assert_eq!(
        tree_of(&dir),
        [
            file("docs/.gitignore", "*.html\n"),
            file("docs/api/a.md", "a\n"),
            file("src/a.rs", "a\n"),
        ]
    );
    let saved = state::read(&RealFs::new(), &dir).unwrap();
    assert_eq!(saved.prefixes, ["docs/.gitignore", "docs/api", "src"]);
}

/// A path the tree lacks that is on disk, its parent the root or a directory of the tree, joins
/// the prefixes with nothing written; the next commit holds it.
#[test]
fn a_new_path_joins_the_prefixes_with_nothing_written() {
    // 1. A workspace of `src`; the agent's new file at the root and in `docs`, a directory of
    //    the tree outside the prefixes.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/a.rs", "a\n"), Put::File("docs/d.md", "d\n")],
    );
    f.create("w", &base, &["src"]);
    let dir = f.beside("w");
    write(&dir, "notes.txt", "notes\n");
    write(&dir, "docs/new.md", "new\n");
    let before = tree_of(&dir);

    // 2. Both added: no byte written, the agent's files as they were.
    let done =
        swarmops_ws::materialize(&f.ctx(), expand("w", &["notes.txt", "docs/new.md"])).unwrap();
    assert_eq!(done.materialized, ["docs/new.md", "notes.txt"]);
    assert_eq!(done.bytes, 0);
    assert_eq!(tree_of(&dir), before);
    let saved = state::read(&RealFs::new(), &dir).unwrap();
    assert_eq!(saved.prefixes, ["docs/new.md", "notes.txt", "src"]);

    // 3. The next commit holds both.
    let mut req = WsCommitReq::new("w".to_owned(), "new".to_owned());
    req.status_after = StatusAfter::None;
    let committed = swarmops_ws::commit(&f.ctx(), req).unwrap();
    assert!(tree_holds(&f, &committed.changeset, "notes.txt"));
    assert!(tree_holds(&f, &committed.changeset, "docs/new.md"));
}

/// A new path without a parent (a directory neither the tree nor the prefixes hold, or a file
/// of the tree), or one not on disk, is still `E_PATH_NOT_FOUND` naming it, and nothing changes.
#[test]
fn a_new_path_without_a_parent_is_still_not_found() {
    // 1. A workspace of `src`; the agent's file two directories deep in a new directory, and
    //    one below `README.md`, a file of the tree that is a directory on disk.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/a.rs", "a\n"), Put::File("README.md", "r\n")],
    );
    f.create("w", &base, &["src"]);
    let dir = f.beside("w");
    write(&dir, "nope/deeper/x", "x\n");
    write(&dir, "README.md/x", "x\n");
    let files = tree_of(&dir);
    let saved = std::fs::read(state::path_in(&dir)).unwrap();

    // 2. Each refused, naming its path; nothing changed, no intent.
    for path in ["nope/deeper/x", "README.md/x", "srcc"] {
        let refused = swarmops_ws::materialize(&f.ctx(), expand("w", &[path])).unwrap_err();
        assert_eq!(refused.code, "E_PATH_NOT_FOUND", "{path}: {refused:?}");
        assert_eq!(refused.details["path"], path);
        assert_eq!(tree_of(&dir), files, "{path}");
        assert_eq!(
            std::fs::read(state::path_in(&dir)).unwrap(),
            saved,
            "{path}"
        );
        assert!(!intent_of(&dir).exists(), "{path}");
    }
}

/// A new path meets the portability rules before anything is written: the reserved name, and a
/// case collision on a volume that folds case.
#[test]
fn a_new_path_meets_the_portability_rules() {
    // 1. The reserved name at the root, on disk: the agent's file, or on a host that folds case
    //    the workspace's own directory, which answers to the name there.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/a.rs", "a\n"), Put::File("notes.txt", "n\n")],
    );
    f.create("w", &base, &["src"]);
    let dir = f.beside("w");
    if !f.folds_case() {
        write(&dir, ".SWARMWS", "x\n");
    }
    let files = tree_of(&dir);
    let saved = std::fs::read(state::path_in(&dir)).unwrap();
    let refused = swarmops_ws::materialize(&f.ctx(), expand("w", &[".SWARMWS"])).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert_eq!(refused.details["reason"], "reserved_name");
    assert_eq!(tree_of(&dir), files);
    assert_eq!(std::fs::read(state::path_in(&dir)).unwrap(), saved);
    assert!(!intent_of(&dir).exists());

    // 2. On a volume that folds case, `Notes.txt` beside the tree's `notes.txt`.
    f.create("c", &base, &["notes.txt", "src"]);
    let mut volume = LINUX;
    volume.case_insensitive = true;
    f.simulate("c", volume);
    let dir = f.beside("c");
    write(&dir, "Notes.txt", "N\n");
    let files = tree_of(&dir);
    let saved = std::fs::read(state::path_in(&dir)).unwrap();
    let refused = swarmops_ws::materialize(&f.ctx(), expand("c", &["Notes.txt"])).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert_eq!(refused.details["reason"], "case_collision");
    assert_eq!(tree_of(&dir), files);
    assert_eq!(std::fs::read(state::path_in(&dir)).unwrap(), saved);
    assert!(!intent_of(&dir).exists());
}

/// A new path whose case folds onto a tree path the same request adds collides on a volume that
/// folds case, though the workspace does not hold that tree path yet; nothing is written.
#[test]
fn a_new_path_collides_with_a_path_the_request_adds() {
    // 1. A workspace of `src` on a volume that folds case; the agent's `Notes.txt` beside the
    //    tree's `notes.txt`, which is off the prefixes.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[Put::File("src/a.rs", "a\n"), Put::File("notes.txt", "n\n")],
    );
    f.create("c", &base, &["src"]);
    let mut volume = LINUX;
    volume.case_insensitive = true;
    f.simulate("c", volume);
    let dir = f.beside("c");
    write(&dir, "Notes.txt", "N\n");
    let files = tree_of(&dir);
    let saved = std::fs::read(state::path_in(&dir)).unwrap();

    // 2. Both in one request: a case collision naming the two; nothing changed.
    let both = expand("c", &["notes.txt", "Notes.txt"]);
    let refused = swarmops_ws::materialize(&f.ctx(), both).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert_eq!(refused.details["reason"], "case_collision");
    assert_eq!(
        refused.details["paths"],
        serde_json::json!([["Notes.txt", "notes.txt"]])
    );
    assert_eq!(tree_of(&dir), files);
    assert_eq!(std::fs::read(state::path_in(&dir)).unwrap(), saved);
    assert!(!intent_of(&dir).exists());
}

/// A new path below the agent's own file is not on disk: `E_PATH_NOT_FOUND` naming it, and
/// nothing changes.
#[test]
fn a_new_path_below_a_file_on_disk_is_not_found() {
    // 1. A workspace of `src`; the agent's new file `notes.txt` at the root.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("src/a.rs", "a\n")]);
    f.create("w", &base, &["src"]);
    let dir = f.beside("w");
    write(&dir, "notes.txt", "n\n");
    let files = tree_of(&dir);
    let saved = std::fs::read(state::path_in(&dir)).unwrap();

    // 2. `notes.txt/x` refused as not found; nothing changed.
    let refused = swarmops_ws::materialize(&f.ctx(), expand("w", &["notes.txt/x"])).unwrap_err();
    assert_eq!(refused.code, "E_PATH_NOT_FOUND", "{refused:?}");
    assert_eq!(refused.details["path"], "notes.txt/x");
    assert_eq!(tree_of(&dir), files);
    assert_eq!(std::fs::read(state::path_in(&dir)).unwrap(), saved);
    assert!(!intent_of(&dir).exists());
}

/// A directory named `.gitignore` above a prefix is no ignore file: a create leaves it out of the
/// prefixes and off disk, and holds the real ignore file beside it.
#[test]
fn create_skips_a_directory_named_as_an_ignore_file() {
    // 1. A root `.swarmignore`, a directory `.gitignore`, and `src`.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File(".swarmignore", "*.tmp\n"),
            Put::File(".gitignore/x", "x\n"),
            Put::File("src/a.txt", "a\n"),
        ],
    );

    // 2. A workspace of `src`: `.swarmignore` joins, the directory does not.
    let info = f.create("w", &base, &["src"]);
    assert_eq!(info.prefixes, [".swarmignore", "src"]);
    assert_eq!(
        tree_of(&f.beside("w")),
        [file(".swarmignore", "*.tmp\n"), file("src/a.txt", "a\n")]
    );
}

/// An agent's file where an ignore file above the new prefix goes refuses the materialize with
/// `E_WS_DIRTY` naming it, though the request did not name it; nothing changes.
#[test]
fn a_dirty_ignore_file_above_refuses_the_materialize() {
    // 1. A workspace of `src` made on a base without the root `.gitignore`; main gains it, and
    //    the workspace is moved onto it.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/a.txt", "a\n"),
            Put::File("docs/api/a.md", "a\n"),
        ],
    );
    f.create("w", &base, &["src"]);
    let next = f.commit(Some(&base), &[Put::File(".gitignore", "*.log\n")]);
    update(&f.ctx(), "w", &next).unwrap();

    // 2. The agent's own root `.gitignore`.
    let dir = f.beside("w");
    write(&dir, ".gitignore", "mine\n");
    let files = tree_of(&dir);
    let saved = std::fs::read(state::path_in(&dir)).unwrap();

    // 3. `docs/api` refused, naming `.gitignore`; nothing changed.
    let refused = swarmops_ws::materialize(&f.ctx(), expand("w", &["docs/api"])).unwrap_err();
    assert_eq!(refused.code, "E_WS_DIRTY", "{refused:?}");
    assert_eq!(refused.details["paths"], serde_json::json!([".gitignore"]));
    assert_eq!(tree_of(&dir), files);
    assert_eq!(std::fs::read(state::path_in(&dir)).unwrap(), saved);
    assert!(!intent_of(&dir).exists());
}

/// A new-path materialize killed at each call of the durable files' layer ends whole on the
/// next open: the path is a prefix exactly when the intent was durable, no intent is left, and
/// the agent's file is intact.
#[test]
#[cfg(feature = "test-hooks")]
fn a_killed_new_path_materialize_ends_whole() {
    let test = swarmops_testkit::test_name!("a_killed_new_path_materialize_ends_whole");
    new_path_killed::sweep(&test);
}

/// The crash sweep of a new-path materialize, run by the test above.
#[cfg(feature = "test-hooks")]
mod new_path_killed {
    use std::path::Path;
    use std::sync::Arc;

    use swarmops_api::Identity;
    use swarmops_ops::LocalOps;
    use swarmops_store::{CrashAtFs, FsOps};
    use swarmops_testkit::child;
    use swarmops_ws::workspace::{Locate, Workspace};
    use swarmops_ws::{Ctx, HostFs, RealHost};

    use super::*;
    use crate::fixture::AGENT;

    /// The variables that make a run of the sweep's test the child that crashes.
    const STORE: &str = "SWARMOPS_WS_TEST_STORE";
    const CUT: &str = "SWARMOPS_WS_TEST_CUT";

    /// The new path the sweep adds.
    const NEW: &str = "notes.txt";

    /// What the agent's new file holds.
    const TEXT: &str = "notes\n";

    /// Kills the materialize at each call of the durable files' layer in a child process, a run
    /// of `test`, then opens the workspace; in that child, makes the materialize and dies.
    pub(super) fn sweep(test: &str) {
        // 1. In the child: the materialize, over a layer that aborts at call k.
        if let (Ok(root), Ok(cut)) = (std::env::var(STORE), std::env::var(CUT)) {
            crash(&root, &cut);
            return;
        }

        // 2. A store, and how many calls the materialize makes, counted with no cut.
        let f = Fixture::new();
        let base = f.commit(None, &[Put::File("src/a.rs", "a\n")]);
        made(&f, &base, "count");
        let counting = Arc::new(CrashAtFs::new(RealFs::new(), 0));
        let ctx = f.ctx_with(Arc::new(RealHost::default()), counting.clone());
        swarmops_ws::materialize(&ctx, expand("count", &[NEW])).unwrap();
        let calls = counting.calls();
        assert!(calls > 2, "{calls}");

        // 3. A child killed at each cut; the next open ends it whole.
        for k in 1..=calls {
            let name = format!("w{k}");
            let dir = made(&f, &base, &name);
            let out = child::run(
                child::this_test(test)
                    .env(STORE, swarmops_store::utf8_path::text(&f.root))
                    .env(CUT, format!("{k}:{name}")),
            );
            assert!(!out.status.success(), "{name}: the child was not killed");

            // A durable intent rolls forward; without one, the open changes nothing.
            let intended = intent_of(&dir).exists();
            let before = state::read(&RealFs::new(), &dir).unwrap().prefixes;
            let ws = Workspace::open(&f.ctx(), Locate::Name(name.clone())).unwrap();
            let end = if intended {
                vec![NEW.to_owned(), "src".to_owned()]
            } else {
                before
            };
            assert_eq!(ws.file.prefixes, end, "{name}: intent {intended}");
            let ends = [
                vec!["src".to_owned()],
                vec![NEW.to_owned(), "src".to_owned()],
            ];
            assert!(ends.contains(&end), "{name}: {end:?}");
            assert!(!intent_of(&dir).exists(), "{name}");
            assert_eq!(std::fs::read_to_string(dir.join(NEW)).unwrap(), TEXT);
        }
    }

    /// Workspace `name` of `src` on `base`, the agent's new file in it; its directory.
    fn made(f: &Fixture, base: &str, name: &str) -> std::path::PathBuf {
        f.create(name, base, &["src"]);
        let dir = f.beside(name);
        write(&dir, NEW, TEXT);
        dir
    }

    /// The child's part: the materialize in the workspace `cut` (`<k>:<name>`) names, on the
    /// store at `root`, over a durable files' layer aborting at its call `k`.
    fn crash(root: &str, cut: &str) {
        let (k, name) = cut.split_once(':').unwrap();
        let ops = LocalOps::open(Path::new(root)).unwrap();
        let host: Arc<dyn HostFs> = Arc::new(RealHost::default());
        let fs: Arc<dyn FsOps> = Arc::new(CrashAtFs::new(RealFs::new(), k.parse().unwrap()));
        let ctx = Ctx::new(
            &ops,
            root.into(),
            Some(Identity::parse(AGENT).unwrap()),
            fs,
            host,
        );
        let _ = swarmops_ws::materialize(&ctx, expand(name, &[NEW]));
    }
}

/// A restore of a path whose name the volume cannot hold (`ws discard` from a head that holds it,
/// as `ws resolve --take` and a rebase's `--abort` restore) is refused as unportable and writes
/// nothing.
#[test]
fn a_restore_of_a_reserved_name_is_refused() {
    // 1. A workspace whose head holds `src/.swarmws/y` (committed from the agent's files), the
    //    file then gone from the disk.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("src/a", "a\n")]);
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    write(&dir, "src/.swarmws/y", "y\n");
    let mut req = WsCommitReq::new("w".to_owned(), "reserved".to_owned());
    req.status_after = StatusAfter::None;
    swarmops_ws::commit(&f.ctx(), req).unwrap();
    std::fs::remove_dir_all(dir.join("src/.swarmws")).unwrap();

    // 2. The discard is refused, and the path is still absent.
    let mut req = WsDiscardReq::new("w".to_owned());
    req.paths = vec!["src/.swarmws/y".to_owned()];
    req.status_after = StatusAfter::None;
    let refused = swarmops_ws::discard(&f.ctx(), req).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert!(!dir.join("src/.swarmws").exists());
}

/// A refused restore clears nothing: the agent's file under another named path stays.
#[test]
fn a_refused_restore_clears_nothing() {
    // 1. As above, and a file the agent added elsewhere under `src`.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File("src/a", "a\n")]);
    f.create("w", &base, &[]);
    let dir = f.beside("w");
    write(&dir, "src/.swarmws/y", "y\n");
    let mut req = WsCommitReq::new("w".to_owned(), "reserved".to_owned());
    req.status_after = StatusAfter::None;
    swarmops_ws::commit(&f.ctx(), req).unwrap();
    std::fs::remove_dir_all(dir.join("src/.swarmws")).unwrap();
    write(&dir, "src/new.txt", "new\n");

    // 2. Both named in one discard: refused, and the file added is still there.
    let mut req = WsDiscardReq::new("w".to_owned());
    req.paths = vec!["src/.swarmws/y".to_owned(), "src/new.txt".to_owned()];
    req.status_after = StatusAfter::None;
    let refused = swarmops_ws::discard(&f.ctx(), req).unwrap_err();
    assert_eq!(refused.code, "E_WS_UNPORTABLE", "{refused:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("src/new.txt")).unwrap(),
        "new\n"
    );
}

/// Writes that meet a directory or file swapped between the pre-write check and the write (the
/// M16 design §1): refused, and nothing outside the workspace changes.
#[cfg(unix)]
mod swap {
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use swarmops_api::{OpError, WsStatusReq};
    use swarmops_ws::hostfs::{HostFs, HostMeta, HostResult};
    use swarmops_ws::{RealHost, lock, materialize};

    use crate::fixture::{Fixture, Put};

    /// The mode of a file outside the workspace, which no write may change.
    const OUTSIDE_MODE: u32 = 0o644;
    /// The hint of a write refused because `d1` was swapped.
    const MOVE_D1_ASIDE: &str = "move d1 aside: it changed while a write went through it; \
                                 then run the command again";

    /// What a [`Swapper`] does to the workspace before the write it waits for.
    #[derive(Debug, Clone)]
    enum Swap {
        /// The directory becomes a symlink to `outside`, an empty directory.
        DirToLink { dir: PathBuf, outside: PathBuf },
        /// The file becomes a symlink to the file `outside`.
        FileToLink { file: PathBuf, outside: PathBuf },
        /// The file becomes a hard link of the file `outside`.
        FileToHardLink { file: PathBuf, outside: PathBuf },
        /// The directory loses every permission bit.
        DirUnopenable { dir: PathBuf },
    }

    /// The write calls a [`Swapper`] can wait for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Write {
        /// Any write at or below the swapped path.
        Any,
        /// A `set_mode` of the swapped path.
        SetMode,
    }

    /// A host that makes its swap once, just before the first write `on` at or below the
    /// swapped path, then forwards every call to the real host.
    struct Swapper {
        swap: Mutex<Option<Swap>>,
        on: Write,
        inner: RealHost,
    }

    impl Swapper {
        /// A host that makes `swap` before the first write `on`.
        fn new(swap: Swap, on: Write) -> Arc<Swapper> {
            Arc::new(Swapper {
                swap: Mutex::new(Some(swap)),
                on,
                inner: RealHost::default(),
            })
        }

        /// Makes the swap if `method` on `path` is the write it waits for.
        fn hit(&self, method: Write, path: &Path) {
            // 1. Not the write it waits for, or swapped already: nothing.
            if self.on != Write::Any && self.on != method {
                return;
            }
            let mut swap = self.swap.lock().unwrap();
            let Some(at) = swap.as_ref().map(target) else {
                return;
            };
            if !path.starts_with(at) {
                return;
            }

            // 2. The swap, once.
            match swap.take().unwrap() {
                Swap::DirToLink { dir, outside } => {
                    let aside = outside.with_file_name("aside");
                    std::fs::rename(&dir, aside).unwrap();
                    std::os::unix::fs::symlink(&outside, &dir).unwrap();
                }
                Swap::FileToLink { file, outside } => {
                    std::fs::remove_file(&file).unwrap();
                    std::os::unix::fs::symlink(&outside, &file).unwrap();
                }
                Swap::FileToHardLink { file, outside } => {
                    std::fs::remove_file(&file).unwrap();
                    std::fs::hard_link(&outside, &file).unwrap();
                }
                Swap::DirUnopenable { dir } => set_mode(&dir, 0),
            }
        }
    }

    /// The path a swap replaces.
    fn target(swap: &Swap) -> &Path {
        match swap {
            Swap::DirToLink { dir, .. } | Swap::DirUnopenable { dir } => dir,
            Swap::FileToLink { file, .. } | Swap::FileToHardLink { file, .. } => file,
        }
    }

    impl HostFs for Swapper {
        fn write_file(&self, root: &Path, rel: &str, bytes: &[u8]) -> HostResult<()> {
            self.hit(Write::Any, &root.join(rel));
            self.inner.write_file(root, rel, bytes)
        }

        fn symlink(&self, root: &Path, rel: &str, target: &str) -> HostResult<()> {
            self.hit(Write::Any, &root.join(rel));
            self.inner.symlink(root, rel, target)
        }

        fn symlink_metadata(&self, path: &Path) -> io::Result<Option<HostMeta>> {
            self.inner.symlink_metadata(path)
        }

        fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.inner.read_file(path)
        }

        fn read_dir(&self, path: &Path) -> io::Result<Vec<String>> {
            self.inner.read_dir(path)
        }

        fn remove_file(&self, root: &Path, rel: &str) -> HostResult<()> {
            self.hit(Write::Any, &root.join(rel));
            self.inner.remove_file(root, rel)
        }

        fn remove_dir_if_empty(&self, root: &Path, rel: &str) -> HostResult<bool> {
            self.hit(Write::Any, &root.join(rel));
            self.inner.remove_dir_if_empty(root, rel)
        }

        fn create_dir_all(&self, root: &Path, rel: &str) -> HostResult<()> {
            self.hit(Write::Any, &root.join(rel));
            self.inner.create_dir_all(root, rel)
        }

        fn rename(&self, root: &Path, from: &str, to: &str) -> HostResult<()> {
            self.hit(Write::Any, &root.join(to));
            self.inner.rename(root, from, to)
        }

        fn read_link(&self, path: &Path) -> io::Result<String> {
            self.inner.read_link(path)
        }

        fn set_mode(&self, root: &Path, rel: &str, mode: u32) -> HostResult<()> {
            self.hit(Write::SetMode, &root.join(rel));
            self.inner.set_mode(root, rel, mode)
        }
    }

    /// Sets the permission bits of `path` to `mode`.
    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The permission bits of `path`.
    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// Moves workspace `name` of `f` to changeset `to` over `host`, under its lock.
    fn update_on(f: &Fixture, host: Arc<Swapper>, name: &str, to: &str) -> Result<(), OpError> {
        let ctx = f.ctx_on(host);
        let mut ws = Fixture::open(&ctx, name);
        let _held = lock::acquire(&ws.dir).unwrap();
        materialize::update(&ctx, &mut ws, to).map(|_| ())
    }

    /// The paths an `E_WS_DIRTY` names.
    fn dirty_paths(e: &OpError) -> Vec<String> {
        assert_eq!(e.code, "E_WS_DIRTY", "{e:?}");
        (e.details["paths"].as_array().unwrap().iter())
            .map(|path| path.as_str().unwrap().to_owned())
            .collect()
    }

    /// A workspace of `base` (`d1/a` and the file `run.sh`) and a next changeset that adds
    /// `d1/b` and makes `run.sh` executable; the workspace's directory and the next id.
    fn two_trees(f: &Fixture) -> (PathBuf, String) {
        let base = f.commit(
            None,
            &[Put::File("d1/a", "a\n"), Put::File("run.sh", "#!/bin/sh\n")],
        );
        f.create("w", &base, &[]);
        let next = f.commit(
            Some(&base),
            &[Put::File("d1/b", "b\n"), Put::Exec("run.sh", "#!/bin/sh\n")],
        );
        (f.beside("w"), next)
    }

    /// A directory swapped for a link to an outside directory after the check: the write into
    /// it is `E_WS_DIRTY` naming the directory, and the outside directory stays empty.
    #[test]
    fn a_dir_swapped_mid_write_is_refused() {
        // 1. The workspace; an empty directory outside it.
        let f = Fixture::new();
        let (dir, next) = two_trees(&f);
        let outside = f.beside("outside");
        std::fs::create_dir_all(&outside).unwrap();

        // 2. `d1` becomes a link to it just before the first write below it.
        let swap = Swap::DirToLink {
            dir: dir.join("d1"),
            outside: outside.clone(),
        };
        let result = update_on(&f, Swapper::new(swap, Write::Any), "w", &next);

        // 3. Nothing written outside; refused, naming `d1`, saying how to go on.
        let written: Vec<_> = std::fs::read_dir(&outside).unwrap().collect();
        assert!(written.is_empty(), "{written:?} {result:?}");
        let refused = result.unwrap_err();
        assert_eq!(dirty_paths(&refused), ["d1"]);
        assert_eq!(refused.hint.as_deref(), Some(MOVE_D1_ASIDE), "{refused:?}");

        // 4. The next command finishes the update once `d1` is moved aside, and not before.
        let held = swarmops_ws::status(&f.ctx(), WsStatusReq::new("w")).unwrap_err();
        assert_eq!(dirty_paths(&held), ["d1"]);
        std::fs::remove_file(dir.join("d1")).unwrap();
        swarmops_ws::status(&f.ctx(), WsStatusReq::new("w")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("d1/b")).unwrap(), "b\n");
    }

    /// A file swapped for a link to an outside file before its mode is set: `E_WS_DIRTY`
    /// naming the file, and the outside file keeps its mode.
    #[test]
    fn a_file_swapped_before_set_mode_keeps_outside_mode() {
        // 1. The workspace; a file outside it.
        let f = Fixture::new();
        let (dir, next) = two_trees(&f);
        let outside = f.beside("outside.sh");
        std::fs::write(&outside, "outside\n").unwrap();
        set_mode(&outside, OUTSIDE_MODE);

        // 2. `run.sh` becomes a link to it just before its mode is set.
        let swap = Swap::FileToLink {
            file: dir.join("run.sh"),
            outside: outside.clone(),
        };
        let result = update_on(&f, Swapper::new(swap, Write::SetMode), "w", &next);

        // 3. The outside file's mode unchanged; refused, naming `run.sh`.
        assert_eq!(mode_of(&outside), OUTSIDE_MODE, "{result:?}");
        assert_eq!(dirty_paths(&result.unwrap_err()), ["run.sh"]);
    }

    /// A file swapped for a hard link of an outside file before its mode is set: `E_WS_DIRTY`
    /// naming the file, and the outside file keeps its mode.
    #[test]
    fn a_hard_linked_exec_file_is_refused() {
        // 1. The workspace; a file outside it, on the same volume.
        let f = Fixture::new();
        let (dir, next) = two_trees(&f);
        let outside = f.beside("outside.sh");
        std::fs::write(&outside, "outside\n").unwrap();
        set_mode(&outside, OUTSIDE_MODE);

        // 2. `run.sh` becomes a hard link of it just before its mode is set.
        let swap = Swap::FileToHardLink {
            file: dir.join("run.sh"),
            outside: outside.clone(),
        };
        let result = update_on(&f, Swapper::new(swap, Write::SetMode), "w", &next);

        // 3. The outside file's mode unchanged; refused, naming `run.sh`.
        assert_eq!(mode_of(&outside), OUTSIDE_MODE, "{result:?}");
        assert_eq!(dirty_paths(&result.unwrap_err()), ["run.sh"]);
    }

    /// A directory that cannot be opened when a file below it is written: `E_IO` whose
    /// `details.path` names the directory, not the file. Skipped as root, which opens it.
    #[test]
    fn an_unopenable_parent_names_the_dir() {
        // 1. Root reads a directory without permission bits: nothing to test.
        let f = Fixture::new();
        let probe = f.beside("probe");
        std::fs::create_dir_all(&probe).unwrap();
        set_mode(&probe, 0);
        let as_root = std::fs::read_dir(&probe).is_ok();
        set_mode(&probe, 0o755);
        if as_root {
            eprintln!("skipped: run as root, which opens a directory of mode 000");
            return;
        }

        // 2. `d1` loses its permission bits just before the first write below it.
        let (dir, next) = two_trees(&f);
        let swap = Swap::DirUnopenable {
            dir: dir.join("d1"),
        };
        let failed = update_on(&f, Swapper::new(swap, Write::Any), "w", &next).unwrap_err();
        set_mode(&dir.join("d1"), 0o755);

        // 3. `E_IO` naming `d1`.
        assert_eq!(failed.code, "E_IO", "{failed:?}");
        assert_eq!(failed.details["path"], "d1", "{failed:?}");
    }
}

/// A thread swaps one `dN` for a link to an outside directory and back while `ws update` moves
/// 1,000 files over `d0..d9` between two trees. Linux only: each swap is one
/// `renameat2(RENAME_EXCHANGE)`, so the directory is never missing between the two states.
#[cfg(target_os = "linux")]
mod swap_race {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use swarmops_api::{OpError, WsStatusReq};
    use swarmops_store::utf8_path;
    use swarmops_ws::{RealFs, RealHost, lock, materialize, pending};

    use crate::fixture::{Fixture, Put};

    /// The directories the files spread over, `d0..d9`.
    const DIRS: usize = 10;
    /// The files in each directory: 1,000 in all.
    const FILES_PER_DIR: usize = 100;
    /// The runs of the fast race.
    const FAST_RUNS: usize = 20;
    /// The runs of the slow race.
    const SLOW_RUNS: usize = 1_000;
    /// How long the swapping thread holds each state.
    const SWAP_PAUSE: Duration = Duration::from_micros(200);
    /// The first swaps start at `n / START_STEPS` of an update's time, `n` cycling through
    /// `0..=START_STEPS + 1`: in the check, in the writes, and after the update.
    const START_STEPS: u32 = 6;
    /// The file in the outside directory, which no run may change.
    const KEEP: &str = "keep";
    /// What [`KEEP`] holds.
    const KEEP_TEXT: &str = "outside\n";
    /// A status page that holds every change of the 1,010 paths.
    const STATUS_LIMIT: usize = 5_000;

    #[test]
    fn swap_race_keeps_writes_inside() {
        swap_race(FAST_RUNS);
    }

    #[test]
    #[ignore = "slow, ~95 s: 1,000 updates of 1,000 files under a swapping thread; ~91 s idle"]
    fn swap_race_1000_runs() {
        swap_race(SLOW_RUNS);
    }

    /// Where a swapped directory stands.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Place {
        /// The workspace holds the directory.
        Dir,
        /// The workspace holds the link to the outside directory.
        Link,
    }

    /// How the runs ended.
    #[derive(Debug, Default)]
    struct Tally {
        /// Updates that finished.
        done: usize,
        /// Refused by the check, before any write.
        checked: usize,
        /// Refused by a write, the update's intent left to finish.
        mid_write: usize,
    }

    /// `runs` updates, each to the other tree while one `dN` swaps: each succeeds or is
    /// `E_WS_DIRTY` naming `dN`, the outside directory never changes, and after a refusal
    /// `ws status` lists `dN`. Some refusal must come from a write, else the race missed them.
    fn swap_race(runs: usize) {
        // 1. Two trees, the workspace at the first; outside it a directory and a link to it.
        let f = Fixture::new();
        let trees = two_trees(&f);
        let began = Instant::now();
        f.create("w", &trees[0], &[]);
        let mut slowest = began.elapsed();
        let dir = f.beside("w");
        let outside = f.beside("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join(KEEP), KEEP_TEXT).unwrap();
        let link = f.beside("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let mut tally = Tally::default();
        let mut at = trees[0].clone();
        for run in 0..runs {
            // 2. An update to the other tree while `dN` swaps, from a point of the update's
            //    time on (the slowest update yet sets that time).
            let name = format!("d{}", run % DIRS);
            let swapped = dir.join(&name);
            let to = if at == trees[0] { &trees[1] } else { &trees[0] };
            let step = u32::try_from(run).unwrap() % (START_STEPS + 2);
            let swapping = Swapping::start(&swapped, &link, slowest * step / START_STEPS);
            let began = Instant::now();
            let result = update(&f, to);
            slowest = slowest.max(began.elapsed());
            let place = swapping.stop();

            // 3. Nothing outside changed.
            let outside_now = listing(&outside);
            assert_eq!(outside_now, [KEEP], "run {run}: {result:?}");
            let kept = std::fs::read_to_string(outside.join(KEEP)).unwrap();
            assert_eq!(kept, KEEP_TEXT, "run {run}: {result:?}");

            // 4. A refusal names `dN`, and so does `ws status` while the link stands.
            if let Err(e) = &result {
                assert_eq!(e.code, "E_WS_DIRTY", "run {run}: {e:?}");
                let paths = dirty_paths(e);
                assert!(
                    paths.iter().all(|p| below(p, &name)),
                    "run {run}: {paths:?}"
                );
                if intent_left(&dir) {
                    tally.mid_write += 1;
                } else {
                    tally.checked += 1;
                }
                put(place, Place::Link, &swapped, &link);
                assert!(status_lists(&f, &name), "run {run}: status misses {name}");
                put(Place::Link, Place::Dir, &swapped, &link);
            } else {
                tally.done += 1;
                put(place, Place::Dir, &swapped, &link);
            }

            // 5. With the directory back, the workspace settles on a whole tree.
            at = Fixture::open(&f.ctx(), "w").file.materialized;
            assert!(at == trees[0] || at == trees[1], "run {run}: at {at}");
        }
        assert!(tally.mid_write > 0, "no swap met a write: {tally:?}");
    }

    /// Two trees of the same 1,000 paths over `d0..d9` with other contents, the second with
    /// one more file in each directory.
    fn two_trees(f: &Fixture) -> [String; 2] {
        let paths: Vec<String> = (0..DIRS)
            .flat_map(|d| (0..FILES_PER_DIR).map(move |i| format!("d{d}/f{i}")))
            .collect();
        let extra: Vec<String> = (0..DIRS).map(|d| format!("d{d}/extra")).collect();

        let first: Vec<_> = paths.iter().map(|p| Put::File(p, "first\n")).collect();
        let base = f.commit(None, &first);
        let second: Vec<_> = (paths.iter().map(|p| Put::File(p, "second\n")))
            .chain(extra.iter().map(|p| Put::File(p, "extra\n")))
            .collect();
        let next = f.commit(Some(&base), &second);
        [base, next]
    }

    /// Moves workspace `w` of `f` to changeset `to` over the real host, under its lock.
    fn update(f: &Fixture, to: &str) -> Result<(), OpError> {
        let ctx = f.ctx_on(Arc::new(RealHost::default()));
        let mut ws = Fixture::open(&ctx, "w");
        let _held = lock::acquire(&ws.dir).unwrap();
        materialize::update(&ctx, &mut ws, to).map(|_| ())
    }

    /// Whether workspace directory `dir` holds an update's intent, left by a refused write.
    fn intent_left(dir: &Path) -> bool {
        pending::read_intent(&RealFs::new(), dir).unwrap().is_some()
    }

    /// A thread that exchanges a directory and a link until stopped.
    struct Swapping {
        stop: Arc<AtomicBool>,
        thread: JoinHandle<Place>,
    }

    impl Swapping {
        /// Starts exchanging `dir` and `link` after `delay`, the directory in the workspace
        /// first.
        fn start(dir: &Path, link: &Path, delay: Duration) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let (dir, link, stopped) = (dir.to_owned(), link.to_owned(), stop.clone());
            let thread = thread::spawn(move || {
                let began = Instant::now();
                let mut place = Place::Dir;
                while !stopped.load(Ordering::Relaxed) {
                    if began.elapsed() >= delay {
                        exchange(&dir, &link);
                        place = flip(place);
                    }
                    thread::sleep(SWAP_PAUSE);
                }
                place
            });
            Self { stop, thread }
        }

        /// Stops the thread; where it left the directory.
        fn stop(self) -> Place {
            self.stop.store(true, Ordering::Relaxed);
            self.thread.join().unwrap()
        }
    }

    /// The other place.
    fn flip(place: Place) -> Place {
        match place {
            Place::Dir => Place::Link,
            Place::Link => Place::Dir,
        }
    }

    /// Swaps `dir` and `link` in one call.
    fn exchange(dir: &Path, link: &Path) {
        let (dir, link) = (utf8_path::text(dir), utf8_path::text(link));
        renameat_with(CWD, dir, CWD, link, RenameFlags::EXCHANGE).unwrap();
    }

    /// Moves the swapped directory from place `now` to place `want`.
    fn put(now: Place, want: Place, dir: &Path, link: &Path) {
        if now != want {
            exchange(dir, link);
        }
    }

    /// The names in directory `dir`, sorted.
    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = (std::fs::read_dir(dir).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The paths an `E_WS_DIRTY` names.
    fn dirty_paths(e: &OpError) -> Vec<String> {
        (e.details["paths"].as_array().unwrap().iter())
            .map(|path| path.as_str().unwrap().to_owned())
            .collect()
    }

    /// Whether `path` is `name` or below it.
    fn below(path: &str, name: &str) -> bool {
        path == name || path.starts_with(&format!("{name}/"))
    }

    /// Whether `ws status` of workspace `w` names `name` or a path below it: as a change, or
    /// in the `E_WS_DIRTY` of the update it finishes first.
    fn status_lists(f: &Fixture, name: &str) -> bool {
        let mut req = WsStatusReq::new("w");
        req.limit = STATUS_LIMIT;
        match swarmops_ws::status(&f.ctx(), req) {
            Ok(status) => status.changes.iter().any(|c| below(&c.path, name)),
            Err(e) if e.code == "E_WS_DIRTY" => dirty_paths(&e).iter().any(|p| below(p, name)),
            Err(e) => panic!("status: {e:?}"),
        }
    }
}

/// An ignored file in the way of an update is refused with a hint that names what frees the
/// path: no commit takes an ignored file, so the file is moved aside or deleted.
#[test]
fn the_hint_names_moving_the_file() {
    // 1. A base that ignores `*.log`; the next changeset adds `x.log`; the agent's own is there.
    let f = Fixture::new();
    let base = f.commit(None, &[Put::File(".gitignore", "*.log\n")]);
    f.create("w", &base, &[]);
    let next = f.commit(Some(&base), &[Put::File("x.log", "theirs\n")]);
    write(&f.beside("w"), "x.log", "mine\n");

    // 2. Refused, the hint naming the way out.
    let ctx = f.ctx();
    let mut ws = Fixture::open(&ctx, "w");
    let _held = lock::acquire(&ws.dir).unwrap();
    let refused = materialize::update(&ctx, &mut ws, &next).unwrap_err();
    assert_eq!(refused.code, "E_WS_DIRTY", "{refused:?}");
    let hint = refused.hint.unwrap_or_default();
    assert!(hint.contains("move the file aside, or delete it"), "{hint}");
}

/// The directories below `dir`, by repository path, `.swarmws/` left out: an update prunes the
/// ones it empties, as a fresh create never makes them.
fn dirs_of(dir: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_owned()];
    while let Some(at) = todo.pop() {
        for entry in swarmops_store::utf8_path::read_dir(&at).unwrap() {
            let entry = entry.unwrap();
            let is_dir = entry.file_type().unwrap().is_dir();
            if !is_dir || entry.file_name() == SWARMWS_DIR {
                continue;
            }
            found.push(
                entry
                    .path()
                    .strip_prefix(dir)
                    .unwrap()
                    .display()
                    .to_string(),
            );
            todo.push(entry.path().to_owned());
        }
    }
    found.sort();
    found
}

/// After an update, the workspace's files equal a fresh workspace's at the new head: every
/// file's bytes and mode, no directory left over, and the index's status of both empty (the M19
/// design §8.4, I6).
#[test]
fn an_updated_workspace_equals_a_fresh_one() {
    // 1. A base with each kind of file, a workspace of it.
    let f = Fixture::new();
    let base = f.commit(
        None,
        &[
            Put::File("src/a.rs", "a\n"),
            Put::File("src/b.rs", "b\n"),
            Put::File("src/mode.sh", "#!/bin/sh\n"),
            Put::File("src/kind", "plain\n"),
            Put::Link("src/link", "a.rs"),
            Put::File("old/deep/gone.rs", "gone\n"),
        ],
    );
    f.create("w", &base, &[]);

    // 2. The next head changes each of them: bytes, mode, kind, a link's target, an added
    //    directory, a removed one.
    let next = f.commit(
        Some(&base),
        &[
            Put::File("src/a.rs", "a, changed\n"),
            Put::Gone("src/b.rs"),
            Put::Exec("src/mode.sh", "#!/bin/sh\n"),
            Put::Link("src/kind", "a.rs"),
            Put::Link("src/link", "mode.sh"),
            Put::Gone("old/deep/gone.rs"),
            Put::File("new/deep/added.rs", "added\n"),
        ],
    );

    // 3. The update, then a fresh workspace at the same head.
    let mut req = swarmops_api::WsRebaseReq::new("w");
    req.status_after = StatusAfter::None;
    let moved = swarmops_ws::rebase(&f.ctx(), req).unwrap();
    assert_eq!(moved.changeset, next);
    f.create("fresh", &next, &[]);

    // 4. The same files and directories, and nothing to report in either.
    let (updated, fresh) = (f.beside("w"), f.beside("fresh"));
    assert_eq!(tree_of(&updated), tree_of(&fresh));
    assert_eq!(dirs_of(&updated), dirs_of(&fresh));
    let ctx = f.ctx();
    for name in ["w", "fresh"] {
        assert_eq!(crate::fixture::changes(&ctx, name, false), [], "{name}");
        assert_eq!(crate::fixture::changes(&ctx, name, true), [], "{name}");
    }
}
