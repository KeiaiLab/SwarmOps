//! `sync` and `sync status` (M13; operations spec §1's `sync` and `sync_status` rows): a
//! remote fetched, `main`'s unpublished changes landed onto its head on the client, `main`
//! moved there and pushed by compare-and-swap, again when the remote moved meanwhile; and,
//! offline, how `main` and the remote stand as the last fetch saw it.
//!
//! The engine (the base, the changes the remote holds, the relocation) is
//! [`swarmops_git::sync`]; this module takes the mirror's lock once, runs the fetch's and the
//! push's locked forms under it, and moves `main` with this request's own ref move, so the
//! journal, the op log and the envelope see it. Both are MCP tools, which take a remote by its
//! name only. A `so://` remote is synced natively ([`crate::native`]'s sync), under the same
//! lock; its `sync status` reads its tracking ref.
//!
//! ```text
//!   git/lock, once                       E_BUSY at once when held
//!   attempt 1..max_attempts:
//!     M = main                           read first; the compare-and-swap below guards it
//!     fetch (its locked form)            → C_R; skipped after a lost move of main
//!     no main          → main := C_R                           fast_forwarded
//!     P off C_R's first parents → E_REF_PROTECTED, nothing moved
//!     M = C_R          → nothing                               up_to_date
//!     nothing above B  → main: M → C_R                         fast_forwarded
//!     B = C_R          → H = M (the remote did not move)
//!     otherwise        → drop what the remote holds, land the rest onto C_R → H
//!                        main: M → H       (lost: again, without a fetch)
//!     mode local       → stop                                  landed_locally
//!     push main (its locked form)          (lease lost: again, with a fetch)
//!                                                              pushed
//!   done → refs/published/<remote>/<branch> := the remote commit main holds as first parent
//!   used up → E_CAS_RETRY_EXHAUSTED or E_REMOTE_DIVERGED remote_moved, with main_moved
//! ```
//!
//! The floor (the M16 design §3) is `P`, the changeset of the commit
//! `refs/published/<remote>/<branch>` names, when it is on `M`'s first-parent chain: `C_R` must
//! hold it on its own first-parent chain, so a remote forced below what a sync or push published
//! is refused, as is a fast-forward to a head that holds a published `M` only as a merge's second
//! parent. Without `P` (a first sync, a rebuilt mirror) the floor is the base `B`, which `C_R`
//! reaches by the plan's construction (the M15 level): a pull request merged by a merge commit
//! holds unpublished work only as its second parent and still fast-forwards.

use serde_json::Value;
use swarmops_api::{
    DropReason, DroppedChange, ErrorCode, HeadMove, Identity, LogReq, MAX_LAND_ATTEMPTS, OpError,
    PublishedChange, PushReq, RemoteHead, RemoteInfo, Rev, StoreOps as _, SyncMode, SyncReq,
    SyncResp, SyncStatus, SyncStatusKind, SyncStatusReq,
};
use swarmops_core::{ChangesetId, Signature};
use swarmops_git::mirror::{Mirror, MirrorLock};
use swarmops_git::sync::{self as engine, MAX_SYNC_WALK, SyncError};
use swarmops_git::{ExportOid, GitOid};
use swarmops_repo::{CasResult, RepoError};
use swarmops_store::SYSTEM_GIT;

use crate::check::gate::LandGate;
use crate::error;
use crate::local::{LocalOps, Recording, Resolved};
use crate::native;
use crate::phase::{self, Phase, Span};
use crate::push::mark_published;
use crate::signing::gate::Gate;

/// The store ref a sync lands onto the remote's head and publishes.
const MAIN: &str = "main";

/// The reason of a push whose lease failed: the remote moved since the fetch.
const REMOTE_MOVED: &str = "remote_moved";

/// The detail that says whether `main` names what the sync landed.
const MAIN_MOVED: &str = "main_moved";

impl LocalOps {
    /// `sync` as a request of its own ([`Recording::sync`]).
    pub fn sync(&self, who: &Identity, req: SyncReq) -> Result<SyncResp, OpError> {
        self.recording(&Resolved::default()).sync(who, req)
    }

    /// `sync status` as a request of its own ([`Recording::sync_status`]).
    pub fn sync_status(&self, req: SyncStatusReq) -> Result<SyncStatus, OpError> {
        self.recording(&Resolved::default()).sync_status(req)
    }
}

