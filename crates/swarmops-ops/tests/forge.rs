//! The forge kind of a remote (M41-1): `forge_remote`, the one function every bridge command
//! opens its remote through, and `remote set`, which names or clears the forge. Offline: the
//! file of remotes is written by hand where a test needs a state `remote add` would refuse.

use std::fs;
use std::path::{Path, PathBuf};

use swarmops_api::{ErrorCode, ForgeKind, OpError, RemoteAddReq, RemoteListReq, RemoteSetReq};
use swarmops_ops::LocalOps;
use swarmops_ops::auth::TokenRef;
use swarmops_store::utf8_path;
use tempfile::TempDir;

/// A fresh store in a temp dir of its own.
fn new_store() -> (TempDir, PathBuf, LocalOps) {
    let dir = tempfile::tempdir().expect("create a temp dir");
    let root = utf8_path::from_path_buf(dir.path().join("store")).expect("UTF-8 temp paths");
    let (ops, _) = LocalOps::init(&root, "acme").expect("create the store");
    (dir, root, ops)
}

/// The store's file of remotes.
fn remotes_path(root: &Path) -> PathBuf {
    root.join("remotes.toml")
}

/// `remotes.toml` written by hand: one remote `origin` at a loopback URL that nothing listens
/// on, with `extra` lines after its branch.
fn write_origin(root: &Path, extra: &str) {
    let text = format!(
        "version = 1\n\n[[remote]]\nname = \"origin\"\nurl = \"http://127.0.0.1:9/r.git\"\n\
         branch = \"main\"\n{extra}"
    );
    fs::write(remotes_path(root), text).expect("write remotes.toml");
}

/// The file of remotes as text.
fn remotes_text(root: &Path) -> String {
    fs::read_to_string(remotes_path(root)).expect("read remotes.toml")
}

/// Asserts that `error` is `E_INVALID_ARG` for `reason`, and returns it.
fn refused(result: Result<impl std::fmt::Debug, OpError>, reason: &str) -> OpError {
    let error = result.expect_err(reason);
    assert_eq!(error.code, "E_INVALID_ARG", "{reason}: {}", error.message);
    assert_eq!(error.details["reason"], reason, "{}", error.message);
    error
}

/// A remote that names no forge is a plain git remote: the function every bridge command opens
/// its remote through refuses it, with the remote and the way out.
#[test]
fn a_plain_remote_is_refused_as_forge_unset() {
    let (_dir, root, ops) = new_store();
    write_origin(&root, "");

    let error = refused(ops.forge_remote("origin"), "forge_unset");
    assert_eq!(error.details["remote"], "origin");
    let hint = error.hint.as_deref().unwrap_or_default();
    assert!(hint.contains("remote set"), "{hint}");
    assert!(hint.contains("--forge") && hint.contains("--api"), "{hint}");
}

/// A remote the store does not record is not found, and is no plain remote.
#[test]
fn no_such_remote_is_not_found() {
    let (_dir, root, ops) = new_store();
    write_origin(&root, "");

    let error = ops.forge_remote("upstream").expect_err("no such remote");
    assert_eq!(error.code, ErrorCode::RemoteNotFound.as_str());
    assert_eq!(error.details["remote"], "upstream");

    // A store with no file of remotes at all.
    let (_dir, _root, ops) = new_store();
    let error = ops.forge_remote("origin").expect_err("no such remote");
    assert_eq!(error.code, ErrorCode::RemoteNotFound.as_str());
}

/// A kind a later build wrote is listed, and the bridge refuses it as an unknown one.
#[test]
fn an_unknown_kind_is_refused_as_such() {
    let (_dir, root, ops) = new_store();
    write_origin(
        &root,
        "forge = \"other\"\napi = \"https://forge.example/api\"\n",
    );

    let error = refused(ops.forge_remote("origin"), "forge_unknown");
    assert_eq!(error.details["remote"], "origin");
    assert_eq!(error.details["forge"], "other");

    let listed = ops.remote_list(RemoteListReq::default()).expect("a list");
    assert_eq!(listed.remotes[0].forge.as_deref(), Some("other"));
}

