//! The git remotes of a store (M13): `remotes.toml`, `remote add`, `remote set`, `remote remove`,
//! `remote list`, `fetch` and `clone` (operations spec §1's `clone_repo`, `remote_*` and
//! `fetch` rows, §6).
//!
//! Client-side operations, as `git import` is: each spawns the user's git on this host against
//! the store's mirror, so none is a [`StoreOps`] operation; the MCP
//! server offers `remote_list` and `fetch`, which take a remote by its name only. The commands
//! that change the remotes or the mirror hold the mirror's lock for their whole run: the public
//! forms take it, and the locked forms (`*_locked`) receive it from a command that holds it
//! already (`clone`, and `sync`'s fetch), since it is not re-entrant.
//!
//! ```text
//!   fetch <remote>
//!     remotes.toml ──▶ the remote (E_REMOTE_NOT_FOUND)
//!     git/lock     ──▶ held to the end (E_BUSY at once)
//!     mirror.git   ──▶ made or set aside and made again; stale git lock files removed
//!     git fetch    ──▶ refs/incoming/<remote>/{heads,tags}/*, fsck on receive
//!     closure check ─▶ every object the incoming refs reach is there (E_REMOTE_REJECTED
//!                      bad_objects otherwise, nothing moved)
//!     import       ──▶ the followed branch's incoming ref is read, each object against its id;
//!                      its commits become changesets, no ref moves (a refusal: no tracking ref
//!                      moved)
//!     promote      ──▶ refs/remotes/<remote>/*, refs/remote-tags/<remote>/* by compare-and-swap,
//!                      only after the import
//!     git gc --auto
//!   clone <url> --into <dir>
//!     init (or open, to resume) ──▶ lock ──▶ remote add ──▶ fetch ──▶ import into main
//! ```
//!
//! A `so://` remote is native sync's (the native sync design §2): it has no mirror and follows
//! `main` unless told otherwise; its fetch adopts the upstream's changesets with their ids and
//! moves the tracking refs `remote/<remote>/<ref>` (`crate::native`'s fetch), and its clone makes
//! `main` at the followed branch's head.
//!
//! `remotes.toml` is read and written whole, through the store's own filesystem seam
//! ([`swarmops_repo::Repo::store_fs`]), and only under the mirror's lock when written, so two
//! writers never lose each other's line. A key of an entry this build does not know is kept when
//! read and written back, after the keys it knows, by every rewrite: a later build's key survives
//! this build's `remote add`, `set` and `remove`. A `version` other than 1 is
//! `E_STORE_CORRUPT`.
//!
//! A remote may name its forge (M41): `forge` (`github`, `forgejo` or `gitea`) and `api`, the
//! base address of the forge's API, set by `remote add` and `remote set`. The file stays at
//! `version = 1`: a build before M41 reads a file that holds them and ignores them, and drops
//! them when it next writes the file, after which the remote is a plain git remote. No value of
//! the two keys is checked where the file is read, so that a mistaken one stops no fetch, push or
//! sync; [`crate::forge`] checks them where a bridge command opens its remote.
//!
//! A forge remote may name the file that holds its token (`token_file`, M41-2), by an absolute
//! path on the caller's host, in place of a variable (`token_env`); never both. Nothing here
//! opens the file: a forge request reads it ([`auth::TokenRef`]), and no git transfer does.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use swarmops_api::remote::MAX_FETCH_BRANCHES;
use swarmops_api::{
    BranchUpdate, CloneReq, CloneResp, ErrorCode, FetchReq, FetchResp, Identity, InfoReq,
    LossyClass, OpError, RemoteAddReq, RemoteHead, RemoteInfo, RemoteList, RemoteListReq,
    RemoteRemoveReq, RemoteRemoveResp, RemoteSetReq, StoreOps,
};
use swarmops_core::ChangesetId;
use swarmops_git::mirror::{Mirror, MirrorLock, Rebuilt};
use swarmops_git::transport::{Credential, GitCli, RefSpec, RemoteUrl, Transport, UrlRefused};
use swarmops_git::{GitOid, GixSource, ImportError, ImportReport, ImportRequest, LossySet};
use swarmops_repo::RepoError;
use swarmops_store::utf8_path;
use swarmops_store::{IoFailure, SYSTEM_GIT, StoreError};

use crate::auth;
use crate::error::{self, Phase};
use crate::forge;
use crate::local::{LocalOps, Recording, Resolved};
use crate::native;
use crate::signing::gate::Gate;

/// The store's file of remotes, in its root; the `store_file` its errors name.
const REMOTES_TOML: &str = "remotes.toml";

/// The only `version` of `remotes.toml` this build reads and writes.
const VERSION: u32 = 1;

/// The first line of every `remotes.toml` written.
const HEADER: &str = "# Written by `so remote add|set|remove` and `so clone`; read by fetch, \
                      push, sync and remote list.\n";

/// The mirror as errors name it: relative to the store's root, never a host path.
const MIRROR_GIT: &str = "git/mirror.git";

/// The store ref a clone imports the followed branch into.
const MAIN: &str = "main";

/// The branch a remote follows when its `HEAD` names none, and the warning that says so.
const FALLBACK_BRANCH: &str = "main";
const BRANCH_UNKNOWN: &str = "default_branch_unknown";

/// A name `so sync status` takes as its subcommand, so no remote may have it.
const SUBCOMMAND: &str = "status";

/// The longest branch or variable name accepted, in bytes.
const MAX_LEN: usize = 255;

/// What `remote list` shows in place of a credential a stored URL holds.
const CREDENTIAL_MARK: &str = "***";

/// The suffix git keeps for its lock files, which no branch name may end with.
const LOCK_SUFFIX: &str = ".lock";

/// `remotes.toml` as written: its version, then one table per remote.
#[derive(Serialize, Deserialize, Debug, Default)]
struct RemotesFile {
    version: u32,
    #[serde(default, rename = "remote")]
    remotes: Vec<Entry>,
}

/// One `[[remote]]` table.
#[derive(Serialize, Deserialize, Debug, Clone)]
struct Entry {
    name: String,
    url: String,
    branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    forge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_file: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lossy: Vec<LossyClass>,
    /// The keys this build does not know, as read: written back after the others.
    #[serde(flatten)]
    unknown: toml::Table,
}

/// The `version` key alone, read before the rest so that another version is named as such.
#[derive(Deserialize)]
struct Versioned {
    version: i64,
}

impl Entry {
    /// The remote as the API gives it, with `warnings`.
    fn info(&self, warnings: Option<Vec<String>>) -> RemoteInfo {
        let mut out = RemoteInfo::new(
            self.name.clone(),
            self.url.clone(),
            self.branch.clone(),
            self.lossy.clone(),
        );
        out.forge.clone_from(&self.forge);
        out.api.clone_from(&self.api);
        out.token_env.clone_from(&self.token_env);
        out.token_file.clone_from(&self.token_file);
        out.warnings = warnings;
        out
    }

