//! The landing queue's workspace side (the M22 core design §5, §6): `enqueue`, refused without
//! a check to run, and the runner of one target.
//!
//! ```text
//!  run: try_lane ──none──▶ return (another runner drains it)
//!         │
//!         ▼ round
//!       plan_round ─▶ decide ─▶ green prefix or a blamed entry? ─▶ publish ─▶ round
//!                         │
//!                         ▼ probes
//!       plan_round(probes) ─▶ checks, at most `inflight` at once, each in its workspace
//!                              (no store lock held) ─▶ record_verdict as each ends ─▶ round
//!       no open entry ─▶ lane dropped ─▶ queue_status: work left? ─▶ try_lane again
//! ```
//!
//! An entry is blamed only when its prefix is red and the one before is green (I-9); a check
//! killed from outside is `cancelled` and counts on its entry only when it is that next entry,
//! its third such verdict removing it.
//!
//! On a target the store's rules mark (`QueueDriver::marked`), the runner runs no check and
//! makes no workspace: it prepares each open entry's attempt (the candidate and tree the land
//! would produce, which no ref names), and judges each attempt's tree onto the head through the
//! landing gate (`QueueDriver::judge`), on the results recorded for it:
//!
//! ```text
//!  prepare (attempts on head H) ─▶ judge each tree onto H ─▶ decide ─▶ publish ─▶ again
//!                                     passed  ─ green          the passed prefix's tip, from H,
//!                                     failed  ─ red            on the gate's admission of its
//!                                     pending ─ open           tree, made by the publish; the
//!                                                              blamed entry: its verdict, then
//!                                                              its removal
//!  a round that publishes nothing ─▶ lane dropped ─▶ its trees judged again: changed? again
//! ```
//!
//! A head that moved makes another chain on the new head, whose trees are judged before any
//! lands: a tree judged onto one head never lands onto another. A passed judgement writes no
//! verdict: the publish lands the tip on the gate's admission alone, so a target unmarked later
//! finds no `passed` verdict of the gate's to land on, and its queue's own check runs first. The
//! rules are read once per round, by the judgement; a round whose reading no longer marks the
//! target, or whose publish finds it unmarked, is followed by the queue's own round.

use std::collections::HashMap;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use serde_json::{Map, Value};
use swarmops_api::{
    DEFAULT_CHECK_TIMEOUT_S, ErrorCode, OpError, QueueEnqueueReq, QueueEnqueueResp,
    QueueEntryState, QueuePublishReq, QueuePublishStatus, QueueRemovalIn, QueueRoundItem,
    QueueRoundReq, QueueStatusReq, QueueVerdictReq, RemovalReason, StatusAfter, VerdictState,
    WsCreateReq, WsDeleteReq,
};

use crate::probe::{self, End, Known};
use crate::{Ctx, Judged, LaneGuard, QueueDriver, check, create, delete};

/// How many candidates a runner checks at once unless told otherwise (the prototype's batch).
pub const QUEUE_INFLIGHT_DEFAULT: u32 = 4;

/// The most candidates a runner checks at once: a chain's most changes.
pub const QUEUE_INFLIGHT_MAX: u32 = 32;

/// The cancelled verdicts after which an entry is removed (reason `cancelled`).
pub const CANCEL_LIMIT: u32 = 3;

/// How many hex digits of a candidate's tree name the workspace it is checked in.
const WS_TREE_DIGITS: usize = 16;

/// How a runner runs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunReq {
    /// The target ref whose queue it drains.
    pub target: String,
    /// How many candidates it checks at once, 1 to [`QUEUE_INFLIGHT_MAX`].
    pub inflight: u32,
    /// How long one check may run.
    pub check_timeout: Duration,
    /// The directory its checks' workspaces are made in.
    pub dir: Utf8PathBuf,
}

impl RunReq {
    /// A runner of `target`'s queue, its workspaces in `dir`; the others the defaults.
    pub fn new(target: impl Into<String>, dir: impl Into<Utf8PathBuf>) -> RunReq {
        RunReq {
            target: target.into(),
            inflight: QUEUE_INFLIGHT_DEFAULT,
            check_timeout: Duration::from_secs(DEFAULT_CHECK_TIMEOUT_S),
            dir: dir.into(),
        }
    }
}

