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

/// A token file's path, where no file is: `remote add` and `remote set` do not open it.
const TOKEN_FILE: &str = "/nowhere/swarmops-test/forge-token";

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
        // The token's source.
        (
            "set, a forge and a token file",
            format!("remote set origin --forge forgejo --api {API} --token-file {TOKEN_FILE}"),
        ),
        ("list, a token file", "remote list".to_owned()),
        (
            "set, a relative token file",
            "remote set origin --token-file secrets/forge".to_owned(),
        ),
        (
            "set, no forge beside a token file",
            "remote set origin --no-forge".to_owned(),
        ),
        (
            "set, a variable",
            "remote set origin --token-env FORGE_TOKEN".to_owned(),
        ),
        ("set, no token", "remote set origin --no-token".to_owned()),
    ];
    for (step, line) in &steps {
        let words: Vec<&str> = line.split(' ').collect();
        record(step, store.read(&words));
    }
    insta::assert_json_snapshot!(golden);
}

/// `--token-env` and `--token-file` exclude each other at `remote add`, and the three token
/// flags of `remote set` exclude each other: usage errors, nothing written.
#[test]
fn token_sources_exclude_each_other() {
    let store = store();
    let forge = ["--forge", "forgejo", "--api", API];
    let mut add_both = forge.to_vec();
    add_both.extend(["--token-env", "FORGE_TOKEN", "--token-file", TOKEN_FILE]);
    let usage = add(&store, &add_both);
    assert_eq!(usage.exit(), 2, "{usage}");
    usage.err("E_INVALID_ARG");
    assert!(!remotes_file(&store).exists());

    add(&store, &forge).ok();
    let before = remotes_text(&store);
    let lines: [&[&str]; 3] = [
        &["--token-env", "FORGE_TOKEN", "--token-file", TOKEN_FILE],
        &["--token-env", "FORGE_TOKEN", "--no-token"],
        &["--token-file", TOKEN_FILE, "--no-token"],
    ];
    for flags in lines {
        let mut line = vec!["remote", "set", "origin"];
        line.extend(flags);
        let usage = store.read(&line);
        assert_eq!(usage.exit(), 2, "{usage}");
        usage.err("E_INVALID_ARG");
    }
    assert_eq!(remotes_text(&store), before);
}

/// A token file's path that is not absolute is refused by `remote add` and by `remote set`,
/// as `token_file_path`, before anything is written.
#[test]
fn a_relative_token_file_is_refused_by_add_and_by_set() {
    let store = store();
    let forge = ["--forge", "forgejo", "--api", API];
    let mut line = forge.to_vec();
    line.extend(["--token-file", "secrets/forge"]);
    let refused = add(&store, &line).err("E_INVALID_ARG");
    assert_eq!(refused["details"]["reason"], "token_file_path");
    assert!(!remotes_file(&store).exists());

    add(&store, &forge).ok();
    let before = remotes_text(&store);
    for path in ["secrets/forge", "./forge", "~/forge"] {
        let set = store.read(&["remote", "set", "origin", "--token-file", path]);
        let refused = set.err("E_INVALID_ARG");
        assert_eq!(refused["details"]["reason"], "token_file_path", "{path}");
    }
    assert_eq!(remotes_text(&store), before);
}

/// A token file that is not there is recorded by `remote add` and by `remote set`, which do not
/// open it; `remote list` names it, and the file of remotes holds its path alone.
#[test]
fn a_token_file_that_is_not_there_is_recorded() {
    let store = store();
    let added = add(
        &store,
        &[
            "--forge",
            "forgejo",
            "--api",
            API,
            "--token-file",
            TOKEN_FILE,
        ],
    )
    .ok();
    assert_eq!(added["token_file"], TOKEN_FILE);
    assert!(added.get("token_env").is_none(), "{added}");
    assert_eq!(listed(&store)[0]["token_file"], TOKEN_FILE);
    let text = remotes_text(&store);
    assert!(
        text.contains(&format!("token_file = \"{TOKEN_FILE}\"")),
        "{text}"
    );

    let other = "/nowhere/swarmops-test/other-token";
    let set = store
        .read(&["remote", "set", "origin", "--token-file", other])
        .ok();
    assert_eq!(set["token_file"], other);
    assert_eq!(listed(&store)[0]["token_file"], other);
}