    /// The remote as `remote list` shows it: its URL and its API base [`masked`].
    fn shown(&self) -> RemoteInfo {
        let mut out = self.info(None);
        out.url = masked(&self.url);
        out.api = self.api.as_deref().map(masked);
        out
    }

    /// The entry that records `info`.
    fn of(info: &RemoteInfo) -> Entry {
        Entry {
            name: info.name.clone(),
            url: info.url.clone(),
            branch: info.branch.clone(),
            forge: info.forge.clone(),
            api: info.api.clone(),
            token_env: info.token_env.clone(),
            token_file: info.token_file.clone(),
            lossy: info.lossy.clone(),
            unknown: toml::Table::new(),
        }
    }
}

/// What a clone's directory holds before the clone.
enum Place {
    /// Nothing, or an empty directory: a store is made there.
    Free,
    /// Something else: a store a clone may resume into, or not.
    Taken,
}

impl LocalOps {
    /// `clone`: a store made at `req.path` (or, to resume an interrupted clone, the one there),
    /// `req.url` recorded as `req.remote`, fetched, and its followed branch imported into
    /// `main` by `who`; the ref move is recorded in `resolved`. An associated function, as
    /// [`LocalOps::init`] is: there is no store to open before it. It needs an identity: it
    /// moves `main`.
    ///
    /// A store there is resumed when it records `req.remote` at the same URL, or records no
    /// remote and no ref (a clone stopped before it recorded its remote leaves one); anything
    /// else there is `E_EXISTS`. An error after the store was made says so
    /// (`details.created: true`), and the same clone run again resumes.
    pub fn clone_repo(
        req: CloneReq,
        who: &Identity,
        resolved: &Resolved,
    ) -> Result<(LocalOps, CloneResp), OpError> {
        let CloneReq {
            url,
            path,
            name,
            branch,
            remote,
            token_env,
            lossy,
            ..
        } = req;
        let at = Path::new(&path);

        // 1. Every argument checked before anything is made.
        check_url(&url)?;
        check_name(&remote)?;
        check_token_env(token_env.as_deref())?;
        if let Some(branch) = &branch {
            check_branch(branch)?;
        }
        let mut add = RemoteAddReq::new(remote, url);
        add.branch = branch;
        add.token_env = token_env;
        add.lossy = lossy;

        // 2. The store: made, or the one an interrupted clone left, opened.
        let (ops, made) = match place(at)? {
            Place::Free => {
                let store_name = name.unwrap_or_else(|| repo_name(&add.url));
                (made_store(at, &store_name)?, true)
            }
            Place::Taken => (resumable(at, &add)?, false),
        };

        // 3. Under one mirror lock: the remote, its fetch, and main.
        let resp = ops
            .recording(resolved)
            .clone_into(add, who)
            .map_err(|e| if made { created(at, e) } else { e })?;
        Ok((ops, resp))
    }

    /// `remote add` as a request of its own ([`Recording::remote_add`]).
    pub fn remote_add(&self, req: RemoteAddReq) -> Result<RemoteInfo, OpError> {
        self.recording(&Resolved::default()).remote_add(req)
    }

    /// `remote set` as a request of its own ([`Recording::remote_set`]).
    pub fn remote_set(&self, req: RemoteSetReq) -> Result<RemoteInfo, OpError> {
        self.recording(&Resolved::default()).remote_set(req)
    }

    /// `remote remove` as a request of its own ([`Recording::remote_remove`]).
    pub fn remote_remove(&self, req: RemoteRemoveReq) -> Result<RemoteRemoveResp, OpError> {
        self.recording(&Resolved::default()).remote_remove(req)
    }

    /// `remote list` as a request of its own ([`Recording::remote_list`]).
    pub fn remote_list(&self, req: RemoteListReq) -> Result<RemoteList, OpError> {
        self.recording(&Resolved::default()).remote_list(req)
    }

    /// `fetch` as a request of its own ([`Recording::fetch`]).
    pub fn fetch(&self, req: FetchReq) -> Result<FetchResp, OpError> {
        self.recording(&Resolved::default()).fetch(req)
    }
}

