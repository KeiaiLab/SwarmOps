//! The forge kind of a remote (M41-1), through the binary and offline: `remote add --forge
//! --api`, `remote set`, `remote list`, and what `remotes.toml` holds. The remotes are recorded
//! with `--branch main`, so no remote is asked anything; their URLs are never connected to.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::support::{Run, Store};

/// git's own variables, so that the mirror `remote add` makes reads no configuration of the
/// host's.
const GIT_ENV: [(&str, &str); 2] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
];

/// The remote's URL, which nothing is asked of.
const URL: &str = "https://forge.example/acme/acme.git";

/// The base of the forge's API.
const API: &str = "https://forge.example/api";

/// A fresh store whose commands run with [`GIT_ENV`].
fn store() -> Store {
    Store::init().with_env(&GIT_ENV)
}

/// `store`'s `remotes.toml`.
fn remotes_file(store: &Store) -> PathBuf {
    Path::new(store.path()).join("remotes.toml")
}

/// The text of `store`'s `remotes.toml`.
fn remotes_text(store: &Store) -> String {
    fs::read_to_string(remotes_file(store)).expect("remotes.toml is written")
}

/// `remote add origin <URL> --branch main`, with `more` after.
fn add(store: &Store, more: &[&str]) -> Run {
    let mut line = vec!["remote", "add", "origin", URL, "--branch", "main"];
    line.extend(more);
    store.read(&line)
}

/// `remote list`'s remotes.
fn listed(store: &Store) -> Vec<Value> {
    let list = store.read(&["remote", "list"]).ok();
    list["remotes"].as_array().expect("an array").clone()
}

/// `remote add` records the forge and its base, and answers them.
#[test]
fn remote_add_records_the_forge() {
    let store = store();
    let added = add(
        &store,
        &["--forge", "forgejo", "--api", "https://forge.example/api/"],
    )
    .ok();
    assert_eq!(added["forge"], "forgejo");
    assert_eq!(added["api"], API, "one trailing / is cut");

    // The file has the keys, after the branch and before the rest.
    let text = remotes_text(&store);
    let at = |key: &str| text.find(key).unwrap_or_else(|| panic!("{key} in {text}"));
    assert!(at("branch = ") < at("forge = \"forgejo\""), "{text}");
    assert!(
        at("forge = ") < at("api = \"https://forge.example/api\""),
        "{text}"
    );
    assert!(
        text.starts_with("# Written by `so remote add|set|remove`"),
        "{text}"
    );
}

/// `remote set` names, changes and clears the forge, and `remote list` shows it each time.
#[test]
fn remote_set_then_list_shows_the_kind() {
    let store = store();
    add(&store, &[]).ok();
    let plain = &listed(&store)[0];
    assert!(
        plain.get("forge").is_none() && plain.get("api").is_none(),
        "{plain}"
    );

    // 1. Named.
    let set = store
        .read(&["remote", "set", "origin", "--forge", "gitea", "--api", API])
        .ok();
    assert_eq!(
        (set["forge"].as_str(), set["api"].as_str()),
        (Some("gitea"), Some(API))
    );
    assert_eq!(set["url"], URL);
    assert_eq!(set["branch"], "main");
    assert_eq!(listed(&store), [set]);

    // 2. Changed.
    let api = "http://127.0.0.1:3000/api/v1";
    store
        .read(&["remote", "set", "origin", "--forge", "github", "--api", api])
        .ok();
    let shown = &listed(&store)[0];
    assert_eq!(
        (shown["forge"].as_str(), shown["api"].as_str()),
        (Some("github"), Some(api))
    );

    // 3. Cleared: a plain git remote again, its file without the keys.
    let cleared = store.read(&["remote", "set", "origin", "--no-forge"]).ok();
    assert!(
        cleared.get("forge").is_none() && cleared.get("api").is_none(),
        "{cleared}"
    );
    assert_eq!(listed(&store)[0]["name"], "origin");
    let text = remotes_text(&store);
    assert!(
        !text.contains("forge = ") && !text.contains("api = "),
        "{text}"
    );
}