/// A forge without its api, and an api without its forge, are refused where the remote is
/// used, naming the key that is missing; the file still reads, so a fetch is no
/// `E_STORE_CORRUPT` and the list answers.
#[test]
fn a_half_pair_is_refused_at_use_and_fetch_still_reads_the_file() {
    let (_dir, root, ops) = new_store();

    write_origin(&root, "forge = \"forgejo\"\n");
    let error = refused(ops.forge_remote("origin"), "forge_pair");
    assert_eq!(error.details["remote"], "origin");
    assert_eq!(error.details["key"], "api");

    write_origin(&root, "api = \"https://forge.example/api\"\n");
    let error = refused(ops.forge_remote("origin"), "forge_pair");
    assert_eq!(error.details["key"], "forge");

    // The list answers, with the half that is there.
    let listed = ops.remote_list(RemoteListReq::default()).expect("a list");
    assert_eq!(listed.remotes.len(), 1);
    assert_eq!(
        listed.remotes[0].api.as_deref(),
        Some("https://forge.example/api")
    );

    // A fetch reads the file: nothing listens at the URL, so it ends unreachable or in git's own
    // words, never as a corrupt store.
    let fetched = ops.fetch(swarmops_api::FetchReq::new("origin"));
    let error = fetched.expect_err("nothing listens there");
    assert_ne!(
        error.code,
        ErrorCode::StoreCorrupt.as_str(),
        "{}",
        error.message
    );
}

/// A base that breaks a rule is refused where the remote is used, as `forge_api`.
#[test]
fn a_bad_base_is_refused_at_use() {
    let (_dir, root, ops) = new_store();
    write_origin(
        &root,
        "forge = \"gitea\"\napi = \"http://forge.example/api\"\n",
    );

    let error = refused(ops.forge_remote("origin"), "forge_api");
    assert_eq!(error.details["remote"], "origin");
    assert_eq!(error.details["key"], "api");
}

/// A recorded forge opens: its name, its kind and its base, which owns what it holds.
#[test]
fn a_forge_remote_opens() {
    let (_dir, root, ops) = new_store();
    write_origin(
        &root,
        "forge = \"github\"\napi = \"https://api.forge.example:8443/v3/\"\n",
    );

    let remote = ops.forge_remote("origin").expect("a forge remote");
    assert_eq!(remote.name(), "origin");
    assert_eq!(remote.kind(), ForgeKind::Github);
    assert_eq!(remote.base().as_str(), "https://api.forge.example:8443/v3");
    assert_eq!(remote.base().host(), "api.forge.example:8443");
    assert!(remote.base().is_https());
}