impl Recording<'_> {
    /// `remote add`: records `req.name` at `req.url` in `remotes.toml`, under the mirror's lock,
    /// which it takes. It needs no identity: it writes remotes.toml and the mirror, no store
    /// object.
    pub fn remote_add(&self, req: RemoteAddReq) -> Result<RemoteInfo, OpError> {
        let mirror = self.mirror()?;
        let lock = mirror.lock().map_err(error::mirror_error)?;
        self.remote_add_locked(&lock, req)
    }

    /// `remote set`: names `req.name`'s forge and the base of its API, changes them, or clears
    /// them (`no_forge`), and names the source of its token (`token_env`, `token_file`) or
    /// forgets it (`no_token`), under the mirror's lock, which it takes. It changes nothing else
    /// of the remote: a URL or a branch is changed by `remote remove` and `remote add`, which
    /// delete the mirror's refs and the lease the next push reads. The answer is the remote as
    /// `remote list` shows it. A token file is not opened.
    ///
    /// It needs no identity: it writes remotes.toml and nothing else.
    pub fn remote_set(&self, req: RemoteSetReq) -> Result<RemoteInfo, OpError> {
        let RemoteSetReq {
            name,
            forge,
            api,
            no_forge,
            token_env,
            token_file,
            no_token,
            ..
        } = req;

        // 1. The arguments: a pair or `no_forge` or neither, one token source or `no_token` or
        //    none, and some change named.
        let named = if no_forge {
            if forge.is_some() || api.is_some() {
                return Err(forge::refused(
                    "forge_pair",
                    "forge",
                    "no_forge clears the forge and its API address: it names neither",
                ));
            }
            None
        } else {
            forge::named(forge, api.as_deref())?
        };
        let token = token_change(token_env, token_file, no_token)?;
        if named.is_none() && !no_forge && token.is_none() {
            return Err(nothing_to_set(&name));
        }

        // 2. The remote, which must be there, under the mirror's lock.
        let mirror = self.mirror()?;
        let _lock = mirror.lock().map_err(error::mirror_error)?;
        let mut file = self.read_remotes()?;
        let Some(entry) = file.remotes.iter_mut().find(|entry| entry.name == name) else {
            return Err(error::remote_not_found(&name));
        };
        if named.is_some() && native::url::is_native(&entry.url) {
            return Err(forge::native());
        }

        // 3. Its keys, a token file only on a remote that ends with a forge, and its line
        //    written.
        if let Some((kind, base)) = named {
            entry.forge = Some(kind.as_str().to_owned());
            entry.api = Some(base.as_str().to_owned());
        } else if no_forge {
            (entry.forge, entry.api) = (None, None);
        }
        if let Some((token_env, token_file)) = token {
            (entry.token_env, entry.token_file) = (token_env, token_file);
        }
        if entry.token_file.is_some() && entry.forge.is_none() {
            return Err(token_file_without_forge(&name));
        }
        let shown = entry.shown();
        self.write_remotes(&file)?;
        Ok(shown)
    }

    /// `remote remove`: forgets `req.name`, and the mirror's refs of it, under the mirror's
    /// lock, which it takes. It needs no identity: it writes remotes.toml and the mirror, no
    /// store object.
    pub fn remote_remove(&self, req: RemoteRemoveReq) -> Result<RemoteRemoveResp, OpError> {
        let RemoteRemoveReq { name, .. } = req;
        let mirror = self.mirror()?;
        let lock = mirror.lock().map_err(error::mirror_error)?;

        // 1. The remote, which must be there.
        let mut file = self.read_remotes()?;
        let Some(at) = file.remotes.iter().position(|entry| entry.name == name) else {
            return Err(error::remote_not_found(&name));
        };

        // 2. Its mirror refs first: a crash before the file's write leaves the remote, which
        // the next fetch fills again. A native remote has no mirror.
        let mut removed_refs = 0;
        if !native::url::is_native(&file.remotes[at].url) {
            let (mirror, _) = ready(mirror, &lock)?;
            removed_refs = mirror.remove_remote(&name).map_err(error::mirror_error)?;
        }

        // 3. Its line.
        file.remotes.remove(at);
        self.write_remotes(&file)?;
        Ok(RemoteRemoveResp::new(name, removed_refs))
    }

    /// `remote list`: the remotes `remotes.toml` records, read without the lock, each URL's
    /// credential masked.
    pub fn remote_list(&self, _req: RemoteListReq) -> Result<RemoteList, OpError> {
        let file = self.read_remotes()?;
        let remotes = file.remotes.iter().map(Entry::shown).collect();
        Ok(RemoteList::new(remotes))
    }

    /// `fetch`: the remote's branches and tags into the mirror, and its followed branch's
    /// commits into the store, under the mirror's lock, which it takes. It needs no identity:
    /// it moves no ref and records no agent. A native remote's fetch moves its tracking refs and
    /// makes its tags, recorded as moved by `remote/<remote>`.
    pub fn fetch(&self, req: FetchReq) -> Result<FetchResp, OpError> {
        let FetchReq { remote, .. } = req;
        let remote = self.remote(&remote)?;
        let mirror = self.mirror()?;
        let lock = mirror.lock().map_err(error::mirror_error)?;
        self.fetch_locked(&lock, &remote)
    }

    /// `remote add` under the mirror's `lock`, which the caller holds.
    pub(crate) fn remote_add_locked(
        &self,
        lock: &MirrorLock,
        req: RemoteAddReq,
    ) -> Result<RemoteInfo, OpError> {
        let RemoteAddReq {
            name,
            url,
            branch,
            forge,
            api,
            token_env,
            token_file,
            lossy,
            ..
        } = req;

        // 1. The arguments, then the name's uniqueness.
        check_name(&name)?;
        let native = check_url(&url)?;
        check_token_env(token_env.as_deref())?;
        if let Some(path) = &token_file {
            if token_env.is_some() {
                return Err(token_source());
            }
            auth::check_token_file_path(path)?;
        }
        if let Some(branch) = &branch {
            check_branch(branch)?;
        }
        let forge = forge::named(forge, api.as_deref())?;
        if forge.is_some() && matches!(native, Wire::Native) {
            return Err(forge::native());
        }
        if token_file.is_some() && forge.is_none() {
            return Err(token_file_without_forge(&name));
        }
        let mut file = self.read_remotes()?;
        if file.remotes.iter().any(|entry| entry.name == name) {
            return Err(remote_exists(&name));
        }

        // 2. The mirror, made first; then the followed branch, the remote's default when none
        // is given (a network call). A native remote has no mirror, and follows main.
        let (branch, warnings) = match native {
            Wire::Native => (branch.unwrap_or_else(|| MAIN.to_owned()), Vec::new()),
            Wire::Git(parsed) => {
                self.git_branch(lock, &parsed, branch, &name, token_env.as_deref())?
            }
        };

        // 3. Recorded.
        let mut info = RemoteInfo::new(name, url, branch, lossy);
        if let Some((kind, base)) = forge {
            info.forge = Some(kind.as_str().to_owned());
            info.api = Some(base.as_str().to_owned());
        }
        info.token_env = token_env;
        info.token_file = token_file;
        info.warnings = (!warnings.is_empty()).then_some(warnings);
        file.remotes.push(Entry::of(&info));
        self.write_remotes(&file)?;
        Ok(info)
    }

    /// A git remote's mirror, made, and its followed branch: `branch`, else the remote's
    /// default (a network call); with the warnings of both.
    fn git_branch(
        &self,
        lock: &MirrorLock,
        parsed: &RemoteUrl,
        branch: Option<String>,
        name: &str,
        token_env: Option<&str>,
    ) -> Result<(String, Vec<String>), OpError> {
        let (_, mut warnings) = ready(self.mirror()?, lock)?;
        let branch = if let Some(branch) = branch {
            branch
        } else {
            let cred = auth::credential(parsed, token_env, &auth::process_env)?;
            let (branch, unknown) = default_branch(parsed, &cred, name)?;
            warnings.extend(unknown);
            branch
        };
        Ok((branch, warnings))
    }

    /// `fetch` of `remote` under the mirror's `lock`, which the caller holds.
    pub(crate) fn fetch_locked(
        &self,
        lock: &MirrorLock,
        remote: &RemoteInfo,
    ) -> Result<FetchResp, OpError> {
        if native::url::is_native(&remote.url) {
            return self.fetch_native(remote);
        }
        let name = remote.name.as_str();
        let failed = |e| error::transport_error(e, name, Phase::Fetch);

        // 1. The mirror, made or rebuilt, its stale git lock files removed.
        let (mirror, mut warnings) = ready(self.mirror()?, lock)?;
        let url = RemoteUrl::parse(&remote.url).map_err(error::url_refused)?;
        let cred = auth::credential(&url, remote.token_env.as_deref(), &auth::process_env)?;
        let git = GitCli::find().map_err(failed)?;

        // 2. git fetch into the incoming refs, then the closure check of their tips: every
        //    object they reach and no other ref does is in the mirror, none checked against its
        //    id (step 3's import checks what it reads). A failure returns here: nothing
        //    imported, no tracking ref moved.
        let branches = mirror.branches(name).map_err(error::mirror_error)?;
        let tags = mirror.tags(name).map_err(error::mirror_error)?;
        git.fetch(mirror.git_dir(), &url, &cred, &refspecs(name))
            .map_err(failed)?;
        let incoming = mirror.incoming(name).map_err(error::mirror_error)?;
        let tips: BTreeSet<GitOid> = incoming.values().copied().collect();
        let tips: Vec<GitOid> = tips.into_iter().collect();
        git.closed(mirror.git_dir(), &tips).map_err(failed)?;

        // 3. The followed branch's commits into the store, read from its incoming ref, each
        //    object against its id, no ref moved. A refusal returns here: no tracking ref moved.
        let incoming_ref = incoming_ref(name, &remote.branch);
        let mut report = None;
        if incoming.contains_key(&incoming_name(&remote.branch)) {
            let request = ImportRequest::objects_only(incoming_ref.as_str());
            report = Some(self.import_from(&mirror, request, &remote.lossy, &incoming_ref)?);
        }

        // 4. The tracking refs and remote tags moved to the incoming refs, between two readings
        //    of the remote's refs in the mirror. A crash between the import and here is finished
        //    by the next fetch: it imports nothing and moves what is left.
        mirror
            .promote(name, &branches, &tags)
            .map_err(error::mirror_error)?;
        let branches_now = mirror.branches(name).map_err(error::mirror_error)?;
        let tags_now = mirror.tags(name).map_err(error::mirror_error)?;
        let old = branches.get(&remote.branch).copied();

        // 5. git's housekeeping; its failure costs disk, not the fetch.
        if let Err(e) = git.gc_auto(mirror.git_dir()) {
            warnings.push(format!("gc_auto_failed: {}", failed(e).message));
        }

        // 6. The response.
        let head = report
            .as_ref()
            .map(|report| remote_head(report.git_head, report.head));
        let old_head = match (old, &head) {
            (Some(oid), Some(head)) if oid.to_string() == head.sha => Some(head.clone()),
            (Some(oid), _) => self.known_head(oid)?,
            (None, _) => None,
        };
        let imported = report.as_ref().map_or(0, |report| report.imported);
        if let Some(report) = report {
            warnings.extend(report.warnings);
        }
        let (moved, branches_truncated) = moved_branches(&branches, &branches_now);
        let mut out = FetchResp::new(
            name.to_owned(),
            remote.branch.clone(),
            imported,
            moved,
            branches_truncated,
            changed(&tags, &tags_now),
        );
        out.head = head;
        out.old_head = old_head;
        out.warnings = (!warnings.is_empty()).then_some(warnings);
        Ok(out)
    }

    /// A clone's steps on its store, under one mirror lock: `add`'s remote recorded (unless a
    /// clone it resumes recorded it), fetched, and its followed branch imported into `main` by
    /// `who`.
    fn clone_into(&self, add: RemoteAddReq, who: &Identity) -> Result<CloneResp, OpError> {
        // A clone resumed into a store whose signing file marks main moves it unsigned: refused,
        // before the mirror is locked.
        Gate::new(self.ops, who).closed(MAIN, "clone")?;
        let mirror = self.mirror()?;
        let lock = mirror.lock().map_err(error::mirror_error)?;

        // 1. The remote, and its fetch.
        let recorded = self.find(&add.name)?;
        let remote = match recorded {
            Some(entry) => entry.info(None),
            None => self.remote_add_locked(&lock, add)?,
        };
        let fetched = self.fetch_locked(&lock, &remote)?;

        // 2. The followed branch into main, as `git import` moves it; an empty remote leaves
        // no main.
        let mut imported = fetched.imported;
        let mut main = None;
        let native_head = (fetched.head.as_ref()).filter(|_| native::url::is_native(&remote.url));
        if let Some(head) = native_head {
            let head = head
                .changeset
                .parse()
                .map_err(|_| error::error(ErrorCode::Internal, "the fetch gave no changeset id"))?;
            self.clone_main(ChangesetId::new(head), who)?;
            main = Some(head.to_string());
        } else if fetched.head.is_some() {
            let git_ref = tracking_ref(&remote.name, &remote.branch);
            let request = ImportRequest::new(git_ref.as_str(), MAIN, who.agent());
            let report = self.import_from(&mirror, request, &remote.lossy, &git_ref)?;
            self.resolved.record(MAIN, report.head);
            imported += report.imported;
            main = Some(report.head.to_string());
        }

        // 3. The response.
        let repo = self.repo_info(InfoReq::default())?;
        let mut out = CloneResp::new(repo, remote, fetched, imported);
        out.main = main;
        Ok(out)
    }

    /// Imports `git_ref` of `mirror` as `request` says, with the classes `lossy` allows; the
    /// repairs its writes made are recorded.
    fn import_from(
        &self,
        mirror: &Mirror,
        mut request: ImportRequest,
        lossy: &[LossyClass],
        git_ref: &str,
    ) -> Result<ImportReport, OpError> {
        let failed = |e: ImportError| error::git_import_error(e, MIRROR_GIT, git_ref);
        let source = GixSource::open(mirror.git_dir()).map_err(|e| failed(e.into()))?;
        request.lossy = lossy_set(lossy);
        request.memo_key.clone_from(&self.ops.memo_key);
        let report = swarmops_git::import(&self.ops.repo, &source, &request).map_err(failed)?;
        self.resolved.record_recovered(report.recovered);
        Ok(report)
    }

    /// The head `oid` as a fetch reports it, if the store knows its changeset.
    fn known_head(&self, oid: GitOid) -> Result<Option<RemoteHead>, OpError> {
        let entry = self
            .ops
            .repo
            .external_id(SYSTEM_GIT, &oid.0)
            .map_err(error::op)?;
        Ok(entry.map(|entry| remote_head(oid, entry.changeset)))
    }

    /// The store's mirror: `git/` and its lock made, `mirror.git` not yet.
    fn mirror(&self) -> Result<Mirror, OpError> {
        Mirror::open(self.ops.store_path()).map_err(error::mirror_error)
    }

    /// The remote named `name`, its URL as stored, or `E_REMOTE_NOT_FOUND`.
    pub(crate) fn remote(&self, name: &str) -> Result<RemoteInfo, OpError> {
        let found = self.find(name)?;
        found
            .map(|entry| entry.info(None))
            .ok_or_else(|| error::remote_not_found(name))
    }

    /// The entry of the remote named `name`, if the store records one.
    fn find(&self, name: &str) -> Result<Option<Entry>, OpError> {
        let file = self.read_remotes()?;
        Ok(file.remotes.into_iter().find(|entry| entry.name == name))
    }

    /// `remotes.toml`: empty when there is none; `E_STORE_CORRUPT` when it is not one this build
    /// reads.
    fn read_remotes(&self) -> Result<RemotesFile, OpError> {
        let fs = self.ops.repo.store_fs();
        let Some(bytes) = fs.read(fs.root().join(REMOTES_TOML)).map_err(io)? else {
            return Ok(RemotesFile {
                version: VERSION,
                remotes: Vec::new(),
            });
        };

        let text = String::from_utf8(bytes).map_err(|_| corrupt("is not UTF-8"))?;
        parse_remotes(&text)
    }

    /// Writes `file` whole, durably, through the store's filesystem seam.
    fn write_remotes(&self, file: &RemotesFile) -> Result<(), OpError> {
        let body = toml::to_string(file).map_err(|e| {
            error::error(
                ErrorCode::Internal,
                format!("{REMOTES_TOML} cannot be written: {e}"),
            )
        })?;
        let text = format!("{HEADER}{body}");
        let fs = self.ops.repo.store_fs();
        fs.atomic_replace(fs.root().join(REMOTES_TOML), text.as_bytes())
            .map_err(io)
    }
}