/// What a runner did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunResp {
    /// The rounds that checked candidates.
    pub rounds: u32,
    /// The checks it ran.
    pub checks: u32,
    /// The publishes the store recorded.
    pub publishes: u32,
    /// What the publishes said after they became durable, in order.
    pub warnings: Vec<String>,
}

/// `queue_enqueue`: refused with `E_INVALID_ARG` (`details.missing` `check`) when the target's
/// head names no check, before the store is asked, unless the store's rules mark the target (its
/// attempts are prepared, not checked here); else the store's answer.
pub fn enqueue(ctx: &Ctx<'_>, req: QueueEnqueueReq) -> Result<QueueEnqueueResp, OpError> {
    // 1. Who asks: the entry is a store write.
    let Some(who) = ctx.who.as_ref() else {
        return Err(OpError::new(
            ErrorCode::IdentityRequired,
            "queue enqueue needs an identity: it records who asked",
        )
        .with_hint("pass --as <family>/<instance>, or set SWARMOPS_AGENT"));
    };

    // 2. A check to run, read from the store at the target's head (design §6); a target the
    //    rules mark runs none.
    let marked = match ctx.queue {
        Some(driver) => driver.marked(&req.target)?,
        None => false,
    };
    if !marked {
        check::configured(ctx.store, &req.target)?.ok_or_else(check::missing)?;
    }

    // 3. The store's entry.
    ctx.store.queue_enqueue(who, req)
}

/// `queue run`: drains `req.target`'s queue while it holds its lane; returns at once when
/// another runner holds it. On a target the store's rules mark it prepares each entry's attempt,
/// lands the entries whose results passed and removes the one whose result failed, and returns
/// with the others still open; a judgement the gate refuses is its error. `E_INVALID_ARG` when
/// the context has no queue driver, or for an `inflight` outside 1 to [`QUEUE_INFLIGHT_MAX`].
pub fn run(ctx: &Ctx<'_>, req: &RunReq) -> Result<RunResp, OpError> {
    // 1. A driver, a width, the workspaces' directory.
    let Some(driver) = ctx.queue else {
        return Err(OpError::new(
            ErrorCode::InvalidArg,
            "this store does not have the queue run operation",
        ));
    };
    if !(1..=QUEUE_INFLIGHT_MAX).contains(&req.inflight) {
        return Err(OpError::new(
            ErrorCode::InvalidArg,
            format!("--inflight must be 1 to {QUEUE_INFLIGHT_MAX}"),
        ));
    }
    std::fs::create_dir_all(&req.dir).map_err(|e| host_failed(&req.dir, &e))?;

    // 2. Drain while the lane is held; after it is dropped, look again (I-6): an entry
    //    enqueued while it was held found it taken and started no runner. On a marked target,
    //    a result recorded while it was held found it taken too: the last round's trees are
    //    judged again, and a judgement that changed is another round, as is an open entry the
    //    last chain did not hold; a round whose head kept moving ends the run quietly.
    let mut out = RunResp::default();
    let mut chained: Option<Vec<String>> = None;
    loop {
        let Some(lane) = driver.try_lane(&req.target)? else {
            return Ok(out);
        };
        // The rules as they are now, asked once for this round.
        let marked = driver.marked(&req.target)?;
        let mut runner = Runner {
            ctx,
            driver,
            lane: &*lane,
            req,
            out: &mut out,
        };
        if marked {
            let ended = runner.land_marked();
            drop(lane);
            let last = match ended? {
                Ended::Empty if has_open(ctx, &req.target)? => continue,
                Ended::Empty | Ended::Unsettled => return Ok(out),
                Ended::Unmarked => continue,
                Ended::Judged(last) => last,
            };
            let Some(again) = driver.judge(&req.target, &last.head, &last.trees)? else {
                continue;
            };
            // An entry the round did not chain: looked at again once per chain, so that one no
            // chain takes does not keep the run going.
            let same = (again.iter().map(known_of_judged)).eq(last.known.iter().copied());
            let looked = chained.as_ref() == Some(&last.entries);
            if same && (looked || !unprepared(ctx, &req.target, &last.entries)?) {
                return Ok(out);
            }
            chained = Some(last.entries);
            continue;
        }
        let drained = runner.drain();
        drop(lane);
        drained?;
        if !has_open(ctx, &req.target)? {
            return Ok(out);
        }
    }
}