/// `remote set` names a forge, changes it and clears it; each answer is the remote as `remote
/// list` shows it, and the file holds what the answer says.
#[test]
fn remote_set_names_and_clears_a_forge() {
    let (_dir, root, ops) = new_store();
    write_origin(&root, "token_env = \"FORGE_TOKEN\"\n");

    // 1. Named; the trailing `/` of the base is cut.
    let mut req = RemoteSetReq::new("origin");
    req.forge = Some(ForgeKind::Forgejo);
    req.api = Some("https://forge.example/api/".to_owned());
    let named = ops.remote_set(req).expect("set names the forge");
    assert_eq!(named.forge.as_deref(), Some("forgejo"));
    assert_eq!(named.api.as_deref(), Some("https://forge.example/api"));
    assert_eq!(named.token_env.as_deref(), Some("FORGE_TOKEN"));
    assert_eq!(named.url, "http://127.0.0.1:9/r.git");
    assert_eq!(named.branch, "main");
    let text = remotes_text(&root);
    assert!(text.contains("forge = \"forgejo\""), "{text}");
    assert!(
        text.contains("api = \"https://forge.example/api\""),
        "{text}"
    );
    let opened = ops.forge_remote("origin").expect("a forge remote");
    assert_eq!(opened.kind(), ForgeKind::Forgejo);

    // 2. The list shows the same remote.
    let listed = ops.remote_list(RemoteListReq::default()).expect("a list");
    assert_eq!(listed.remotes, [named]);

    // 3. Changed to another kind and base.
    let mut req = RemoteSetReq::new("origin");
    req.forge = Some(ForgeKind::Gitea);
    req.api = Some("http://127.0.0.1:3000/api/v1".to_owned());
    let changed = ops.remote_set(req).expect("set changes the forge");
    assert_eq!(changed.forge.as_deref(), Some("gitea"));
    assert_eq!(changed.api.as_deref(), Some("http://127.0.0.1:3000/api/v1"));
    assert_eq!(remotes_text(&root).matches("[[remote]]").count(), 1);

    // 4. Cleared: both keys go, the rest stays.
    let mut req = RemoteSetReq::new("origin");
    req.no_forge = true;
    let cleared = ops.remote_set(req).expect("set clears the forge");
    assert_eq!((cleared.forge, cleared.api), (None, None));
    assert_eq!(cleared.token_env.as_deref(), Some("FORGE_TOKEN"));
    let text = remotes_text(&root);
    assert!(
        !text.contains("forge = ") && !text.contains("api = "),
        "{text}"
    );
    assert!(text.contains("token_env = \"FORGE_TOKEN\""), "{text}");
    refused(ops.forge_remote("origin"), "forge_unset");
}

/// `remote set` that names nothing, half a pair, a base the rules refuse, or a remote that is
/// not there, changes nothing.
#[test]
fn remote_set_with_nothing_named_is_refused() {
    let (_dir, root, ops) = new_store();
    write_origin(&root, "");
    let before = remotes_text(&root);

    refused(
        ops.remote_set(RemoteSetReq::new("origin")),
        "nothing_to_set",
    );

    let mut half = RemoteSetReq::new("origin");
    half.forge = Some(ForgeKind::Github);
    refused(ops.remote_set(half), "forge_pair");

    let mut half = RemoteSetReq::new("origin");
    half.api = Some("https://forge.example/api".to_owned());
    refused(ops.remote_set(half), "forge_pair");

    let mut both = RemoteSetReq::new("origin");
    both.forge = Some(ForgeKind::Github);
    both.api = Some("https://forge.example/api".to_owned());
    both.no_forge = true;
    refused(ops.remote_set(both), "forge_pair");

    let mut only = RemoteSetReq::new("origin");
    only.forge = Some(ForgeKind::Github);
    only.no_forge = true;
    refused(ops.remote_set(only), "forge_pair");

    let mut bad = RemoteSetReq::new("origin");
    bad.forge = Some(ForgeKind::Github);
    bad.api = Some("http://forge.example/api".to_owned());
    let error = refused(ops.remote_set(bad), "forge_api");
    assert_eq!(error.details["key"], "api");

    let mut missing = RemoteSetReq::new("upstream");
    missing.no_forge = true;
    let error = ops.remote_set(missing).expect_err("no such remote");
    assert_eq!(error.code, ErrorCode::RemoteNotFound.as_str());

    assert_eq!(remotes_text(&root), before);
}

/// `remote add` checks the pair and the base before it writes anything.
#[test]
fn remote_add_refuses_a_bad_forge_before_it_writes() {
    let (_dir, root, ops) = new_store();

    let mut half = RemoteAddReq::new("origin", "https://h/r.git");
    half.branch = Some("main".to_owned());
    half.forge = Some(ForgeKind::Gitea);
    refused(ops.remote_add(half), "forge_pair");

    let mut half = RemoteAddReq::new("origin", "https://h/r.git");
    half.branch = Some("main".to_owned());
    half.api = Some("https://h/api".to_owned());
    refused(ops.remote_add(half), "forge_pair");

    let mut bad = RemoteAddReq::new("origin", "https://h/r.git");
    bad.branch = Some("main".to_owned());
    bad.forge = Some(ForgeKind::Gitea);
    bad.api = Some("https://h/api?x=1".to_owned());
    refused(ops.remote_add(bad), "forge_api");

    assert!(!remotes_path(&root).exists());
}

