//! A workspace read for a plan of its checks (`check::edits`): its edits named, nothing written
//! and no lock taken, the index left as it was, a rebasing or stale workspace refused.

use swarmops_api::{Identity, UndoReq};
use swarmops_ws::check::edits;
use swarmops_ws::lock;
use swarmops_ws::state::SWARMWS_DIR;
use swarmops_ws::workspace::Locate;

use crate::fixture::{AGENT, Fixture, Put, remove, write};

/// The most paths these tests ask `edits` for.
const LIMIT: usize = 100;

/// What `index.bin` of workspace `name` holds: its bytes and its modification time, or none when
/// it is not there.
fn index_of(f: &Fixture, name: &str) -> Option<(Vec<u8>, std::time::SystemTime)> {
    let file = f.beside(name).join(SWARMWS_DIR).join("index.bin");
    let bytes = std::fs::read(&file).ok()?;
    Some((bytes, std::fs::metadata(&file).unwrap().modified().unwrap()))
}

/// The edits name every edited path in path order, with the chain they stand on; the index file
/// is the same bytes with the same time after (or still absent), no lock is held after, and the
/// store's journal has not moved.
#[test]
fn edits_leave_the_index_as_it_was() {
    // 1. A workspace with three edits: a changed file, a new one, a deleted one.
    let f = Fixture::new();
    let c1 = f.commit(
        None,
        &[
            Put::File("a.txt", "a\n"),
            Put::File("b.txt", "b\n"),
            Put::File("docs/d.txt", "d\n"),
        ],
    );
    f.create("w", "main", &[]);
    let dir = f.beside("w");
    write(&dir, "a.txt", "edited\n");
    write(&dir, "new.txt", "new\n");
    remove(&dir, "docs/d.txt");
    let (index, op) = (index_of(&f, "w"), f.last_op());

    // 2. Read twice: the same answer, the index and the journal as they were.
    let ctx = f.ctx();
    let at = Locate::Name("w".to_owned());
    let read = edits(&ctx, &at, LIMIT).unwrap();
    assert_eq!(read.paths, ["a.txt", "docs/d.txt", "new.txt"]);
    assert_eq!(
        (read.name.as_str(), &read.dir, read.target.as_str()),
        ("w", &dir, "main")
    );
    assert_eq!(
        (read.base.as_str(), read.head.as_str()),
        (c1.as_str(), c1.as_str())
    );
    assert!(!read.outside && !read.truncated, "{read:?}");
    assert_eq!(edits(&ctx, &at, LIMIT).unwrap(), read, "a second read");
    assert_eq!(index_of(&f, "w"), index, "index.bin: bytes and time");
    assert_eq!(f.last_op(), op, "nothing written to the store");
    drop(lock::acquire(&dir).unwrap());

    // 3. The limit cuts the list and says so; a clean workspace has no edit.
    let cut = edits(&ctx, &at, 2).unwrap();
    assert_eq!(cut.paths, ["a.txt", "docs/d.txt"]);
    assert!(cut.truncated, "{cut:?}");
    f.create("clean", "main", &[]);
    let none = edits(&ctx, &Locate::Name("clean".to_owned()), LIMIT).unwrap();
    assert_eq!(
        (none.paths.len(), none.outside, none.truncated),
        (0, false, false)
    );
}

/// A sparse workspace's file off its prefixes is no path: it comes back as `outside`, the paths
/// within its prefixes still named.
#[test]
fn edits_name_what_is_off_a_sparse_workspace_s_prefixes() {
    let f = Fixture::new();
    f.commit(
        None,
        &[
            Put::File("src/a.txt", "a\n"),
            Put::File("docs/d.txt", "d\n"),
        ],
    );
    f.create("w", "main", &["src"]);
    let dir = f.beside("w");
    write(&dir, "src/a.txt", "edited\n");
    let ctx = f.ctx();
    let at = Locate::Name("w".to_owned());
    let within = edits(&ctx, &at, LIMIT).unwrap();
    assert_eq!(within.paths, ["src/a.txt"]);
    assert!(!within.outside, "{within:?}");

    write(&dir, "stray/new.txt", "new\n");
    let off = edits(&ctx, &at, LIMIT).unwrap();
    assert_eq!(off.paths, ["src/a.txt"]);
    assert!(off.outside, "{off:?}");
}

/// A workspace stopped in a rebase and one whose base left its target are refused as the
/// commands that read them are; nothing is written.
#[test]
fn edits_refuse_a_rebasing_and_a_stale_workspace() {
    // 1. Rebasing: its state says so.
    let f = Fixture::new();
    let c1 = f.commit(None, &[Put::File("a.txt", "a\n")]);
    f.create("r", "main", &[]);
    let file = f.beside("r").join(SWARMWS_DIR).join("workspace.json");
    let mut state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    state["state"] = serde_json::json!({"kind": "rebasing", "onto": c1, "against": c1});
    std::fs::write(&file, state.to_string()).unwrap();
    let ctx = f.ctx();
    let refused = edits(&ctx, &Locate::Name("r".to_owned()), LIMIT).unwrap_err();
    assert_eq!(refused.code, "E_UNRESOLVED_CONFLICTS", "{refused:?}");
    assert!(
        refused.message.contains("planning its checks"),
        "{refused:?}"
    );

    // 2. Stale: `release/r` moved to `b`, the workspace based there, the move undone.
    f.point("release/r", &c1);
    let b = f.side(Some(&c1), &[Put::File("b.txt", "b\n")]);
    f.point("release/r", &b);
    let (_, id) = f.op_moving("release/r", &b);
    f.create("s", "release/r", &[]);
    let who = Identity::parse(AGENT).unwrap();
    swarmops_api::StoreOps::undo(&f.ops, &who, UndoReq::new(id)).unwrap();
    let before = f.last_op();
    let behind = edits(&ctx, &Locate::Name("s".to_owned()), LIMIT).unwrap_err();
    assert_eq!(behind.code, "E_WS_STALE", "{behind:?}");
    assert_eq!(f.last_op(), before, "nothing written to the store");
}