impl Recording<'_> {
    /// `sync`: fetch `req.remote`, land `main`'s unpublished changes onto its head, move `main`
    /// there by `who`, and push it (unless `req.mode` is `local`), under the mirror's lock,
    /// which it takes once. It needs an identity: it lands and moves `main`.
    pub fn sync(&self, who: &Identity, req: SyncReq) -> Result<SyncResp, OpError> {
        let SyncReq {
            remote,
            mode,
            max_attempts,
            ..
        } = req;

        // 1. The request's rules, the remote and the lander's signature, before the lock.
        attempts_in_range(max_attempts)?;
        let remote = self.sync_remote(&remote)?;
        // A sync, in either mode, can move `main`: onto one the store's rules mark it is refused
        // now, before the lock, the fetch, any relocation or the signing tool. The move asks
        // again (`move_main`), under the lock.
        LandGate::new(self.ops).closed(MAIN, "sync")?;
        let lander = self.ops.native_signature(who, None)?;

        // 2. The mirror's lock, once, held by every attempt.
        let mirror = Mirror::open(self.ops.store_path()).map_err(error::mirror_error)?;
        let lock = mirror.lock().map_err(error::mirror_error)?;
        if native::url::is_native(&remote.url) {
            return self.sync_native(who, &remote, mode, max_attempts, &lander);
        }
        let mut syncing = Syncing {
            rec: self,
            lock: &lock,
            mirror: &mirror,
            remote: &remote,
            who,
            lander,
            mode,
            main_old: None,
            remote_old: None,
            landed: None,
            warnings: Vec::new(),
        };
        let synced = syncing.run(max_attempts);

        // 3. The phase log's git totals (the test hooks only).
        phase::write_git();
        synced
    }

    /// `sync status`: how `main` and the remote's followed branch stand, from the store and the
    /// mirror alone: no network, no lock.
    pub fn sync_status(&self, req: SyncStatusReq) -> Result<SyncStatus, OpError> {
        let SyncStatusReq { remote, limit, .. } = req;
        let remote = self.sync_remote(&remote)?;

        // 1. What the last fetch saw, and what main names.
        let (seen, head) = self.seen_head(&remote)?;
        let main = self.main_now()?;

        // 2. The base, and how far each side is above it.
        let theirs = head.as_ref().map(|(_, changeset)| *changeset);
        let standing = match (main, theirs) {
            (Some(main), Some(theirs)) => self.standing(&remote, main, theirs)?,
            (Some(main), None) => {
                let (ahead, cut) = self.chain_len(main)?;
                Standing {
                    base: None,
                    ahead,
                    behind: 0,
                    truncated: cut,
                }
            }
            (None, Some(theirs)) => {
                let (behind, cut) = self.chain_len(theirs)?;
                Standing {
                    base: None,
                    ahead: 0,
                    behind,
                    truncated: cut,
                }
            }
            (None, None) => Standing::default(),
        };

        // 3. The unpublished changes, newest first, as `log` gives them.
        let listed = usize::try_from(standing.ahead)
            .unwrap_or(usize::MAX)
            .min(limit);
        let unpublished = match main {
            Some(main) if listed > 0 => {
                let mut req = LogReq::default();
                req.rev = Some(Rev::from(main.to_string()));
                req.limit = listed;
                let page = self.log(req)?;
                page.entries
            }
            _ => Vec::new(),
        };

        // 4. The response.
        let truncated =
            standing.truncated || u64::try_from(limit).is_ok_and(|n| standing.ahead > n);
        let mut out = SyncStatus::new(
            remote.name,
            remote.branch,
            seen,
            standing.ahead,
            standing.behind,
            unpublished,
            truncated,
        );
        out.remote_head = head.map(|(sha, changeset)| RemoteHead::new(sha, changeset.to_string()));
        out.base = standing.base.map(|base| base.to_string());
        Ok(out)
    }

    /// Whether a fetch saw the remote's followed branch, and its head as a git id and a
    /// changeset: the mirror's tracking ref of a git remote, the store's of a native one.
    fn seen_head(
        &self,
        remote: &RemoteInfo,
    ) -> Result<(bool, Option<(String, ChangesetId)>), OpError> {
        // 1. A native remote: its tracking ref, its git id the commit it exports to.
        if native::url::is_native(&remote.url) {
            let tracking = format!("remote/{}/{}", remote.name, remote.branch);
            let state = self.ops.repo.get_ref(&tracking).map_err(error::op)?;
            let Some(head) = state.map(|state| state.target) else {
                return Ok((false, None));
            };
            let exported = self.ops.repo.derived::<ExportOid>(head, &());
            let sha = exported.map_err(error::op)?.git_oid().to_string();
            return Ok((true, Some((sha, head))));
        }

        // 2. A git remote: the mirror's tracking ref, if the store imported it.
        let seen = self.seen(remote)?;
        let head = match seen {
            Some(oid) => self
                .known(oid)?
                .map(|changeset| (oid.to_string(), changeset)),
            None => None,
        };
        Ok((seen.is_some(), head))
    }

    /// The remote named `name`, its URL as stored (`remote list` masks a credential), or
    /// `E_REMOTE_NOT_FOUND`.
    fn sync_remote(&self, name: &str) -> Result<RemoteInfo, OpError> {
        self.remote(name)
    }

    /// What the mirror's tracking ref of `remote`'s followed branch names: none before the
    /// first fetch made the mirror, or saw the branch. Read without the lock.
    fn seen(&self, remote: &RemoteInfo) -> Result<Option<GitOid>, OpError> {
        let mirror = Mirror::open(self.ops.store_path()).map_err(error::mirror_error)?;
        if !mirror.git_dir().exists() {
            return Ok(None);
        }
        mirror
            .tracking(&remote.name, &remote.branch)
            .map_err(error::mirror_error)
    }

    /// The changeset the store imported the commit `oid` as, if it did.
    fn known(&self, oid: GitOid) -> Result<Option<ChangesetId>, OpError> {
        let entry = self
            .ops
            .repo
            .external_id(SYSTEM_GIT, &oid.0)
            .map_err(error::op)?;
        Ok(entry.map(|entry| entry.changeset))
    }

    /// What `main` names now, if it exists.
    fn main_now(&self) -> Result<Option<ChangesetId>, OpError> {
        let state = self.ops.repo.get_ref(MAIN).map_err(error::op)?;
        Ok(state.map(|state| state.target))
    }

    /// Where `main` (at `main`) and the remote's head (`theirs`) stand: the engine's plan, or,
    /// when they share nothing within its walk, each side's whole first-parent chain.
    fn standing(
        &self,
        remote: &RemoteInfo,
        main: ChangesetId,
        theirs: ChangesetId,
    ) -> Result<Standing, OpError> {
        match engine::plan(&self.ops.repo, main, theirs) {
            Ok(plan) => Ok(Standing {
                base: Some(plan.base),
                ahead: to_u64(plan.unpublished.len()),
                behind: plan.behind,
                truncated: plan.behind_truncated,
            }),
            Err(SyncError::NoCommonBase) => {
                let (ahead, ahead_cut) = self.chain_len(main)?;
                let (behind, behind_cut) = self.chain_len(theirs)?;
                Ok(Standing {
                    base: None,
                    ahead,
                    behind,
                    truncated: ahead_cut || behind_cut,
                })
            }
            Err(e) => Err(error::sync_error(e, &remote.name, &remote.branch)),
        }
    }

    /// The length of `start`'s first-parent chain, `start` included, counted up to
    /// [`MAX_SYNC_WALK`]; and whether it stopped there.
    fn chain_len(&self, start: ChangesetId) -> Result<(u64, bool), OpError> {
        let mut count = 0;
        let mut at = Some(start);
        while let Some(id) = at {
            if count >= MAX_SYNC_WALK {
                return Ok((to_u64(count), true));
            }
            count += 1;
            let meta = self.ops.repo.changeset_meta(id).map_err(error::op)?;
            let meta = meta.ok_or_else(|| error::op(RepoError::NotFound(id.to_string())))?;
            at = meta.parents.first().copied();
        }
        Ok((to_u64(count), false))
    }
}