/// `text` as `remotes.toml`: its version first, then the remotes, each name once. A key this
/// build does not know is ignored, and no value of a forge key is checked here: a mistaken one
/// must not stop a fetch, a push or `remote list` for every remote (`forge_remote` checks it
/// where it is used).
fn parse_remotes(text: &str) -> Result<RemotesFile, OpError> {
    // 1. The version, before the shape this version gives it.
    let versioned: Versioned = toml::from_str(text).map_err(|e| corrupt(e.message()))?;
    if versioned.version != i64::from(VERSION) {
        let found = versioned.version;
        return Err(corrupt(&format!("has version {found}, not {VERSION}")));
    }

    // 2. The remotes, each name once.
    let file: RemotesFile = toml::from_str(text).map_err(|e| corrupt(e.message()))?;
    let mut names = BTreeSet::new();
    for entry in &file.remotes {
        if !names.insert(entry.name.as_str()) {
            return Err(corrupt(&format!("records {:?} twice", entry.name)));
        }
    }
    Ok(file)
}

/// Which wire a remote's URL is reached by.
enum Wire {
    /// Native sync (`so://`).
    Native,
    /// git's, at the URL as parsed.
    Git(RemoteUrl),
}

/// Refuses a remote URL neither wire takes; else the wire that takes it.
fn check_url(url: &str) -> Result<Wire, OpError> {
    if native::url::is_native(url) {
        native::url::NativeUrl::parse(url)?;
        return Ok(Wire::Native);
    }
    RemoteUrl::parse(url)
        .map(Wire::Git)
        .map_err(error::url_refused)
}