/// `--forge` and `--api` come as a pair, and `--no-forge` goes with neither: a usage error,
/// exit 2, in an envelope, and nothing is written.
#[test]
fn forge_and_api_come_as_a_pair() {
    let store = store();
    let lines: [&[&str]; 5] = [
        &[
            "remote", "add", "origin", URL, "--branch", "main", "--forge", "forgejo",
        ],
        &[
            "remote", "add", "origin", URL, "--branch", "main", "--api", API,
        ],
        &["remote", "set", "origin", "--forge", "forgejo"],
        &["remote", "set", "origin", "--api", API],
        &[
            "remote",
            "set",
            "origin",
            "--no-forge",
            "--forge",
            "gitea",
            "--api",
            API,
        ],
    ];
    for line in lines {
        let usage = store.read(line);
        assert_eq!(usage.exit(), 2, "{usage}");
        usage.err("E_INVALID_ARG");
    }
    let unknown = store.read(&["remote", "set", "origin", "--forge", "gitlab", "--api", API]);
    assert_eq!(unknown.exit(), 2, "{unknown}");
    unknown.err("E_INVALID_ARG");
    assert!(!remotes_file(&store).exists());
}

/// The envelopes of `remote add`, `remote set`, `remote list` and each refusal the command
/// line reaches, pinned: the keys, the order, the reasons.
#[test]
fn remote_forge_golden() {
    let store = store();
    let mut golden = Vec::new();
    let mut record = |step: &str, run: Run| {
        let envelope: Value = serde_json::from_str(&run.stdout).expect("an envelope");
        let outcome = if envelope["ok"] == true {
            json!({ "result": envelope["result"] })
        } else {
            json!({ "error": envelope["error"] })
        };
        golden.push(json!({ "step": step, "exit": run.exit(), "outcome": outcome }));
    };

    let hub = "so://ada@hub.example/acme";
    let steps = [
        (
            "add, a forge named",
            format!("remote add origin {URL} --branch main --forge forgejo --api {API}/"),
        ),
        ("list", "remote list".to_owned()),
        (
            "set, another kind",
            "remote set origin --forge gitea --api http://127.0.0.1:3000/api/v1".to_owned(),
        ),
        ("set, cleared", "remote set origin --no-forge".to_owned()),
        ("list, a plain remote", "remote list".to_owned()),
        // The refusals.
        ("set, nothing named", "remote set origin".to_owned()),
        (
            "set, a base that is plain http",
            "remote set origin --forge gitea --api http://forge.example/api".to_owned(),
        ),
        (
            "set, a base with a dot segment",
            "remote set origin --forge gitea --api https://forge.example/a/../b".to_owned(),
        ),
        (
            "set, a remote that is not recorded",
            "remote set upstream --no-forge".to_owned(),
        ),
        (
            "add, a base with a query",
            format!("remote add other {URL} --branch main --forge github --api https://h/api?x=1"),
        ),
        (
            "add, a native remote with a forge",
            format!("remote add hub {hub} --forge github --api {API}"),
        ),
        ("add, a native remote", format!("remote add hub {hub}")),
        (
            "set, a native remote",
            format!("remote set hub --forge github --api {API}"),
        ),
        ("list, both remotes", "remote list".to_owned()),
    ];
    for (step, line) in &steps {
        let words: Vec<&str> = line.split(' ').collect();
        record(step, store.read(&words));
    }
    insta::assert_json_snapshot!(golden);
}

/// A file of remotes an older build wrote is read by `remote list` and left as it is. (A guard.)
#[test]
fn an_older_store_s_file_is_untouched_by_a_list() {
    let store = store();
    let text = format!(
        "# Written by `so remote add|remove` and `so clone`; read by fetch, push, sync and remote list.\n\
         version = 1\n\n[[remote]]\nname = \"origin\"\nurl = \"{URL}\"\nbranch = \"main\"\n\
         token_env = \"GH_TOKEN\"\n"
    );
    fs::write(remotes_file(&store), &text).expect("write remotes.toml");

    let remotes = listed(&store);
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0]["token_env"], "GH_TOKEN");
    assert!(remotes[0].get("forge").is_none() && remotes[0].get("api").is_none());
    assert_eq!(remotes_text(&store), text);
}

/// A remote added without a forge writes no key of the forge: its file is what the build
/// before wrote, bar the header's words. (A guard.)
#[test]
fn a_remote_added_without_a_forge_writes_no_new_key() {
    let store = store();
    add(&store, &["--token-env", "GH_TOKEN"]).ok();
    let text = remotes_text(&store);
    assert!(
        !text.contains("forge = ") && !text.contains("api = "),
        "{text}"
    );
    let body: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(
        body,
        [
            "version = 1",
            "",
            "[[remote]]",
            "name = \"origin\"",
            &format!("url = \"{URL}\""),
            "branch = \"main\"",
            "token_env = \"GH_TOKEN\"",
        ]
    );
}