/// A `so://` remote is native sync's: it takes no forge, at `remote add` or at `remote set`.
#[test]
fn a_native_remote_takes_no_forge() {
    let (_dir, root, ops) = new_store();

    let mut req = RemoteAddReq::new("hub", "so://ada@hub.example/acme");
    req.forge = Some(ForgeKind::Forgejo);
    req.api = Some("https://forge.example/api".to_owned());
    refused(ops.remote_add(req), "forge_native");
    assert!(!remotes_path(&root).exists());

    // Recorded without one, it takes none later either.
    let added = ops
        .remote_add(RemoteAddReq::new("hub", "so://ada@hub.example/acme"))
        .expect("a native remote is recorded");
    assert_eq!((added.forge, added.api), (None, None));
    let before = remotes_text(&root);
    let mut req = RemoteSetReq::new("hub");
    req.forge = Some(ForgeKind::Forgejo);
    req.api = Some("https://forge.example/api".to_owned());
    refused(ops.remote_set(req), "forge_native");
    assert_eq!(remotes_text(&root), before);

    // And it is a plain remote to a bridge command.
    refused(ops.forge_remote("hub"), "forge_unset");
}

/// A remote whose file names both a token variable and a token file, by hand, is refused where
/// it is used (`token_source`), and so is a token file's path that is not absolute
/// (`token_file_path`); the list still answers, with both.
#[test]
fn both_token_keys_are_refused_at_use() {
    let (_dir, root, ops) = new_store();
    let forge = "forge = \"forgejo\"\napi = \"https://forge.example/api\"\n";

    write_origin(
        &root,
        &format!("{forge}token_env = \"FORGE_TOKEN\"\ntoken_file = \"/run/secrets/forge\"\n"),
    );
    let error = refused(ops.forge_remote("origin"), "token_source");
    assert_eq!(error.details["remote"], "origin");
    let listed = ops.remote_list(RemoteListReq::default()).expect("a list");
    assert_eq!(listed.remotes[0].token_env.as_deref(), Some("FORGE_TOKEN"));
    assert_eq!(
        listed.remotes[0].token_file.as_deref(),
        Some("/run/secrets/forge")
    );

    write_origin(&root, &format!("{forge}token_file = \"secrets/forge\"\n"));
    let error = refused(ops.forge_remote("origin"), "token_file_path");
    assert_eq!(error.details["remote"], "origin");

    // One source each: the variable, or the file, by reference; or none.
    write_origin(
        &root,
        &format!("{forge}token_file = \"/run/secrets/forge\"\n"),
    );
    let remote = ops.forge_remote("origin").expect("a forge remote");
    assert_eq!(
        remote.source(),
        Some(&TokenRef::File("/run/secrets/forge".into()))
    );
    write_origin(&root, &format!("{forge}token_env = \"FORGE_TOKEN\"\n"));
    let remote = ops.forge_remote("origin").expect("a forge remote");
    assert_eq!(
        remote.source(),
        Some(&TokenRef::Env("FORGE_TOKEN".to_owned()))
    );
    write_origin(&root, forge);
    let remote = ops.forge_remote("origin").expect("a forge remote");
    assert_eq!(remote.source(), None);
}