/// `mirror` made or rebuilt under `lock`, its stale git lock files removed; with the warnings
/// each step gives.
fn ready(mirror: Mirror, lock: &MirrorLock) -> Result<(Mirror, Vec<String>), OpError> {
    let mut warnings = Vec::new();

    // 1. Made, kept, or set aside and made again.
    let rebuilt = mirror.ensure(lock).map_err(error::mirror_error)?;
    if let Rebuilt::SetAside { name } = rebuilt {
        warnings.push(format!("mirror_set_aside: git/{name}"));
    }

    // 2. A dead process's git lock files.
    let removed = mirror.sweep_git_locks(lock).map_err(error::mirror_error)?;
    let removed = removed
        .into_iter()
        .map(|file| format!("stale_git_lock_removed: {file}"));
    warnings.extend(removed);
    Ok((mirror, warnings))
}

/// The remote's default branch (its `HEAD`), or [`FALLBACK_BRANCH`] with the warning
/// [`BRANCH_UNKNOWN`] when it names none.
fn default_branch(
    url: &RemoteUrl,
    cred: &Credential,
    name: &str,
) -> Result<(String, Option<String>), OpError> {
    let failed = |e| {
        let refused = error::transport_error(e, name, Phase::LsRemote);
        if refused.code != ErrorCode::RemoteUnreachable.as_str() {
            return refused;
        }
        refused.with_hint("--branch <branch> records the remote without asking it")
    };
    let git = GitCli::find().map_err(failed)?;
    let head = git.ls_remote_head(url, cred).map_err(failed)?;
    let found = match head {
        Some(branch) => (branch, None),
        None => (FALLBACK_BRANCH.to_owned(), Some(BRANCH_UNKNOWN.to_owned())),
    };
    Ok(found)
}

/// What the clone's directory `at` holds.
fn place(at: &Path) -> Result<Place, OpError> {
    let entries = match std::fs::read_dir(at) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Place::Free),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => return Ok(Place::Taken),
        Err(e) => {
            return Err(error::error(
                ErrorCode::Io,
                format!("{at} cannot be read: {e}", at = at.display()),
            ));
        }
    };
    let taken = entries.count() > 0;
    Ok(if taken { Place::Taken } else { Place::Free })
}

/// A store made at `at` named `name`; a name the store refuses gets the hint `--name`.
fn made_store(at: &Path, name: &str) -> Result<LocalOps, OpError> {
    let with_name = "give the repository's name with --name <name>";
    if name.is_empty() {
        return Err(
            error::error(ErrorCode::InvalidArg, "the URL names no repository")
                .with_details(error::details([("reason", "name".into())]))
                .with_hint(with_name),
        );
    }
    let made = LocalOps::init(at, name).map_err(|e| {
        if e.code == ErrorCode::InvalidArg.as_str() {
            e.with_hint(with_name)
        } else {
            e
        }
    })?;
    Ok(made.0)
}

/// The store at `at`, which a clone of `add` resumes into: one that records `add`'s remote at
/// the same URL, or that records no remote and no ref. Anything else is `E_EXISTS`.
fn resumable(at: &Path, add: &RemoteAddReq) -> Result<LocalOps, OpError> {
    let not_empty = || not_empty(at);
    let ops = LocalOps::open(at).map_err(|_| not_empty())?;

    // Its remotes and refs, read as any command reads them.
    let resolved = Resolved::default();
    let recording = ops.recording(&resolved);
    let remotes = recording.read_remotes()?.remotes;
    let own = remotes
        .iter()
        .any(|entry| entry.name == add.name && entry.url == add.url);
    let blank = remotes.is_empty() && ops.repo.list_refs().map_err(error::op)?.is_empty();
    if own || blank {
        return Ok(ops);
    }
    Err(not_empty())
}

/// `E_EXISTS`: the clone's directory `at` holds something a clone does not resume into.
fn not_empty(at: &Path) -> OpError {
    error::error(
        ErrorCode::ExistsAlready,
        format!(
            "{at} is not empty, and holds no clone of this remote to resume",
            at = at.display()
        ),
    )
    .with_hint(error::hint(format!(
        "swarmops clone <url> --into <an empty or new directory>, or swarmops --repo {} info",
        error::shell_word(utf8_path::text(at))
    )))
}

/// `e`, from a clone that made its store at `at` first: it says the store is there
/// (`details.created: true`), and that the same clone run again resumes.
fn created(at: &Path, mut e: OpError) -> OpError {
    e.details.insert("created".to_owned(), true.into());
    let again = format!(
        "the store at {} is made: run the same clone again to resume it",
        error::shell_word(utf8_path::text(at))
    );
    e.hint = Some(e.hint.take().unwrap_or(again));
    e
}