/// Whether `target`'s queue holds an open entry, as the store's facts say now.
fn has_open(ctx: &Ctx<'_>, target: &str) -> Result<bool, OpError> {
    let mut req = QueueStatusReq::new();
    req.target = Some(target.to_owned());
    let status = ctx.store.queue_status(req)?;
    let open = (status.entries.iter()).any(|entry| {
        matches!(
            entry.state,
            QueueEntryState::Waiting | QueueEntryState::Checking
        )
    });
    Ok(open)
}

/// Whether `target`'s queue, as the store's facts say now, holds an open entry that a chain
/// would take (one of its first [`QUEUE_INFLIGHT_MAX`] open entries) and that is none of
/// `prepared`, the entries of the last round's chain: one enqueued while a marked runner held
/// the lane, which started no runner.
fn unprepared(ctx: &Ctx<'_>, target: &str, prepared: &[String]) -> Result<bool, OpError> {
    let mut req = QueueStatusReq::new();
    req.target = Some(target.to_owned());
    let status = ctx.store.queue_status(req)?;
    let chained = usize::try_from(QUEUE_INFLIGHT_MAX).unwrap_or(usize::MAX);
    let new = (status.entries.iter())
        .filter(|entry| {
            matches!(
                entry.state,
                QueueEntryState::Waiting | QueueEntryState::Checking
            )
        })
        .take(chained)
        .any(|entry| !prepared.contains(&entry.id));
    Ok(new)
}

/// One runner, holding its target's lane.
struct Runner<'r, 'a> {
    ctx: &'r Ctx<'a>,
    driver: &'a dyn QueueDriver,
    lane: &'r dyn LaneGuard,
    req: &'r RunReq,
    out: &'r mut RunResp,
}

/// A prefix whose check was cancelled from outside, kept from one round to the next while the
/// head stays: the next probes split the interval before it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Suspect {
    head: String,
    entry: String,
}

/// What a check's thread tells the runner: its pid once it runs, then its verdict.
enum Event<'j> {
    /// The check of slot `slot` runs as process (and process group) `pid`.
    Started { slot: usize, pid: u32 },
    /// The check of slot `slot`, `job`, ended.
    Ended {
        slot: usize,
        job: &'j Job,
        verdict: Result<(VerdictState, String), OpError>,
    },
}

/// One check to run: the prefix ending at `place`, from 1, of a round's chain.
struct Job {
    place: u32,
    entry: String,
    tree: String,
    argv: Option<Vec<String>>,
    name: String,
    dir: Utf8PathBuf,
}

/// What a marked target's round got ready ([`Runner::prepare`]).
enum Prepared {
    /// No chain: the target is gone, or its queue has no open entry.
    Empty,
    /// The head or the chain moved while the attempts were recorded: a round to make again.
    Moved,
    /// The chain on `head`, every place's attempt recorded.
    Ready {
        head: String,
        items: Vec<QueueRoundItem>,
    },
}

/// The judgement a marked target's last round ended on, once it landed and removed what it
/// could: the head, the distinct trees judged onto it, and what each was found.
struct Judging {
    head: String,
    trees: Vec<String>,
    known: Vec<Known>,
    /// The entries of its chain, in order.
    entries: Vec<String>,
}

/// How a marked target's rounds ended ([`Runner::land_marked`]).
enum Ended {
    /// No chain: the target is gone, or its queue has no open entry.
    Empty,
    /// The round's reading of the rules, or its publish, found the target no longer marked: the
    /// next round is the queue's own, whose check runs before anything lands.
    Unmarked,
    /// A round that landed and removed nothing, with its judgement.
    Judged(Judging),
    /// The head or the chain moved each of [`PREPARE_TRIES`] times the attempts were recorded:
    /// the run returns quietly, and the next nudge tries again.
    Unsettled,
}