/// Where `main` and the remote's head stand, as `sync status` counts it.
#[derive(Debug, Default)]
struct Standing {
    /// The newest changeset on `main`'s first-parent chain that the remote's head reaches.
    base: Option<ChangesetId>,
    /// `main`'s first parents above the base.
    ahead: u64,
    /// The remote head's first parents above the base.
    behind: u64,
    /// Whether a count stopped at [`MAX_SYNC_WALK`].
    truncated: bool,
}

/// One sync under the mirror's lock: what its attempts share.
struct Syncing<'s, 'r> {
    /// The request's operations.
    rec: &'s Recording<'r>,
    /// The mirror's lock, held for the whole sync.
    lock: &'s MirrorLock,
    /// The store's mirror.
    mirror: &'s Mirror,
    /// The remote.
    remote: &'s RemoteInfo,
    /// The caller, who moves `main`.
    who: &'s Identity,
    /// The committer of each landed change.
    lander: Signature,
    /// Whether the sync pushes.
    mode: SyncMode,
    /// `main` as the sync found it.
    main_old: Option<ChangesetId>,
    /// The remote's head as the sync's first fetch found it.
    remote_old: Option<GitOid>,
    /// What this sync last moved `main` to.
    landed: Option<ChangesetId>,
    /// What the sync has to say that did not stop it.
    warnings: Vec<String>,
}