/// `remote set` names a token's source in place of the other, clears both, and refuses two
/// sources, a relative path, and a token file on a remote that ends with no forge; a refusal
/// writes nothing.
#[test]
fn remote_set_names_one_token_source() {
    let (_dir, root, ops) = new_store();
    write_origin(&root, "token_env = \"FORGE_TOKEN\"\n");
    let before = remotes_text(&root);

    // 1. Refusals, before anything is written.
    let mut file = RemoteSetReq::new("origin");
    file.token_file = Some("/run/secrets/forge".to_owned());
    refused(ops.remote_set(file), "token_file_without_forge");
    let mut two = RemoteSetReq::new("origin");
    two.token_env = Some("OTHER".to_owned());
    two.token_file = Some("/run/secrets/forge".to_owned());
    refused(ops.remote_set(two), "token_source");
    let mut two = RemoteSetReq::new("origin");
    two.token_env = Some("OTHER".to_owned());
    two.no_token = true;
    refused(ops.remote_set(two), "token_source");
    let mut relative = RemoteSetReq::new("origin");
    relative.forge = Some(ForgeKind::Forgejo);
    relative.api = Some("https://forge.example/api".to_owned());
    relative.token_file = Some("secrets/forge".to_owned());
    refused(ops.remote_set(relative), "token_file_path");
    assert_eq!(remotes_text(&root), before);

    // 2. A forge and a file, which is not opened (there is none), in place of the variable.
    let mut req = RemoteSetReq::new("origin");
    req.forge = Some(ForgeKind::Forgejo);
    req.api = Some("https://forge.example/api".to_owned());
    req.token_file = Some("/nowhere/forge-token".to_owned());
    let set = ops.remote_set(req).expect("a forge and its token file");
    assert_eq!(set.token_file.as_deref(), Some("/nowhere/forge-token"));
    assert_eq!(set.token_env, None);

    // 3. The forge cleared alone would leave a token file with no forge: refused.
    let mut clear = RemoteSetReq::new("origin");
    clear.no_forge = true;
    refused(ops.remote_set(clear), "token_file_without_forge");

    // 4. No token at all, then the forge cleared.
    let mut none = RemoteSetReq::new("origin");
    none.no_token = true;
    let set = ops.remote_set(none).expect("no token");
    assert_eq!((set.token_env, set.token_file), (None, None));
    let mut clear = RemoteSetReq::new("origin");
    clear.no_forge = true;
    ops.remote_set(clear).expect("the forge cleared");
    let text = remotes_text(&root);
    assert!(!text.contains("token_"), "{text}");
}

/// `remote add` refuses both sources, a relative token file and a token file without a forge,
/// before it writes anything; with a forge, the file is recorded unopened.
#[test]
fn remote_add_checks_the_token_file() {
    let (_dir, root, ops) = new_store();
    let req = |token_file: &str, forge: bool, token_env: bool| {
        let mut req = RemoteAddReq::new("origin", "https://h/r.git");
        req.branch = Some("main".to_owned());
        if forge {
            req.forge = Some(ForgeKind::Gitea);
            req.api = Some("https://h/api".to_owned());
        }
        if token_env {
            req.token_env = Some("FORGE_TOKEN".to_owned());
        }
        req.token_file = Some(token_file.to_owned());
        req
    };
    let without = ops.remote_add(req("/run/secrets/forge", false, false));
    refused(without, "token_file_without_forge");
    let both = ops.remote_add(req("/run/secrets/forge", true, true));
    refused(both, "token_source");
    refused(ops.remote_add(req("forge", true, false)), "token_file_path");
    assert!(!remotes_path(&root).exists());

    let added = ops
        .remote_add(req("/nowhere/forge-token", true, false))
        .expect("recorded");
    assert_eq!(added.token_file.as_deref(), Some("/nowhere/forge-token"));
    let text = remotes_text(&root);
    assert!(
        text.contains("token_file = \"/nowhere/forge-token\""),
        "{text}"
    );
}

/// `remote list` masks a user part in a hand-written `api` as it masks one in the URL.
#[test]
fn remote_list_masks_the_api_s_user_part() {
    let (_dir, root, ops) = new_store();
    write_origin(
        &root,
        "forge = \"gitea\"\napi = \"https://user:pass@forge.example/api\"\n",
    );
    let listed = ops.remote_list(RemoteListReq::default()).expect("a list");
    assert_eq!(
        listed.remotes[0].api.as_deref(),
        Some("https://***@forge.example/api")
    );
    let error = refused(ops.forge_remote("origin"), "forge_api");
    assert!(!error.message.contains("pass"), "{}", error.message);
}