/// How many times a marked round records its attempts while the head or the chain moves under
/// it, before the run returns.
const PREPARE_TRIES: u32 = 8;

impl Runner<'_, '_> {
    /// Rounds until the target's queue has no open entry, or the target is gone.
    fn drain(&mut self) -> Result<(), OpError> {
        let mut suspect: Option<Suspect> = None;
        loop {
            // 1. The chain on the target's head; none left, or the target gone, ends it.
            let round = (self.driver).plan_round(QueueRoundReq::new(&self.req.target))?;
            let Some(head) = round.head else {
                return Ok(());
            };
            if round.items.is_empty() {
                return Ok(());
            }
            let items = round.items;

            // 2. What the verdicts decide: a green prefix lands, a blamed entry goes.
            let known: Vec<Known> = items.iter().map(known).collect();
            let found = probe::decide(&known);
            if self.publish(&head, &items, &found)? {
                suspect = None;
                continue;
            }

            // 3. The probes: inside the interval, or before a prefix cancelled from outside.
            let at = suspect
                .as_ref()
                .filter(|s| s.head == head)
                .and_then(|s| items.iter().position(|item| item.entry == s.entry))
                .map(place);
            let probes = self.probes(&found, at, &known);

            // 4. Recorded as candidates on the same head, then checked.
            let mut ask = QueueRoundReq::new(&self.req.target);
            ask.expect_head = Some(head.clone());
            ask.probes.clone_from(&probes);
            let planned = self.driver.plan_round(ask)?;
            let same = planned.head.as_deref() == Some(head.as_str())
                && (planned.items.iter().map(|item| &item.entry))
                    .take(items.len())
                    .eq(items.iter().map(|item| &item.entry));
            if !same {
                suspect = None;
                continue;
            }
            let cancelled = self.check(&planned.items, &probes)?;
            suspect = cancelled.map(|place| Suspect {
                head: head.clone(),
                entry: planned.items[index(place)].entry.clone(),
            });
        }
    }

    /// A marked target's rounds: each prepares the chain's attempts on the head, judges each
    /// distinct tree onto that head through the landing gate ([`QueueDriver::judge`]), with the
    /// round's one reading of the rules, then publishes what the judgements decide, as
    /// [`probe::decide`] decides it from them: the passed prefix lands, on the gate's admission
    /// of its tip's tree made by the publish, and the entry after it, when its prefix failed,
    /// gets a verdict naming the failed check, then is removed. A round that published or
    /// removed is followed by another; the first that does neither ends it, with its judgement.
    /// No workspace is made and no command runs; a pending or passed judgement writes nothing.
    /// A publish the gate refuses with `E_CHECK_PENDING` or `E_CHECK_FAILED` (a result expired
    /// or recorded since) ends it quietly; a reading that no longer marks the target ends it
    /// [`Ended::Unmarked`].
    fn land_marked(&mut self) -> Result<Ended, OpError> {
        let mut moved = 0;
        loop {
            // 1. The chain on the head, every attempt recorded; a head that keeps moving under
            //    the recording is left to the next nudge.
            let (head, items) = match self.prepare()? {
                Prepared::Empty => return Ok(Ended::Empty),
                Prepared::Moved => {
                    moved += 1;
                    if moved >= PREPARE_TRIES {
                        return Ok(Ended::Unsettled);
                    }
                    continue;
                }
                Prepared::Ready { head, items } => (head, items),
            };

            // 2. Each tree once, judged onto the head the publish moves from, with the round's
            //    one reading of the rules: one that no longer marks the target lands nothing.
            let mut trees: Vec<String> = Vec::new();
            for item in &items {
                if !trees.contains(&item.tree) {
                    trees.push(item.tree.clone());
                }
            }
            let Some(judged) = self.driver.judge(&self.req.target, &head, &trees)? else {
                return Ok(Ended::Unmarked);
            };
            if judged.len() != trees.len() {
                return Err(OpError::new(
                    ErrorCode::Internal,
                    format!("the gate judged {} of {} trees", judged.len(), trees.len()),
                ));
            }
            let by_tree: HashMap<&str, &Judged> =
                (trees.iter().map(String::as_str)).zip(&judged).collect();
            let known: Vec<Known> = (items.iter())
                .map(|item| known_of_judged(by_tree[item.tree.as_str()]))
                .collect();

            // 3. What the judgements decide; a round that did nothing ends it.
            let found = probe::decide(&known);
            if !self.publish_marked(&head, &items, &found, &by_tree)? {
                let known = judged.iter().map(known_of_judged).collect();
                let entries = items.into_iter().map(|item| item.entry).collect();
                return Ok(Ended::Judged(Judging {
                    head,
                    trees,
                    known,
                    entries,
                }));
            }
        }
    }