/// What one attempt came to.
enum Step {
    /// The sync is done.
    Done(SyncResp),
    /// `main` moved under it: again, with the same fetch.
    MainMoved,
    /// The remote moved since the fetch: again, with a new fetch.
    RemoteMoved(OpError),
}

/// What a sync landed onto the remote's head: the head, each change with what it landed as, and
/// what the remote held.
struct Landed {
    /// What `main` moves to.
    head: ChangesetId,
    /// Each change, and the changeset it landed as (itself when the remote did not move).
    published: Vec<(ChangesetId, ChangesetId)>,
    /// The changes the remote held.
    dropped: Vec<DroppedChange>,
}

impl Syncing<'_, '_> {
    /// The attempts, up to `max_attempts`.
    fn run(&mut self, max_attempts: u32) -> Result<SyncResp, OpError> {
        let mut fetched = None;
        let mut lost = None;
        for attempt in 1..=max_attempts {
            // 1. main first: a move under the attempt fails its compare-and-swap.
            let main = self.rec.main_now()?;
            if attempt == 1 {
                self.main_old = main;
            }

            // 2. The remote's head, fetched again unless main's move was what was lost.
            let head = match fetched {
                Some(head) => head,
                None => self.fetch().map_err(|e| self.said(e))?,
            };
            fetched = Some(head);
            if attempt == 1 {
                self.remote_old = head.map(|(oid, _)| oid);
            }

            // 3. The attempt.
            let step = self
                .attempt(attempt, main, head)
                .map_err(|e| self.said(e))?;
            match step {
                Step::Done(resp) => return Ok(resp),
                Step::MainMoved => lost = None,
                Step::RemoteMoved(e) => {
                    fetched = None;
                    lost = Some(e);
                }
            }
        }
        Err(self.exhausted(max_attempts, lost)?)
    }

    /// The fetch's locked form; the followed branch's head and its changeset, if the remote has
    /// the branch.
    fn fetch(&mut self) -> Result<Option<(GitOid, ChangesetId)>, OpError> {
        let span = Span::start(Phase::SyncFetch);
        let fetched = self.rec.fetch_locked(self.lock, self.remote)?;
        self.warnings.extend(fetched.warnings.unwrap_or_default());
        span.end(usize::try_from(fetched.imported).unwrap_or(usize::MAX));

        // What the fetch left in the tracking ref, as the store knows it.
        let seen = self
            .mirror
            .tracking(&self.remote.name, &self.remote.branch)
            .map_err(error::mirror_error)?;
        let Some(oid) = seen else {
            return Ok(None);
        };
        let changeset = self.rec.known(oid)?.ok_or_else(|| {
            error::error(
                ErrorCode::Internal,
                format!("the fetch left {oid}, which the store did not import"),
            )
        })?;
        Ok(Some((oid, changeset)))
    }