/// A token file needs a forge: `remote add --token-file` without `--forge` is a usage error,
/// and `remote set --no-forge` on a remote with a token file is `token_file_without_forge`.
#[test]
fn a_token_file_needs_a_forge() {
    let store = store();
    let usage = add(&store, &["--token-file", TOKEN_FILE]);
    assert_eq!(usage.exit(), 2, "{usage}");
    usage.err("E_INVALID_ARG");
    assert!(!remotes_file(&store).exists());

    add(
        &store,
        &["--forge", "gitea", "--api", API, "--token-file", TOKEN_FILE],
    )
    .ok();
    let before = remotes_text(&store);
    let cleared = store.read(&["remote", "set", "origin", "--no-forge"]);
    let refused = cleared.err("E_INVALID_ARG");
    assert_eq!(refused["details"]["reason"], "token_file_without_forge");
    assert_eq!(remotes_text(&store), before);

    // With the token's source changed in the same call, the forge goes.
    let both = store
        .read(&[
            "remote",
            "set",
            "origin",
            "--no-forge",
            "--token-env",
            "GH_TOKEN",
        ])
        .ok();
    assert!(
        both.get("forge").is_none() && both.get("token_file").is_none(),
        "{both}"
    );
    assert_eq!(both["token_env"], "GH_TOKEN");
}

/// `remote set --no-token` forgets a variable and a file alike.
#[test]
fn remote_set_no_token_clears_both() {
    let store = store();
    add(&store, &["--token-env", "GH_TOKEN"]).ok();
    let cleared = store.read(&["remote", "set", "origin", "--no-token"]).ok();
    assert!(cleared.get("token_env").is_none(), "{cleared}");

    store
        .read(&[
            "remote",
            "set",
            "origin",
            "--forge",
            "forgejo",
            "--api",
            API,
            "--token-file",
            TOKEN_FILE,
        ])
        .ok();
    let cleared = store.read(&["remote", "set", "origin", "--no-token"]).ok();
    assert!(cleared.get("token_file").is_none(), "{cleared}");
    assert_eq!(cleared["forge"], "forgejo");
    let text = remotes_text(&store);
    assert!(!text.contains("token_"), "{text}");
}

/// `remote list` masks a user part of a hand-written `api` as it masks the URL's.
#[test]
fn remote_list_masks_the_api() {
    let store = store();
    let text = format!(
        "version = 1\n\n[[remote]]\nname = \"origin\"\nurl = \"{URL}\"\nbranch = \"main\"\n\
         forge = \"forgejo\"\napi = \"https://user:secret-pass@forge.example/api\"\n"
    );
    fs::write(remotes_file(&store), &text).expect("write remotes.toml");
    let list = store.read(&["remote", "list"]);
    assert!(!list.stdout.contains("secret-pass"), "{}", list.stdout);
    let remotes = list.ok();
    assert_eq!(
        remotes["remotes"][0]["api"],
        "https://***@forge.example/api"
    );
}

/// A key of an entry that a later build wrote survives a rewrite by `remote set`.
#[test]
fn a_later_build_s_key_survives_remote_set() {
    let store = store();
    let text = format!(
        "version = 1\n\n[[remote]]\nname = \"origin\"\nurl = \"{URL}\"\nbranch = \"main\"\n\
         later_key = \"kept\"\n"
    );
    fs::write(remotes_file(&store), &text).expect("write remotes.toml");
    store
        .read(&["remote", "set", "origin", "--forge", "gitea", "--api", API])
        .ok();
    let text = remotes_text(&store);
    assert!(text.contains("later_key = \"kept\""), "{text}");
    assert!(text.contains("forge = \"gitea\""), "{text}");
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