    /// A marked target's chain on its head, with the candidate of each place whose entry's
    /// recorded one is not the chain's recorded in one round on that head (none when all are
    /// current). No workspace is made, no command runs and no verdict is recorded.
    fn prepare(&mut self) -> Result<Prepared, OpError> {
        // 1. The chain on the head, as the store builds it now.
        let round = (self.driver).plan_round(QueueRoundReq::new(&self.req.target))?;
        let Some(head) = round.head else {
            return Ok(Prepared::Empty);
        };
        if round.items.is_empty() {
            return Ok(Prepared::Empty);
        }

        // 2. The places whose entry's latest recorded candidate is another.
        let mut req = QueueStatusReq::new();
        req.target = Some(self.req.target.clone());
        let status = self.ctx.store.queue_status(req)?;
        let recorded: std::collections::HashMap<&str, Option<&str>> = (status.entries.iter())
            .map(|entry| (entry.id.as_str(), entry.candidate.as_deref()))
            .collect();
        let probes: Vec<u32> = (round.items.iter().enumerate())
            .filter(|(_, item)| recorded.get(item.entry.as_str()) != Some(&Some(&*item.candidate)))
            .map(|(at, _)| place(at))
            .collect();
        if probes.is_empty() {
            return Ok(Prepared::Ready {
                head,
                items: round.items,
            });
        }

        // 3. Recorded on the same head; a head or a chain that moved meanwhile is a round to
        //    make again.
        let mut ask = QueueRoundReq::new(&self.req.target);
        ask.expect_head = Some(head.clone());
        ask.probes = probes;
        let planned = self.driver.plan_round(ask)?;
        let link = |item: &QueueRoundItem| (item.entry.clone(), item.candidate.clone());
        let same = planned.head.as_deref() == Some(head.as_str())
            && (planned.items.iter().map(link)).eq(round.items.iter().map(link));
        if !same {
            return Ok(Prepared::Moved);
        }
        Ok(Prepared::Ready {
            head,
            items: planned.items,
        })
    }