    /// One attempt from `main` and the remote's `head`.
    fn attempt(
        &mut self,
        attempt: u32,
        main: Option<ChangesetId>,
        head: Option<(GitOid, ChangesetId)>,
    ) -> Result<Step, OpError> {
        // 1. A remote without the branch: main is pushed as it is, which creates it.
        let Some((sha, theirs)) = head else {
            return self.onto_nothing(attempt, main);
        };

        // 2. No main: main is the remote's head. One gate for the attempt: what it judges or
        //    seals is not judged again when main moves.
        let gate = Gate::new(self.rec.ops, self.who);
        let Some(main) = main else {
            if !self.move_main(&gate, None, theirs)? {
                return Ok(Step::MainMoved);
            }
            let done = self.finish(SyncStatusKind::FastForwarded, attempt, sha, theirs);
            return Ok(Step::Done(done));
        };

        // 3. Nothing unpublished: up to date, or a fast-forward to the remote's head.
        let span = Span::start(Phase::SyncPlan);
        let plan = engine::plan(&self.rec.ops.repo, main, theirs).map_err(|e| self.engine(e))?;
        span.end(plan.unpublished.len());
        self.above_floor(main, theirs)?;
        if plan.unpublished.is_empty() {
            if main == theirs {
                let done = self.finish(SyncStatusKind::UpToDate, attempt, sha, main);
                return Ok(Step::Done(done));
            }
            if !self.move_main(&gate, Some(main), theirs)? {
                return Ok(Step::MainMoved);
            }
            let done = self.finish(SyncStatusKind::FastForwarded, attempt, sha, theirs);
            return Ok(Step::Done(done));
        }

        // 4. What lands onto the remote's head, and main moved there. Onto a marked main, what
        //    the remote did not move under is kept unless it is not signed: that is made again.
        let landed = if plan.base == theirs {
            self.kept(&gate, &plan, main)?
        } else {
            self.land(&gate, &plan, (main, theirs))?
        };
        if landed.head != main && !self.move_main(&gate, Some(main), landed.head)? {
            return Ok(Step::MainMoved);
        }
        // The entries of what this attempt signed and main now names.
        let made: Vec<ChangesetId> = landed.published.iter().map(|&(_, made)| made).collect();
        self.warnings.extend(gate.landed_all(&made));

        // 5. Everything held already, or no push asked for: done without git.
        let span = Span::start(Phase::SyncPublish);
        let published = self.published(&landed.published)?;
        span.end(published.len());
        if landed.head == theirs || self.mode == SyncMode::Local {
            let kind = if landed.head == theirs {
                SyncStatusKind::FastForwarded
            } else {
                SyncStatusKind::LandedLocally
            };
            let mut done = self.finish(kind, attempt, sha, landed.head);
            done.published = published;
            done.dropped = landed.dropped;
            return Ok(Step::Done(done));
        }

        // 6. The push, against what this attempt fetched.
        let new = match self.push() {
            Ok(new) => new,
            Err(e) if remote_moved(&e) => return Ok(Step::RemoteMoved(e)),
            Err(e) => return Err(e),
        };
        let mut done = self.finish(SyncStatusKind::Pushed, attempt, new, landed.head);
        done.published = published;
        done.dropped = landed.dropped;
        Ok(Step::Done(done))
    }

    /// An attempt onto a remote that has no followed branch: `main` is pushed, which creates the
    /// branch; there is nothing to land onto, so no push is nothing to do.
    fn onto_nothing(&mut self, attempt: u32, main: Option<ChangesetId>) -> Result<Step, OpError> {
        let branch = &self.remote.branch;
        let remote = error::shell_word(&self.remote.name);
        let Some(main) = main else {
            return Err(error::error(
                ErrorCode::RevNotFound,
                format!("neither main nor {branch} on the remote exists: nothing to sync"),
            )
            .with_details(error::details([("rev", MAIN.into())])));
        };
        if self.mode == SyncMode::Local {
            return Err(error::error(
                ErrorCode::RevNotFound,
                format!("the remote has no branch {branch} to land main onto"),
            )
            .with_details(error::details([("rev", branch.as_str().into())]))
            .with_hint(error::hint(format!(
                "swarmops push {remote} main creates it"
            ))));
        }

        // The push creates the branch.
        let new = match self.push() {
            Ok(new) => new,
            Err(e) if remote_moved(&e) => return Ok(Step::RemoteMoved(e)),
            Err(e) => return Err(e),
        };
        let done = self.finish(SyncStatusKind::Pushed, attempt, new, main);
        Ok(Step::Done(done))
    }