/// `url` with the credential an earlier version stored in it (a password, or a token as an
/// HTTP(S) user) replaced by [`CREDENTIAL_MARK`]: `http://tok0a1…@host/r` gives
/// `http://***@host/r`. Any other URL as it is.
fn masked(url: &str) -> String {
    // 1. Only a URL refused for its credential holds one.
    if !matches!(RemoteUrl::parse(url), Err(UrlRefused::CredentialInUrl)) {
        return url.to_owned();
    }

    // 2. The user part of `<scheme>://<user>@<host>…` masked; any other form whole.
    let Some((scheme, rest)) = url.split_once("://") else {
        return CREDENTIAL_MARK.to_owned();
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let Some(at) = authority.rfind('@') else {
        return CREDENTIAL_MARK.to_owned();
    };
    format!("{scheme}://{CREDENTIAL_MARK}{}", &rest[at..])
}

/// The repository's name in `url`: its last path component, without `.git`.
fn repo_name(url: &str) -> String {
    let path = url.trim_end_matches('/');
    let last = path.rsplit(['/', ':']).next().unwrap_or_default();
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

/// Refuses a remote name the rules do not take (`E_INVALID_ARG` `reason: "name"`):
/// `[a-z0-9][a-z0-9._-]{0,62}`, not ending in `.`, not `status`, and portable.
fn check_name(name: &str) -> Result<(), OpError> {
    // The grammar is the store's for the remote segment of `remote/<remote>/<path>`.
    let grammar = swarmops_store::check_remote_segment(name).is_ok();
    let portable = swarmops_core::portable::check_component(name).is_ok();
    if grammar && portable && name != SUBCOMMAND {
        return Ok(());
    }
    let refused = error::error(
        ErrorCode::InvalidArg,
        format!(
            "{name:?} is no remote name: [a-z0-9][a-z0-9._-]{{0,62}}, not ending in ., not status"
        ),
    );
    Err(refused
        .with_details(error::details([
            ("reason", "name".into()),
            ("name", name.into()),
        ]))
        .with_hint("name the remote origin, upstream or another lower-case word"))
}

/// Refuses a branch name git would not take, or that could be read as an option
/// (`E_INVALID_ARG` `reason: "branch"`).
fn check_branch(branch: &str) -> Result<(), OpError> {
    let bad_char = |c: char| c.is_control() || " ~^:?*[\\".contains(c);
    let bad = branch.is_empty()
        || branch.len() > MAX_LEN
        || branch.starts_with(['-', '.', '/'])
        || branch.ends_with(['/', '.'])
        || branch.ends_with(LOCK_SUFFIX)
        || branch.contains("..")
        || branch.contains("//")
        || branch.contains("@{")
        || branch.contains("/.")
        || branch.chars().any(bad_char);
    if !bad {
        return Ok(());
    }
    let refused = error::error(
        ErrorCode::InvalidArg,
        format!("{branch:?} is no branch name git takes"),
    );
    Err(refused
        .with_details(error::details([("reason", "branch".into())]))
        .with_hint("give the remote branch by its short name, such as main"))
}

/// Refuses a token variable's name that is no environment variable's
/// (`E_INVALID_ARG` `reason: "token_env"`).
fn check_token_env(var: Option<&str>) -> Result<(), OpError> {
    let Some(var) = var else {
        return Ok(());
    };
    let first = var.bytes().next();
    let starts = first.is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    let rest = var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if starts && rest && var.len() <= MAX_LEN {
        return Ok(());
    }
    let refused = error::error(
        ErrorCode::InvalidArg,
        "--token-env names an environment variable, such as GH_TOKEN, never the token",
    );
    Err(refused.with_details(error::details([("reason", "token_env".into())])))
}

/// A remote's token source as `remotes.toml` holds it: its `token_env` and its `token_file`.
type TokenSource = (Option<String>, Option<String>);

/// The change of a token's source that a `remote set` names: `None` for none, else the new
/// `token_env` and `token_file`, of which one at most is set. `E_INVALID_ARG` `token_source` for
/// two of the three, and a name's or a path's own refusal.
fn token_change(
    token_env: Option<String>,
    token_file: Option<String>,
    no_token: bool,
) -> Result<Option<TokenSource>, OpError> {
    let named = [token_env.is_some(), token_file.is_some(), no_token];
    match named.into_iter().filter(|named| *named).count() {
        0 => return Ok(None),
        1 => {}
        _ => return Err(token_source()),
    }
    check_token_env(token_env.as_deref())?;
    if let Some(path) = &token_file {
        auth::check_token_file_path(path)?;
    }
    Ok(Some((token_env, token_file)))
}

/// `E_INVALID_ARG` `token_source`: a remote names one source of its token at most.
fn token_source() -> OpError {
    forge::refused(
        "token_source",
        "token_file",
        "a remote names one source of its token: a variable, a file, or neither",
    )
    .with_hint("give one of --token-env and --token-file, or --no-token")
}

/// `E_INVALID_ARG` `token_file_without_forge`: a token file on the remote `name`, which would
/// name no forge, and only a forge's API reads one.
fn token_file_without_forge(name: &str) -> OpError {
    let mut refused = forge::refused(
        "token_file_without_forge",
        "token_file",
        "a token file serves a forge's API alone, and the remote would name no forge",
    );
    refused.details.insert("remote".to_owned(), name.into());
    refused.with_hint("name the forge with --forge and --api, or the token with --token-env")
}

/// `E_INVALID_ARG` `nothing_to_set`: a `remote set` of `name` that names no change.
fn nothing_to_set(name: &str) -> OpError {
    error::error(
        ErrorCode::InvalidArg,
        "remote set names no change: give --forge and --api, --no-forge, or a token's source",
    )
    .with_details(error::details([
        ("reason", "nothing_to_set".into()),
        ("remote", name.into()),
    ]))
    .with_hint(error::hint(format!(
        "swarmops remote set {} --forge <github|forgejo|gitea> --api <address>, or --no-forge",
        error::shell_word(name)
    )))
}

/// `E_EXISTS`: the store records a remote named `name` already.
fn remote_exists(name: &str) -> OpError {
    error::error(
        ErrorCode::ExistsAlready,
        format!("the store records a remote {name:?} already"),
    )
    .with_details(error::details([("remote", name.into())]))
    .with_hint(error::hint(format!(
        "swarmops remote remove {} first, or give another name",
        error::shell_word(name)
    )))
}

/// `E_STORE_CORRUPT` for `remotes.toml`, which `what`.
fn corrupt(what: &str) -> OpError {
    error::error(ErrorCode::StoreCorrupt, format!("{REMOTES_TOML} {what}"))
        .with_details(error::details([("store_file", REMOTES_TOML.into())]))
        .with_hint("fix or remove remotes.toml, then swarmops remote add the remotes again")
}

/// The operations-spec error for a filesystem failure on `remotes.toml`.
fn io(e: IoFailure) -> OpError {
    error::op(RepoError::from(StoreError::from(e)))
}

/// The two refspecs of a fetch of `remote`: its branches and its tags, each into its own
/// place under the mirror's incoming refs, which the closure check reads before any tracking
/// ref moves.
fn refspecs(remote: &str) -> [RefSpec; 2] {
    [
        RefSpec::new(
            "refs/heads/*".to_owned(),
            format!("refs/incoming/{remote}/heads/*"),
        ),
        RefSpec::new(
            "refs/tags/*".to_owned(),
            format!("refs/incoming/{remote}/tags/*"),
        ),
    ]
}

/// `refs/incoming/<remote>/heads/<branch>`, what git fetch wrote of the branch, checked by the
/// closure check and read by the import before the tracking ref moves.
fn incoming_ref(remote: &str, branch: &str) -> String {
    format!("refs/incoming/{remote}/{}", incoming_name(branch))
}

/// `heads/<branch>`, the branch's name under `refs/incoming/<remote>/`.
fn incoming_name(branch: &str) -> String {
    format!("heads/{branch}")
}

/// `refs/remotes/<remote>/<branch>`, what the last fetch saw of the branch.
fn tracking_ref(remote: &str, branch: &str) -> String {
    format!("refs/remotes/{remote}/{branch}")
}

/// A head as a fetch reports it: the commit and its changeset.
fn remote_head(oid: GitOid, changeset: ChangesetId) -> RemoteHead {
    RemoteHead::new(oid.to_string(), changeset.to_string())
}

/// Each branch that moved, appeared or went between `before` and `after`, by name, at most
/// [`MAX_FETCH_BRANCHES`]; and whether more did.
fn moved_branches(
    before: &BTreeMap<String, GitOid>,
    after: &BTreeMap<String, GitOid>,
) -> (Vec<BranchUpdate>, bool) {
    let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
    names.sort();
    names.dedup();

    // One update a branch whose value differs.
    let updates = names.into_iter().filter_map(|branch| {
        let old = before.get(branch);
        let new = after.get(branch);
        (old != new).then(|| {
            let mut update = BranchUpdate::new(branch.clone());
            update.old = old.map(GitOid::to_string);
            update.new = new.map(GitOid::to_string);
            update
        })
    });
    let mut moved: Vec<BranchUpdate> = updates.collect();
    let truncated = moved.len() > MAX_FETCH_BRANCHES;
    moved.truncate(MAX_FETCH_BRANCHES);
    (moved, truncated)
}

/// How many entries of `after` are new or name another object than in `before`.
fn changed(before: &BTreeMap<String, GitOid>, after: &BTreeMap<String, GitOid>) -> u64 {
    let count = after
        .iter()
        .filter(|(name, oid)| before.get(*name) != Some(*oid))
        .count();
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// The import's set of the wire's `classes`, by name.
fn lossy_set(classes: &[LossyClass]) -> LossySet {
    let by_name = |class: &LossyClass| {
        swarmops_git::LossyClass::ALL
            .into_iter()
            .find(|import| import.as_str() == class.as_str())
    };
    classes.iter().filter_map(by_name).collect()
}

#[cfg(test)]
mod tests {
    use super::{check_branch, check_name, masked, parse_remotes, repo_name};

    /// A file holding every key of an entry, the new ones among them.
    const WITH_FORGE: &str = "version = 1\n\n[[remote]]\nname = \"origin\"\n\
         url = \"git@forge.example:acme/acme.git\"\nbranch = \"main\"\n\
         forge = \"forgejo\"\napi = \"https://forge.example/api\"\n\
         token_env = \"FORGE_TOKEN\"\nlossy = [\"paths\"]\n";

    /// The keys of `text`, one per line that has an `=`, in the order written.
    fn keys(text: &str) -> Vec<&str> {
        let lines = text.lines().filter_map(|line| line.split_once(" = "));
        lines.map(|(key, _)| key).collect()
    }

    /// An entry's forge and API base are read, and written back after `branch` and before
    /// `token_env`, in the order the file's format gives.
    #[test]
    fn forge_and_api_round_trip() {
        let file = parse_remotes(WITH_FORGE).expect("the file reads");
        let entry = &file.remotes[0];
        assert_eq!(entry.forge.as_deref(), Some("forgejo"));
        assert_eq!(entry.api.as_deref(), Some("https://forge.example/api"));
        let info = entry.info(None);
        assert_eq!(info.forge.as_deref(), Some("forgejo"));
        assert_eq!(info.api.as_deref(), Some("https://forge.example/api"));

        let written = toml::to_string(&file).expect("the file writes");
        assert_eq!(
            keys(&written),
            [
                "version",
                "name",
                "url",
                "branch",
                "forge",
                "api",
                "token_env",
                "lossy"
            ]
        );
        let again = parse_remotes(&written).expect("the written file reads");
        assert_eq!(again.remotes[0].forge, entry.forge);
        assert_eq!(again.remotes[0].api, entry.api);
        assert_eq!(super::Entry::of(&info).forge, entry.forge);
        assert_eq!(super::Entry::of(&info).api, entry.api);
    }

    /// The keys of an entry this build does not know are written back by a rewrite, after the
    /// ones it knows, with their values as read; the known keys keep their order, and the token
    /// file's path is read and written after `token_env`.
    #[test]
    fn unknown_keys_survive_a_rewrite() {
        let text = WITH_FORGE.replace(
            "token_env = \"FORGE_TOKEN\"\n",
            "token_file = \"/run/secrets/forge\"\nlater = \"kept\"\n\
             counts = [1, 2]\nnested = { deep = true }\n",
        );
        let file = parse_remotes(&text).expect("the file reads");
        let entry = &file.remotes[0];
        assert_eq!(entry.token_file.as_deref(), Some("/run/secrets/forge"));
        assert_eq!(entry.info(None).token_file, entry.token_file);
        assert_eq!(
            super::Entry::of(&entry.info(None)).token_file,
            entry.token_file
        );

        let written = toml::to_string(&file).expect("the file writes");
        let keys = keys(&written);
        assert_eq!(
            keys[..7],
            [
                "version",
                "name",
                "url",
                "branch",
                "forge",
                "api",
                "token_file"
            ],
            "{written}"
        );
        assert!(
            keys.contains(&"later") && keys.contains(&"counts"),
            "{written}"
        );
        let again = parse_remotes(&written).expect("the written file reads");
        assert_eq!(again.remotes[0].unknown, entry.unknown);
        assert_eq!(again.remotes[0].unknown["later"].as_str(), Some("kept"));
        assert_eq!(
            again.remotes[0].unknown["nested"]["deep"].as_bool(),
            Some(true)
        );
        assert_eq!(again.remotes[0].lossy, entry.lossy);
        assert_eq!(again.remotes[0].token_file, entry.token_file);
    }

    /// A kind this build does not know is read, listed and written back as it is: a later
    /// build's kind is no corruption.
    #[test]
    fn a_kind_this_build_does_not_know_is_kept() {
        let text = WITH_FORGE.replace("forgejo", "other");
        let file = parse_remotes(&text).expect("the file reads");
        assert_eq!(file.remotes[0].forge.as_deref(), Some("other"));
        assert_eq!(file.remotes[0].info(None).forge.as_deref(), Some("other"));
        let written = toml::to_string(&file).expect("the file writes");
        assert!(written.contains("forge = \"other\""), "{written}");
    }

    /// A forge without its api, and an api without its forge, read: they are refused where they
    /// are used, not where the file is read.
    #[test]
    fn a_forge_without_its_api_still_reads() {
        let text = WITH_FORGE.replace("api = \"https://forge.example/api\"\n", "");
        let file = parse_remotes(&text).expect("no E_STORE_CORRUPT");
        assert_eq!(file.remotes[0].forge.as_deref(), Some("forgejo"));
        assert_eq!(file.remotes[0].api, None);

        let text = WITH_FORGE.replace("forge = \"forgejo\"\n", "");
        let file = parse_remotes(&text).expect("no E_STORE_CORRUPT");
        assert_eq!(file.remotes[0].forge, None);
        assert_eq!(
            file.remotes[0].api.as_deref(),
            Some("https://forge.example/api")
        );
    }

    /// A file without the new keys reads as before and is written without them. (A guard.)
    #[test]
    fn a_file_without_the_new_keys_reads_as_before() {
        let text = "version = 1\n\n[[remote]]\nname = \"origin\"\nurl = \"https://h/r.git\"\n\
                    branch = \"main\"\n";
        let file = parse_remotes(text).expect("the file reads");
        let entry = &file.remotes[0];
        assert_eq!((entry.forge.as_deref(), entry.api.as_deref()), (None, None));
        let written = toml::to_string(&file).expect("the file writes");
        assert_eq!(keys(&written), ["version", "name", "url", "branch"]);
        let shown = entry.info(None);
        assert_eq!((shown.forge, shown.api), (None, None));
    }

    /// The file as a build before the forge keys declared it: the same tables, no `forge` and no
    /// `api`, and no refusal of a key it does not know.
    #[derive(serde::Deserialize)]
    struct Older {
        version: u32,
        #[serde(default, rename = "remote")]
        remotes: Vec<OlderEntry>,
    }

    /// One `[[remote]]` table as that build declared it.
    #[derive(serde::Deserialize)]
    struct OlderEntry {
        name: String,
        url: String,
        branch: String,
        #[serde(default)]
        token_env: Option<String>,
    }

    /// A file that names a forge stays `version = 1`, and a build before the keys reads it and
    /// ignores them: it answers no `E_STORE_CORRUPT` for the version or for a key it does not
    /// know.
    #[test]
    fn a_build_before_the_keys_reads_a_file_that_holds_them() {
        let file = parse_remotes(WITH_FORGE).expect("the file reads");
        let written = toml::to_string(&file).expect("the file writes");
        assert!(written.starts_with("version = 1\n"), "{written}");

        let older: Older = toml::from_str(&written).expect("an older build reads the file");
        assert_eq!(older.version, 1);
        let entry = &older.remotes[0];
        assert_eq!(entry.name, "origin");
        assert_eq!(entry.url, "git@forge.example:acme/acme.git");
        assert_eq!(entry.branch, "main");
        assert_eq!(entry.token_env.as_deref(), Some("FORGE_TOKEN"));
    }

    /// The three refusals of reading are unchanged, and the new keys add none. (A guard.)
    #[test]
    fn reading_refuses_what_it_refused() {
        for text in [
            "version = 2\n",
            "not toml [",
            "version = 1\n[[remote]]\nname = \"a\"\nurl = \"u\"\nbranch = \"b\"\n\
             [[remote]]\nname = \"a\"\nurl = \"u\"\nbranch = \"b\"\n",
        ] {
            let refused = parse_remotes(text).expect_err(text);
            assert_eq!(refused.code, "E_STORE_CORRUPT", "{text}");
        }
    }

    /// A stored URL's credential is masked, its user part whole; a URL without one is as it is.
    #[test]
    fn credential_is_masked() {
        let token = "tok0a1b2c3d4e5f6a7b8c9d0e";
        let urls = [
            (
                format!("http://{token}@127.0.0.1:9/r.git"),
                "http://***@127.0.0.1:9/r.git",
            ),
            (
                format!("https://u:{token}@h.example/r"),
                "https://***@h.example/r",
            ),
            (
                format!("ssh://git:{token}@h.example/r"),
                "ssh://***@h.example/r",
            ),
            (
                "https://user@h.example/a@b".to_owned(),
                "https://***@h.example/a@b",
            ),
            ("git@h.example:r.git".to_owned(), "git@h.example:r.git"),
        ];
        for (url, shown) in urls {
            assert_eq!(masked(&url), shown, "{url}");
        }
    }

    /// The repository's name is the URL's last path component, without `.git`, in each of the
    /// URL forms a remote may have.
    #[test]
    fn repo_name_is_the_last_component() {
        let urls = [
            ("https://github.com/acme/widgets.git", "widgets"),
            ("https://github.com/acme/widgets/", "widgets"),
            ("ssh://git@github.com/acme/widgets", "widgets"),
            ("git@github.com:acme/widgets.git", "widgets"),
            ("git@github.com:widgets.git", "widgets"),
            ("https://github.com/", "github.com"),
        ];
        for (url, name) in urls {
            assert_eq!(repo_name(url), name, "{url}");
        }
    }

    /// The name rule takes the usual names and refuses the rest, `status` among them.
    #[test]
    fn remote_names() {
        for name in ["origin", "upstream", "a", "gh-1", "my_remote.2"] {
            assert!(check_name(name).is_ok(), "{name}");
        }
        let long = "a".repeat(64);
        for name in [
            "status",
            "",
            "Origin",
            "-a",
            "a.",
            "a/b",
            "con",
            long.as_str(),
        ] {
            assert!(check_name(name).is_err(), "{name:?}");
        }
    }

    /// `remote add` refuses every name the store refuses as the remote of a remote-tracking
    /// ref, and takes every one it takes but `status` and the unportable ones: one grammar.
    #[test]
    fn remote_segment_rule_is_shared() {
        let long = "a".repeat(63);
        let names = [
            "origin", "a", "0.x_y", "Origin", "-a", ".a", "a.", "a/b", "", "status", "con",
        ];
        for name in names.into_iter().chain([long.as_str()]) {
            let grammar = swarmops_store::check_remote_segment(name).is_ok();
            // Refused by `remote add` beyond the grammar: the subcommand, an unportable name.
            let beyond = matches!(name, "status" | "con");
            assert_eq!(check_name(name).is_ok(), grammar && !beyond, "{name:?}");
        }
        for name in ["status", "con"] {
            assert!(swarmops_store::check_remote_segment(name).is_ok(), "{name}");
        }
    }

    /// The branch rule refuses what git refuses and what could be an option.
    #[test]
    fn branch_names() {
        for branch in ["main", "release/1.0", "feat/x-y"] {
            assert!(check_branch(branch).is_ok(), "{branch}");
        }
        for branch in [
            "", "-f", "a..b", "a b", "x.lock", "a/", "a@{1}", ".a", "a/.b",
        ] {
            assert!(check_branch(branch).is_err(), "{branch:?}");
        }
    }
}