    /// Publishes what `found` decides of a marked target's chain `items` on `head`, from the
    /// judgements `judged` of their trees: the passed prefix, on the gate's admission alone, and
    /// the entry after it when its prefix failed and the one before passed, its verdict recorded
    /// first. Whether it asked; a publish the gate refuses as pending or failed asked nothing.
    fn publish_marked(
        &mut self,
        head: &str,
        items: &[QueueRoundItem],
        found: &probe::Interval,
        judged: &HashMap<&str, &Judged>,
    ) -> Result<bool, OpError> {
        // 1. The entry after the passed prefix, blamed only when its own prefix failed: its
        //    verdict names the failed check, and its output is the gate's message.
        let green = usize::try_from(found.green).unwrap_or(usize::MAX);
        let mut removed = Vec::new();
        if let Some(next) = items.get(green)
            && found.red == End::Red
            && found.end == found.green + 1
            && let Some(Judged::Failed {
                check,
                state,
                message,
            }) = judged.get(next.tree.as_str()).copied()
        {
            let mut verdict = QueueVerdictReq::new(
                &self.req.target,
                next.entry.clone(),
                next.tree.clone(),
                *state,
                check.clone(),
            );
            verdict.output.clone_from(message);
            self.driver.record_verdict(verdict)?;
            let mut removal = QueueRemovalIn::new(next.entry.clone(), blame(Some(*state)));
            removal.tree = Some(next.tree.clone());
            removal.check = Some(check.clone());
            removed.push(removal);
        }
        if green == 0 && removed.is_empty() {
            return Ok(false);
        }

        // 2. One frame: the target to the passed prefix's tip, its entries landed, the removal.
        //    The tip lands on the landing gate's admission of its tree onto this head, which the
        //    publish makes under the round's reading (`marked`); no verdict is written for it, so
        //    none is left for a run of the queue's own to land on if the target is unmarked.
        let mut req = QueuePublishReq::new(&self.req.target, head);
        if green > 0 {
            req.tip = Some(items[green - 1].candidate.clone());
            req.landed = (items[..green].iter())
                .map(|item| item.entry.clone())
                .collect();
        }
        req.removed = removed;
        let done = match self.driver.publish(req, true) {
            Ok(done) => done,
            Err(e)
                if e.code == ErrorCode::CheckPending.as_str()
                    || e.code == ErrorCode::CheckFailed.as_str() =>
            {
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if done.status == QueuePublishStatus::Published {
            self.out.publishes += 1;
        }
        self.out.warnings.extend(done.warnings);
        Ok(true)
    }

    /// Publishes what `found` decides on `head`: the green prefix, and the next entry when its
    /// prefix is red or was cancelled from outside [`CANCEL_LIMIT`] times. Whether it asked.
    fn publish(
        &mut self,
        head: &str,
        items: &[QueueRoundItem],
        found: &probe::Interval,
    ) -> Result<bool, OpError> {
        // 1. The entry after the green prefix, blamed only by a decisive verdict.
        let green = usize::try_from(found.green).unwrap_or(usize::MAX);
        let mut removed = Vec::new();
        if let Some(next) = items.get(green) {
            let reason = if found.red == End::Red && found.end == found.green + 1 {
                Some(blame(next.verdict))
            } else if known(next) == Known::Open && next.cancelled >= CANCEL_LIMIT {
                Some(RemovalReason::Cancelled)
            } else {
                None
            };
            if let Some(reason) = reason {
                let mut removal = QueueRemovalIn::new(next.entry.clone(), reason);
                removal.tree = Some(next.tree.clone());
                removal.check =
                    check::configured(self.ctx.store, &next.candidate)?.map(|argv| argv.join(" "));
                removed.push(removal);
            }
        }
        if green == 0 && removed.is_empty() {
            return Ok(false);
        }

        // 2. One frame: the target to the green prefix's tip, its entries landed, the removal.
        let mut req = QueuePublishReq::new(&self.req.target, head);
        if green > 0 {
            req.tip = Some(items[green - 1].candidate.clone());
            req.landed = (items[..green].iter())
                .map(|item| item.entry.clone())
                .collect();
        }
        req.removed = removed;
        let done = self.driver.publish(req, false)?;
        if done.status == QueuePublishStatus::Published {
            self.out.publishes += 1;
        }
        self.out.warnings.extend(done.warnings);
        Ok(true)
    }

    /// The prefixes to check: inside the undecided interval, or, with a prefix `suspect`
    /// cancelled from outside inside it, before that one (itself when it is next).
    fn probes(&self, found: &probe::Interval, suspect: Option<u32>, known: &[Known]) -> Vec<u32> {
        // 1. The interval, cut at a cancelled prefix.
        let (mut end, mut red) = (found.end, found.red);
        if let Some(at) = suspect.filter(|at| *at > found.green && *at <= found.end) {
            if at == found.green + 1 {
                return vec![at];
            }
            (end, red) = (at, End::Red);
        }

        // 2. Split, decided prefixes passed over; the next one at least.
        let mut probes = probe::select(found.green, end, red, self.req.inflight);
        probes.retain(|place| known.get(index(*place)) == Some(&Known::Open));
        if probes.is_empty() {
            probes.push(found.green + 1);
        }
        probes
    }

    /// Checks the prefixes `probes` names of `items`, each tree once, at most the runner's
    /// width at a time, each in a workspace of its own, recording each verdict as its check
    /// ends. The place of the shortest prefix cancelled from outside before any red one, if any.
    fn check(&mut self, items: &[QueueRoundItem], probes: &[u32]) -> Result<Option<u32>, OpError> {
        // 1. One job per tree, its workspace made on its candidate.
        let mut jobs: Vec<Job> = Vec::new();
        for &place in probes {
            let Some(item) = items.get(index(place)) else {
                continue;
            };
            if jobs.iter().any(|job| job.tree == item.tree) {
                continue;
            }
            jobs.push(self.job(place, item)?);
        }
        self.out.rounds += 1;

        // 2. Run at once, outside any store lock; each check's group recorded on the lane while
        //    it runs (the takeover kills it if this runner dies), each verdict as it comes.
        let mut ran: Vec<(u32, VerdictState)> = Vec::new();
        let mut failed = None;
        let mut groups: Vec<Option<u32>> = vec![None; jobs.len()];
        let (done_tx, done_rx) = mpsc::channel();
        thread::scope(|scope| {
            for (slot, job) in jobs.iter().enumerate() {
                let done = done_tx.clone();
                let timeout = self.req.check_timeout;
                scope.spawn(move || {
                    let started = |pid| {
                        let _ = done.send(Event::Started { slot, pid });
                    };
                    let verdict = match &job.argv {
                        Some(argv) => {
                            check::verdict(argv, &job.dir, &job.name, &job.tree, timeout, started)
                        }
                        None => Ok((VerdictState::Failed, check::missing().message)),
                    };
                    let _ = done.send(Event::Ended { slot, job, verdict });
                });
            }
            drop(done_tx);
            for event in done_rx {
                let (job, verdict) = match event {
                    Event::Started { slot, pid } => {
                        groups[slot] = Some(pid);
                        self.record(&groups);
                        continue;
                    }
                    Event::Ended { slot, job, verdict } => {
                        groups[slot] = None;
                        self.record(&groups);
                        (job, verdict)
                    }
                };
                self.out.checks += 1;
                let recorded = verdict.and_then(|(state, output)| {
                    ran.push((job.place, state));
                    self.ended(job, state, output)
                });
                if let Err(e) = recorded {
                    failed.get_or_insert(e);
                }
            }
        });

        // 3. The workspaces removed, then the first failure.
        for job in &jobs {
            let mut req = WsDeleteReq::new(job.name.clone());
            req.force = true;
            if let Err(e) = delete(self.ctx, req) {
                failed.get_or_insert(e);
            }
        }
        if let Some(e) = failed {
            return Err(e);
        }

        // 4. A cancel before any red prefix: counted on its entry when it is the next one.
        self.weigh(items, &jobs, &ran)
    }

    /// Records the groups of the checks running now, slot by slot, on the lane.
    fn record(&self, groups: &[Option<u32>]) {
        let running: Vec<(u16, u32)> = (groups.iter().zip(0u16..))
            .filter_map(|(group, slot)| group.map(|pgid| (slot, pgid)))
            .collect();
        self.lane.running(&running);
    }

    /// The shortest prefix of `ran` cancelled from outside, unless a red one is shorter; its
    /// cancel recorded when the green prefix ends just before it, so that only the next entry
    /// is ever counted (I-9).
    fn weigh(
        &self,
        items: &[QueueRoundItem],
        jobs: &[Job],
        ran: &[(u32, VerdictState)],
    ) -> Result<Option<u32>, OpError> {
        // 1. The shortest cancelled prefix, and no red one before it.
        let cancelled = (ran.iter())
            .filter(|(_, state)| *state == VerdictState::Cancelled)
            .map(|(place, _)| *place)
            .min();
        let Some(first) = cancelled else {
            return Ok(None);
        };

        // 2. What the chain's prefixes before it are now, this round's verdicts included.
        let mut before: Vec<Known> = items[..index(first)].iter().map(known).collect();
        for (place, state) in ran {
            let Some(item) = items.get(index(*place)) else {
                continue;
            };
            let now = known_of(Some(*state));
            for (at, other) in items[..index(first)].iter().enumerate() {
                if other.tree == item.tree {
                    before[at] = now;
                }
            }
        }
        let found = probe::decide(&before);
        if found.red == End::Red {
            return Ok(None);
        }

        // 3. Counted only on the entry right after the green prefix.
        if found.green + 1 == first
            && let Some(job) = jobs.iter().find(|job| job.place == first)
        {
            self.verdict(job, VerdictState::Cancelled, String::new())?;
        }
        Ok(Some(first))
    }

    /// What a check that ended does: a decisive verdict recorded at once; a cancel left for
    /// [`Runner::weigh`] once every check ended.
    fn ended(&self, job: &Job, state: VerdictState, output: String) -> Result<(), OpError> {
        if state == VerdictState::Cancelled {
            return Ok(());
        }
        self.verdict(job, state, output)
    }

    /// Records `state` for `job`'s tree on its entry.
    fn verdict(&self, job: &Job, state: VerdictState, output: String) -> Result<(), OpError> {
        let check = match &job.argv {
            Some(argv) => argv.join(" "),
            None => String::new(),
        };
        let mut req = QueueVerdictReq::new(
            &self.req.target,
            job.entry.clone(),
            job.tree.clone(),
            state,
            check,
        );
        req.output = output;
        self.driver.record_verdict(req)
    }

    /// The job of the prefix at `place`, ending with `item`: its check and its workspace, made
    /// anew on the candidate.
    fn job(&self, place: u32, item: &QueueRoundItem) -> Result<Job, OpError> {
        // 1. The check the candidate names.
        let argv = check::configured(self.ctx.store, &item.candidate)?;

        // 2. A workspace named after the tree; one a killed runner left goes first.
        let digits = item.tree.get(..WS_TREE_DIGITS).unwrap_or(&item.tree);
        let name = format!("queue-{digits}");
        let dir = self.req.dir.join(&name);
        let mut gone = WsDeleteReq::new(name.clone());
        gone.force = true;
        match delete(self.ctx, gone) {
            Err(e) if e.code != ErrorCode::WsNotFound.as_str() => return Err(e),
            _ => {}
        }
        let mut req = WsCreateReq::new(name.clone());
        req.path = Some(dir.to_string());
        req.base = item.candidate.as_str().into();
        req.all = true;
        req.status_after = StatusAfter::None;
        create(self.ctx, req)?;
        Ok(Job {
            place,
            entry: item.entry.clone(),
            tree: item.tree.clone(),
            argv,
            name,
            dir,
        })
    }
}

/// What the store's verdict says of an item's prefix.
fn known(item: &QueueRoundItem) -> Known {
    known_of(item.verdict)
}

/// What a verdict says of its prefix: a cancel decides nothing.
fn known_of(verdict: Option<VerdictState>) -> Known {
    match verdict {
        Some(VerdictState::Passed) => Known::Green,
        Some(VerdictState::Failed | VerdictState::TimedOut) => Known::Red,
        _ => Known::Open,
    }
}

/// What the landing gate's judgement says of a prefix of a marked target's chain.
fn known_of_judged(judged: &Judged) -> Known {
    match judged {
        Judged::Passed => Known::Green,
        Judged::Failed { .. } => Known::Red,
        Judged::Pending => Known::Open,
    }
}

/// Why a red prefix's last entry is removed.
fn blame(verdict: Option<VerdictState>) -> RemovalReason {
    match verdict {
        Some(VerdictState::TimedOut) => RemovalReason::TimedOut,
        _ => RemovalReason::CheckFailed,
    }
}

/// The index in a chain of the prefix at `place`, from 1.
fn index(place: u32) -> usize {
    usize::try_from(place)
        .unwrap_or(usize::MAX)
        .saturating_sub(1)
}

/// The place, from 1, of the prefix at index `at` of a chain.
fn place(at: usize) -> u32 {
    u32::try_from(at + 1).unwrap_or(u32::MAX)
}

/// `E_IO` for the workspaces' directory `dir`, which could not be made.
fn host_failed(dir: &Utf8Path, e: &std::io::Error) -> OpError {
    OpError::new(ErrorCode::Io, format!("making {dir}: {e}")).with_details(Map::from_iter([(
        "file".to_owned(),
        Value::from(dir.as_str()),
    )]))
}