    /// Refuses a sync whose remote head `theirs` does not hold `P` on its first-parent history
    /// when `P` is on `main`'s first-parent chain (the M16 design §3). Without such a `P` the
    /// floor is the plan's base, which `theirs` reaches already.
    fn above_floor(&self, main: ChangesetId, theirs: ChangesetId) -> Result<(), OpError> {
        // 1. P: what main was last matched to, if the store knows it.
        let remote = &self.remote.name;
        let marked = (self.mirror)
            .published(remote, &self.remote.branch)
            .map_err(error::mirror_error)?;
        let Some(published) = (match marked {
            Some(oid) => self.rec.known(oid)?,
            None => None,
        }) else {
            return Ok(());
        };

        // 2. P counts only on main's first-parent chain, and the remote's head holds it there.
        let read = self.rec.ops.repo.snapshot().map_err(error::op)?;
        let on_chain = |below, above| read.is_ancestor(below, above).map_err(error::op);
        if !on_chain(published, main)? || on_chain(published, theirs)? {
            return Ok(());
        }
        Err(error::below_floor(remote, published, theirs))
    }

    /// What `main`, at `main`, keeps of `plan` when the remote did not move (its head is the
    /// plan's base): each unpublished change as it is. Onto a `main` the signing file marks, the
    /// first that is not signed (`good`, or sealed by this request) and every one above it are
    /// relocated onto the one before it and signed by the caller; the old ones stay
    /// unreferenced.
    fn kept(
        &self,
        gate: &Gate<'_>,
        plan: &engine::SyncPlan,
        main: ChangesetId,
    ) -> Result<Landed, OpError> {
        let mut published: Vec<(ChangesetId, ChangesetId)> =
            plan.unpublished.iter().map(|&id| (id, id)).collect();
        let as_is = |published| Landed {
            head: main,
            published,
            dropped: Vec::new(),
        };
        if gate.rule(MAIN)?.is_none() {
            return Ok(as_is(published));
        }
        let Some(first) = gate.first_not_good(&plan.unpublished)? else {
            return Ok(as_is(published));
        };

        // The first not signed, and all above it, made again on the one before it.
        let onto = match first {
            0 => plan.base,
            n => plan.unpublished[n - 1],
        };
        let span = Span::start(Phase::SyncRelocate);
        let relocated = (gate.relocate(main, &plan.unpublished[first..], onto, &self.lander))
            .map_err(|e| self.engine(e))?;
        span.end(relocated.landed.len());
        published.truncate(first);
        published.extend(relocated.landed);
        let dropped = (relocated.no_ops.iter())
            .map(|&id| held(id, DropReason::NoOp))
            .collect();
        Ok(Landed {
            head: relocated.head,
            published,
            dropped,
        })
    }

    /// Drops the changes of `plan` the remote at `theirs` holds, and lands the rest onto it;
    /// `main` is what `main` names now.
    fn land(
        &self,
        gate: &Gate<'_>,
        plan: &engine::SyncPlan,
        (main, theirs): (ChangesetId, ChangesetId),
    ) -> Result<Landed, OpError> {
        let repo = &self.rec.ops.repo;

        // 1. What the remote holds.
        let span = Span::start(Phase::SyncRecognise);
        let recognised = engine::recognise(repo, plan, theirs).map_err(|e| self.engine(e))?;
        span.end(recognised.dropped.len());
        let mut dropped: Vec<DroppedChange> = (recognised.dropped.iter())
            .map(|&(id, by)| Ok(held(id, drop_reason(by)?)))
            .collect::<Result<_, OpError>>()?;

        // 2. The rest, landed in order; a change that merges as none is dropped too.
        let span = Span::start(Phase::SyncRelocate);
        let relocated = (gate.relocate(main, &recognised.to_land, theirs, &self.lander))
            .map_err(|e| self.engine(e))?;
        span.end(relocated.landed.len());
        dropped.extend((relocated.no_ops.iter()).map(|&id| held(id, DropReason::NoOp)));
        Ok(Landed {
            head: relocated.head,
            published: relocated.landed,
            dropped,
        })
    }

    /// Moves `main` from `old` (none: makes it) to `new` by compare-and-swap, as the caller,
    /// recorded in the journal and the op log as `ref set` records it; false when `main` named
    /// something else. `gate` is the attempt's, which judged the head a relocation landed onto
    /// and sealed what it made: neither is judged again.
    fn move_main(
        &mut self,
        gate: &Gate<'_>,
        old: Option<ChangesetId>,
        new: ChangesetId,
    ) -> Result<bool, OpError> {
        // A move of a main the store's rules mark is refused: only a land is judged on recorded
        // results. A move of a main the signing file marks, judged before the move, under
        // git/lock only.
        LandGate::new(self.rec.ops).closed(MAIN, "sync")?;
        gate.admit(MAIN, old, new)?;
        let span = Span::start(Phase::SyncMove);
        let outcome = self
            .rec
            .ops
            .repo
            .cas_ref(MAIN, old, Some(new), self.who.agent())
            .map_err(error::op)?;
        span.end(1);
        self.rec.resolved.record_recovered(outcome.recovered);
        self.warnings.extend(outcome.warnings);

        // Applied, or main names `new` already: a replay.
        let moved = match outcome.result {
            CasResult::Applied { .. } => true,
            CasResult::Mismatch { actual } => actual == Some(new),
            _ => return Err(error::unknown_variant("CasResult")),
        };
        if moved {
            self.landed = Some(new);
            self.rec.resolved.record(MAIN, new);
        }
        Ok(moved)
    }

    /// The push's locked form: `main` to the followed branch; the commit the branch names now.
    fn push(&mut self) -> Result<GitOid, OpError> {
        let mut req = PushReq::new(self.remote.name.clone());
        MAIN.clone_into(&mut req.source_ref);
        let pushed = self.rec.push_locked(self.lock, self.remote, req)?;
        self.warnings.extend(pushed.warnings.unwrap_or_default());
        pushed
            .new
            .parse()
            .map_err(|_| error::error(ErrorCode::Internal, "the push gave no commit id"))
    }

    /// Each change of `landed` with what it landed as and the commit that exports to.
    fn published(
        &self,
        landed: &[(ChangesetId, ChangesetId)],
    ) -> Result<Vec<PublishedChange>, OpError> {
        let repo = &self.rec.ops.repo;
        let mut published = Vec::with_capacity(landed.len());
        for &(change, landed_as) in landed {
            let exported = repo
                .derived::<ExportOid>(landed_as, &())
                .map_err(error::op)?;
            published.push(PublishedChange::new(
                change.to_string(),
                landed_as.to_string(),
                exported.git_oid().to_string(),
            ));
        }
        Ok(published)
    }

    /// [`Syncing::response`], after `refs/published/<remote>/<branch>` is set to `remote_new`,
    /// the remote commit `main` now holds as its first parent: the next sync's floor. A failed
    /// write is a warning: the floor falls back to the base, as before the first sync.
    fn finish(
        &mut self,
        kind: SyncStatusKind,
        attempt: u32,
        remote_new: GitOid,
        main_new: ChangesetId,
    ) -> SyncResp {
        let (remote, branch) = (&self.remote.name, &self.remote.branch);
        if let Err(e) = mark_published(self.mirror, remote, branch, remote_new) {
            let failed = error::mirror_error(e);
            (self.warnings).push(format!("published_ref_failed: {}", failed.message));
        }
        self.response(kind, attempt, remote_new, main_new)
    }

    /// The response of a sync that ended as `kind` in `attempt`, the remote at `remote_new` and
    /// `main` at `main_new`; nothing published or dropped yet.
    fn response(
        &mut self,
        kind: SyncStatusKind,
        attempt: u32,
        remote_new: GitOid,
        main_new: ChangesetId,
    ) -> SyncResp {
        let warnings = std::mem::take(&mut self.warnings);
        let mut main = HeadMove::new(main_new.to_string());
        main.old = self.main_old.map(|id| id.to_string());
        let mut remote_head = HeadMove::new(remote_new.to_string());
        remote_head.old = self.remote_old.map(|oid| oid.to_string());
        let mut out = SyncResp::new(
            self.remote.name.clone(),
            self.remote.branch.clone(),
            kind,
            attempt,
            Vec::new(),
            Vec::new(),
            main,
            remote_head,
        );
        out.warnings = (!warnings.is_empty()).then_some(warnings);
        out
    }

    /// The engine's failure `e` as the sync's error.
    fn engine(&self, e: SyncError) -> OpError {
        error::sync_error(e, &self.remote.name, &self.remote.branch)
    }

    /// `e`, an error after this sync moved `main`, saying so; a refusal of the push hints at a
    /// branch of one's own, merged or landed on the remote.
    fn said(&self, mut e: OpError) -> OpError {
        if self.landed.is_none() {
            return e;
        }
        e.details.insert(MAIN_MOVED.to_owned(), Value::Bool(true));
        if e.code == ErrorCode::RemoteRejected.as_str() {
            e.hint = Some(policy_hint(&self.remote.name));
        }
        e
    }

    /// The error of a sync whose `attempts` were used up: the remote's last move (`lost`), or
    /// `main`'s; each says whether `main` names what the sync landed.
    fn exhausted(&self, attempts: u32, lost: Option<OpError>) -> Result<OpError, OpError> {
        let moved = self.landed.is_some() && self.rec.main_now()? == self.landed;
        let mut e = match lost {
            Some(e) => e,
            None => error::error(
                ErrorCode::CasRetryExhausted,
                format!("main moved under the sync in each of its {attempts} attempts"),
            )
            .with_details(error::details([
                ("remote", self.remote.name.as_str().into()),
                ("branch", self.remote.branch.as_str().into()),
                ("attempts", attempts.into()),
            ]))
            .with_hint(error::hint(format!(
                "swarmops sync {} again",
                error::shell_word(&self.remote.name)
            ))),
        };
        e.details.insert(MAIN_MOVED.to_owned(), Value::Bool(moved));
        Ok(e)
    }
}

/// `E_INVALID_ARG` unless `max_attempts` is 1 to [`MAX_LAND_ATTEMPTS`], as `land`'s.
fn attempts_in_range(max_attempts: u32) -> Result<(), OpError> {
    if (1..=MAX_LAND_ATTEMPTS).contains(&max_attempts) {
        return Ok(());
    }
    Err(error::error(
        ErrorCode::InvalidArg,
        format!("max_attempts is {max_attempts}, not 1 to {MAX_LAND_ATTEMPTS}"),
    )
    .with_details(error::details([("max_attempts", max_attempts.into())])))
}

/// Whether `e` is a push whose lease failed: the remote moved since the fetch.
fn remote_moved(e: &OpError) -> bool {
    e.code == ErrorCode::RemoteDiverged.as_str()
        && e.details.get("reason").and_then(Value::as_str) == Some(REMOTE_MOVED)
}

/// A change the remote held, found `by`.
fn held(id: ChangesetId, by: DropReason) -> DroppedChange {
    DroppedChange::new(id.to_string(), by)
}

/// The engine's reason as the wire gives it. `E_INTERNAL` for a reason this build does not
/// know.
fn drop_reason(by: engine::DropReason) -> Result<DropReason, OpError> {
    match by {
        engine::DropReason::Trailer => Ok(DropReason::Trailer),
        engine::DropReason::NoOp => Ok(DropReason::NoOp),
        _ => Err(error::unknown_variant("DropReason")),
    }
}

/// `n` as a count on the wire.
fn to_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// The hint of a push to `remote` refused after the sync moved `main`. It fits a git host and a
/// SwarmOps remote alike: neither a pull request nor a land ref is the only way.
fn policy_hint(remote: &str) -> String {
    let remote = error::shell_word(remote);
    error::hint(format!(
        "main holds the landed changes: swarmops push {remote} main:<a branch of yours>, \
         then have it merged or landed on the remote (a pull request on a git host; on a \
         SwarmOps remote, whoever holds the land grant); to take main back, land a change that \
         reverts them"
    ))
}

#[cfg(test)]
mod tests {
    use super::policy_hint;

    /// The hint names a branch of one's own, then a merge on a git host or a land on a SwarmOps
    /// remote; no single host's way, and no land ref.
    #[test]
    fn the_policy_hint_names_no_single_host() {
        let hint = policy_hint("origin");

        // 1. The branch of one's own, and the way back.
        assert!(
            hint.contains("swarmops push origin main:<a branch of yours>"),
            "{hint}"
        );
        assert!(hint.contains("land a change that reverts them"), "{hint}");

        // 2. Both kinds of remote, neither alone.
        assert!(hint.contains("a pull request on a git host"), "{hint}");
        assert!(hint.contains("on a SwarmOps remote"), "{hint}");
        assert!(hint.contains("land grant"), "{hint}");
        assert!(!hint.contains("then open a pull request"), "{hint}");

        // 3. No land ref until a push can reach one.
        assert!(!hint.contains("refs/land"), "{hint}");
    }
}
