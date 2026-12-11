# Known limitations

What SwarmOps does not do yet, or does less well than it should, as of M20, and the milestone
meant to change it. The items come from the M1 and M1.5 reviews and the 2026-10-16 code review:
the carry-overs their tasks handed to later milestones, the deferred minors that are still open,
and the rulings of M1's final review, which left 14 questions to the maintainer (the table at the
end lists all 14). Each entry says where it was found; those pointers (an M1 or M1.5 task, a
review, the 2026-10-16 comparison or code review) refer to the maintainer's local records, which
are not in the repository. Code-level minors that change nothing a user or an agent can see
(naming, comments, micro-optimizations, test labels) are not listed.

Targets are milestones of the umbrella spec
(§13): M1.6 the code-review follow-ups · M2 diff, history and derived data · M3 git import ·
M4 merge and landing · M8 git export · M12 portability · M13 git remotes · M5 workspaces ·
M6 verify, crash safety and fuzzing · M14 git clients against a store · M7 blame and review ·
M9 simulation and a benchmark gate · M11 remote sync, offline-first.
Later milestones are the [roadmap](roadmap.md#milestones)'s: among them M30 check definitions and
plans · M31 checks run where the caller is · M32 results on a tree · M33 triggers and admission ·
M34 runners · M35 trust, isolation and secrets · M36 logs, reports and artifacts · M37 the gate's
rules · M38 delivery · M39 caches and set-up time · M40 figures, cost and events, all planned.
M0, M1, M1.5, M1.6, M2, M3, M4 and M8 make the first release, 0.1.0; M13 makes 0.2.0, M5
0.3.0 and M6 0.4.0; 0.5.0 adds no milestone: it holds the pilot, the measurements and the first
v0.6 fixes; 0.6.0 holds the fixes the measurements asked for, M14 makes 0.7.0, and M15, the
data-safety and contract follow-ups, 0.8.0; M16, safety and load, 0.9.0, M17, serving under load, 0.10.0, M18's and M19's slices, taking back and workspace safety, 0.11.0, and M20's slices, FORMAT 3, with the program's own update and the first macOS build, 0.12.0, and M22's core, the landing queue, 0.13.0. M1.5, the hardening milestone after M1,
closed a few, and M1.6, the code-review follow-ups after it, closed more. "Deferred
until after the pilot" marks a delivered milestone's task that waits until SwarmOps has been
piloted on a real repository ([pilot.md](pilot.md)): the measurements that need a quiet host,
and the tests that read the maintainers' service repositories. "Unscheduled" means no milestone
has taken the item yet; "documented" means it is the intended behaviour. An RPC server is a
follow-up after v1 (umbrella spec §17), not a milestone, so no entry targets it.

When a change closes an item, it removes the entry here in the same commit (or says what is
left).

## Durability

- **The power-loss model is a model.** The sweeps abort the process at a chosen filesystem call,
  which leaves the kernel's page cache intact, and a literal `SIGKILL` kills `commit --advance`
  (since M6), `land --key` (M15), `ref set` and `op undo` (M16), `revert` and `land-group` (M18) at
  random points on a real disk, on both formats, while two reader processes read what the refs name and never find it missing. A
  power loss is modelled by the images of `crates/swarmops-cli/tests/power_loss.rs`: for one
  recorded run, what a disk may hold after the power fails at each of its steps (unsynced data
  dropped, cut at 512 B or 4 KiB, zero-filled, or with its first sector lost; directory entries that
  no fsync covered reverted), each of which the binary must recover; a second run adds a keyed land
  and its undo, each whole or absent in every image, the land run again landing once, and since
  M18 a revert's and a group land's runs, each whole or absent in every image. What stays
  open: the images come from a model of the disk, not a real device; the runs are recorded through
  the library the binary calls, not the binary; the readers run on the writer's host, so they read
  frames the page cache holds before their fdatasync, which only a power loss can take back; no
  image covers an approval (none exists yet); and the recorded run is
  short (its journal ends at 2,460 B on FORMAT 1, 2,732 B on FORMAT 2 and 2,885 B on FORMAT 3,
  17 frames, lengths the default sweep asserts), so a cut
  at 4 KiB is in the model but never differs from dropping there; only the slow variant's bulk frame (1,025 changeset records, about 76 KB) reaches
  past a 4 KiB boundary. *Unscheduled. Found: M1 Task 6; final review, question 11; narrowed by M1.5
  Task 3, M1.6 Task 4, M6 Task K1, M16 Task S2 and M18 (revert, group land).*
- **A reader can get `E_IO` after such a cut.** A snapshot that counted the records a writer
  then cut fails with an I/O error until the reader takes a new one. A snapshot that opens while
  the cut is made counts every record the checkpoint passed or the sorted views cover and reads
  the rest from the journal, or, if the index is cut again meanwhile, fails the same way.
  Neither returns wrong data nor reports the index damaged. *Documented (storage spec §3).
  Found: M1 Task 6; M1.5 Task 3.*
- **Double and triple faults in the journal's failure policy.** A failed journal append or
  sync is cut back, or the unlisted frames written afresh (storage spec §2 rule 3 (a)–(c)), but
  a second fault can still defeat that. A process that aborts because its cut failed leaves the
  frame behind, and another process may list it after a sync that succeeds (only on a
  filesystem that recovers with its page cache intact: a cut fails in practice because the
  filesystem takes no more writes, and then that listing fails too). A `journal.off` entry whose
  cut failed stays listed though it may be lost. A crash between the cut and the rewrite of
  unlisted frames, or a rewrite that fails (its error names them by seq), loses those frames,
  and one of them may be a commit acknowledged with a warning, or one whose `journal.off` entry
  a power loss zeroed. A rewrite that lands anywhere but where the frames were (another writer's
  bytes came in between: one that writes without the lock) is cut back there and refused as
  damage, which loses the rewritten frames, one of which may be a commit acknowledged with a
  warning, and the intruding bytes, with no trace but that one error. A crash inside a frame's
  append, between the write and its `fdatasync`,
  may leave no one to receive the frame's writeback error. A FORMAT 2 frame carries its seq and
  the previous frame's CRC, so a misplaced, stale or lost frame is reported as damage, but an
  append-only journal cannot bring a lost frame back: `repair` reports it and cuts nothing.
  Such a loss also frees an operation number: a frame committed with a warning (its listing
  failed; the warning names its id) and then lost this way gives its number to the next write.
  An operation's id carries its frame's CRC-32 beside the number, so an `op undo` of the lost
  operation's id is `E_OP_NOT_FOUND` (`reason: checksum`) and never acts on the other operation,
  unless the two frames' CRC-32s are equal. On FORMAT 1 and 2 a frame of the same bytes (the same
  move of the same ref) has the same CRC-32, so its id is the lost one's; a FORMAT 3 frame carries
  a random nonce, so there only frames that differ remain, at one chance in 2^32 for each number
  taken back (the M15 design §2; the FORMAT 3 design §2.7). `repair` reports the lost frame. The tail check runs in a committed read too
  (M8's git export, M11's `serve`), so a double fault there aborts a reader process as it does a
  writer.
  *Documented (the M6 design, section 12; the v0.6.0
  design, D7). Found: M1.5 Task 2; narrowed by M6; the operation number from the M4
  consolidated review (issue #11), closed by operation ids in M15 but for the CRC-32 collision;
  narrowed by FORMAT 3's frame nonce (M20).*
- **A failed directory fsync in the object store is retried, not taken back.**
  `FsObjectStore::flush` keeps a fan-out directory whose fsync failed and fsyncs it again on a
  later flush; the commit whose flush failed fails. The retry is for an fsync that never ran (the
  directory could not be opened: `EMFILE`, `ENOMEM`, `EACCES`). A later success cannot make
  good a failed one, and on the filesystems the store supports it need not: there a failed
  directory fsync is fail-stop (storage spec §2 rule 5), so every later sync fails too; the
  order checker and the fsync-failure model assume the same. On a filesystem that is not
  fail-stop, a later fsync's success proves nothing about the earlier links, and a later commit
  may name an object whose link a power loss then takes back. Since M6 the store refuses FUSE,
  NFS and SMB by `statfs`, but ext2 and ext4 without a journal share ext4's magic and pass.
  *Documented. Found: M1.5 Task 2; the 2026-10-16 expert review; narrowed by M6.*
- **Full fsync is slow on this host.** An uncontended durable commit takes about 21 ms through
  the binary, at about 4 ms per fsync; the umbrella spec's commit target (5 ms plus 0.3 ms per
  file) leaves syncs out. Batching object and journal syncs, and whether any
  `--durability fast` flag is justified, are re-evaluated with new measurements. *Target: M2's
  journal-sync decision (its plan's Task 4), deferred until after the pilot. Found: M1 Task 7b;
  final review, question 4.*

## Concurrency and the lock

- **The lock is bounded, not first-in, first-out.** Waiters queue in the kernel, but a woken
  waiter races the others and the writer that just let go. With 32 writers committing in a loop,
  a commit can wait a few hundred transactions; where a transaction takes more than about 28 ms
  (a slow disk), that can exceed the 10 s `lock_timeout` and end in `E_BUSY` (retryable). The
  quiet-window measurement saw no `E_BUSY` and a slowest commit of 918 ms (1.2 s at store
  level). A ticket or FIFO hand-off on top of `flock` is the next step. *Unscheduled (the M6
  design, decision D3, kept the bounded wait). Found: M1 Task 7c; final review, question 3.*
- **Landing under a burst queues on the lock.** Since v0.6.0 a land whose target moved after it
  read it is made anew on the new head by the writer that holds the lock (metalog merge: its delta
  where no path overlaps, overlapping regular files of at most 1 MiB merged three-way), so a burst
  no longer costs retries: at 50 processes each landing once every 2 s, every land landed, 25 a
  second, with 0 % retries and nothing lost, against 116–133 % retries in v0.5.0. What remained
  was the wait for the lock, which each publish held for its own syncs, its move and its merge:
  the p99 was 579.5–594.6 ms at 50 processes and 207–216 ms at 32. The umbrella spec's target
  (§15) for 50 landing processes is 20 lands/s or more, a p99 under 500 ms, a retry rate under
  5 % and nothing lost; the p99 is the one part missed ([perf.md](perf.md#v060--2026-10-28)). Up
  to v0.8.0 each land took the lock twice, for its `commit` and for its `land`, about 25 ms
  together, so at 25 lands a second the lock was held about 62 % of the time and the tail was
  the queue's wait, not the hold (on the bench disk in M14's window the two took about 42 ms at
  the median, the lock was held 99.6 % of the run and the p99 rose to 2.5–2.7 s, for v0.6.0's
  code as for M14's; [perf.md](perf.md#v070--2026-10-29)). A land with `changes` (`land
  --changes`, `ws land -m` without `--check`) takes it once, its commit and its land in one frame
  (the M16 design §4); G4's harness lands so. With it, at 50 processes, the p99 was 441.7 ms in
  one run (start load 10.33) and 1,483.5 ms in another (20.88), with 25.0 lands/s, 0 % retries
  and nothing lost in both ([perf.md](perf.md#m16--2026-11-07)). Since M18 the lands and commits
  that find the lock taken wait in the store's write queue, and the lock's next holder commits
  them in one batch, a frame each, with one sync of `journal.log`, one object flush and one
  replace of each moved ref (the M18 D2 design §3; [architecture](architecture.md#writing), "Batched
  writers"). The lock is still held for each batch's recovery, planning (at most 50 ms) and
  syncs, and lands are still ordered by their compare-and-swap. With it, in two runs at 50
  processes started under the measurement gate, the p99 was 157.3 ms and 154.5 ms, with 25.0
  lands/s, 0 % retries and nothing lost; the lock was held 54.4 % of the samples, a batch took 1
  member at the median and 4 at the p99, and its hold was 64.0 ms at the p99 and 155.7 ms at most,
  past G18's 100 ms
  ([perf.md](perf.md#d2-8-g4-on-batched-lands--2026-11-08-not-measured-the-host-was-never-quiet),
  "D2-8 gated runs"). The 32-process runs, G1 at 50 × 1,000 on batched commits and the group-commit
  design's slow sweeps are not recorded yet. A land still goes back to its lander, and is
  merged again outside the lock, when a path overlaps in a way the lock's merge does not take
  (anything but a regular file of at most 1 MiB on every side, or a conflict), or the target
  moved off the first-parent line through the head the land read, or more than 256 changesets
  along it; a land with `expect_target` (`ws land --check`) never relocates. An agent that meets
  `E_CAS_RETRY_EXHAUSTED` lands again with the same key, or asks for more attempts. A `ws land`
  record left on the parent of the workspace's head is taken over when its key landed on its
  target (a land that carried edits, cut once the workspace stood on their changeset). *Target:
  M18 (G4 with group commit: met at 50 processes in two gated runs; its 32-process runs and the
  sweeps in the next night window). Found: the 2026-10-20 plan triage; narrowed by v0.6.0, M16
  Task S4 and M18 D2 (group commit); its cause measured in M14.*
- **A group land plans again outside the lock, and can run out of attempts.** `land-group`
  publishes its chain only while the ref names the head it planned on: a move in between drops
  the publish, and the next attempt plans and writes the whole group again, up to
  `--max-attempts` (32 at most), then `E_CAS_RETRY_EXHAUSTED`. The lock's holder never makes a
  group anew, so a group on a busy ref pays its own retries, and G4's single-land path is not
  changed by it. Its re-planning under load is not measured. *Documented (the M18 design §6.3,
  §11 R6). Found: the M18 design.*
- **Recovery after a crash walks all of a FORMAT 1 `journal.off` under the lock.** Before it cuts
  or lists anything, the first writer after a crash checks every entry of a FORMAT 1 store's
  `journal.off`. On a long journal that walk could approach `lock_timeout` for the writers queued
  behind it. A FORMAT 2 entry carries its own checksum, so recovery checks only the entries from
  the checkpoint on; `swarmops upgrade` moves a store through FORMAT 2 to FORMAT 3. *Documented (M6). Found: M1
  fuzzing review; final review, question 5.*
- **`repair` and `upgrade` hold the lock for the whole journal.** Rebuilding the index and
  upgrading a store read every frame under `meta/lock`, so a writer that waits for them past the
  10 s `lock_timeout` gets the retryable `E_BUSY`; an upgrade of 200,000 changesets took 2.79 s on
  a loaded host. Streaming them in steps is the next step if a store takes longer. *Unscheduled.
  Found: the M6 plan, risk R-1.*
- **A lock wait keeps one helper thread a lock file.** A wait with a timeout blocks a helper
  thread in the kernel's queue, since a blocked `flock` cannot be called off. All the waits of a
  process for a lock file use the same thread, so the process has one for each lock file it is
  waiting for and no more: two for a store, whose locks are `meta/lock` and the serving
  repository's `serve.lock`. A wait that times out starts no thread and takes none away; the
  thread returns when it gets the lock and finds no wait left to give it to. A holder that never
  lets go (a hung process) keeps one blocked thread a lock file in each waiting process, however
  long that process lives; before, it kept one for every wait that gave up. The process's
  counters give the number: `flock_helpers_started` less `flock_helpers_ended`.
  *Documented. Found: M1 Task 7c; final review, question 10; narrowed by M43-4.*
- **A read can give up under sustained commits.** A snapshot reads the refs and the frames again
  until they hold still, in at most 32 rounds; when a commit lands during every round, it fails
  with the retryable `E_BUSY` rather than wait. The bound does not help such a reader make
  progress: each round reads every ref file and every frame past the checkpoint again. Reading
  again only the refs the new frames move, or starting over from a fresh checkpoint, is the next
  step if a measurement shows readers giving up; bench-compare's W6 ([perf.md](perf.md))
  measured a snapshot and lookup beside a writer's 64 commits/s at 87.3 µs p50 and 5.0 ms at
  worst.
  *Unscheduled. Found: M1 Task 2c; the 2026-10-16 code review (Q9).*
- **Readers may return state that is not durable yet.** A local reader (the CLI, the MCP server)
  sees a frame before its `fdatasync` completes, so a power loss, or a failed sync of that frame
  (which the writer then cuts back), can take back state it returned (operations spec §4 says what
  agents may rely on). Readers whose results leave the host (M8's git export, M11's `serve`) take a
  committed snapshot under the lock instead, `MetaStore::read_committed`, which neither can take
  back, at the cost of a wait behind the writer that holds the lock. So do `op log` and `ref log`,
  the local readers that do, so that a number they list is never given to another operation.
  `serve` takes it only when the store moved since `serve.git`'s last export: a connection whose
  lock-free read of the store refs and `serve.git`'s refs both match `git/serve.state` advertises
  that export, committed, with no lock. One case remains: a frame not yet synced that moves a
  served ref back to the value of the last export (an `op undo` racing the connection) makes the
  lock-free read match, and that earlier export is advertised; its commit and objects are durable,
  and what a cut of the frame could take back is the ref's position, never data (the M17 design
  §4.2). *Documented (storage spec §3). Found: M1 Task 2c; final review, question 2.*
- **A committed read fails on a read-only filesystem.** `MetaStore::read_committed` (the git
  export, `push`, `serve`, `op log`, `ref log`) opens `meta/lock` for writing before its tail
  check, as a writer does, so on a read-only mount it fails with `E_IO` at `open meta/lock`, even where the
  tail needs no repair. The lock-free reads work there, and so does a `serve` connection whose
  store has not moved since `serve.git`'s last export (it reads `git/serve.state` and takes no
  lock); a store that moved still needs the committed read. *Unscheduled. Found: M8 area A
  review.*
- **A commit acknowledged with a warning can vanish for a moment.** When a tail check
  writes unlisted frames afresh after a failed sync (storage spec §2 rule 3 (c)), a reader that
  reads between the cut and the rewrite does not see them: a changeset whose commit was
  acknowledged with a warning can be `E_REV_NOT_FOUND` for that moment, and a retry finds it.
  It takes a failed listing and then a failed sync. *Documented (storage spec §3). Found: M1.5
  Task 2 review.*

## Reads and response sizes

- **`ls` of a wide directory decodes its whole tree.** Paging limits what is returned, not what
  is read: a page decodes the whole tree object of the listed directory, and at a `depth` of
  every directory it enters, however few of their entries it lists. Bounded reads come later.
  (Sizes and depths came in M2, and the default page was measured again for them: 250 entries.)
  A tree object is decoded whole within the 512 MiB object bound. *Unscheduled (a streaming tree
  decode is a codec path of its own, the M6 design, section 5; FORMAT 3 does not split wide trees,
  the FORMAT 3 design §5). Found: M1 Task 5; final review, question 9.*
- **A page cursor does not pin the revisions it pages.** The `cursor` of `diff` and `read_tree`,
  and `read_file`'s `next_offset`, say where the next page starts, not which revisions it pages:
  an agent that pages through a diff, a directory or a file at `main` while another agent lands
  gets its next page from the new revision, with no error. Page with the full ids the first page
  resolved (a diff's `from` and `to`, the envelope's `meta.resolved`), as the request types and
  the MCP tool descriptions say. *Documented (issue #4 item 3; a cursor that carries the ids and
  refuses a moved page is unscheduled). Found: M2's consolidated review.*
- **A snapshot reads every ref file**: cheap with a few refs, linear in their number. Each
  request reads in one snapshot of the metadata (a commit, `cat`, `ls`, `show` and `log` take one
  each, a ref move one besides its write), so a request pays it once. A FORMAT 1 store holds
  `main` and `release/*` alone, and a FORMAT 2 store branches and tags too; should they grow past
  dozens, a snapshot's reading them calls for a validated lazy read, a per-handle map of refs or
  a packed refs file (a FORMAT change). The `read_snapshot` bench measures it: 1.43 ms p50 and
  2.75 ms p99 with 256 refs, about 5.4 µs a ref, over G3's 1 ms ([perf.md](perf.md#v060--2026-10-28)). *Unscheduled: when refs grow
  past dozens. Found: M1 Tasks 2c, 3 and 4b.*
- **A file of control characters reads back at many times its size.** `read_file` returns UTF-8
  content as JSON text, which spells most control characters in six bytes each (`\u0001`): a page of
  a file made of them prints at six times its length through the CLI, and at thirteen times through
  MCP, whose result holds its envelope twice, the second time as JSON text again (a 1 MiB page of
  such a file is a 13 MiB answer). `max_bytes` (1 MiB unless asked otherwise) has no upper limit but
  the file's size, and the MCP server builds its answer in memory before it sends it. *Unscheduled.
  Found: the 2026-10-20 security review.*

## Commits, refs and history

- **A published unsigned changeset on a signed target stays unsigned.** A signature exists only
  in a changeset made with it, and `main` moves only forward, so a changeset put on a target
  before `signing.toml` marked it, while its `intake` was off, or by an older build that knows no
  signing file, cannot be signed afterwards. From the build that signs lands on, no writer puts
  one there unasked: a ref move that is no land is refused unless each new commit it brings is
  `good` (`unsigned_commit`), `commit --advance` and `git import` are `signing_required`, so is
  `op undo` of an operation that moved a ref whose rule has `intake` on (`ref set` moves it back
  judged), and a fetch, which writes tracking refs (`remote/...`) and host tags (`tags/...`) without judging
  them, writes no target: a target whose pattern can name such a ref makes the file invalid
  (`signing_file_invalid`), so signed tags are not judged yet. While it is unpublished to this
  remote, the git `sync` makes it again, signed by the syncing identity, with
  every changeset above it (the old ones stay unreferenced; one already pushed to another remote
  or exported is made again under a new commit id). The native `sync` in push mode does not make
  it again: it sends the changeset as it is, and the remote's own intake judges it by the
  remote's signing file. A merge changeset that a sync onto a marked
  `main` would make again (to sign it, or because the remote moved) is not: the sync is refused
  (`E_POLICY_DENIED` `merge_not_signable`) and records and pushes nothing; the merge's changes
  are landed again with `land`, or, where the remote did not move, the operator sets `since`
  above it. Once it is published, or in a store with no upstream, it stays, and `log --signed`
  shows it `none`; another store accepts such a history by naming its newest unsigned commit as
  the target's `since`. *Unscheduled: no changeset is given a signature after it is made. Found:
  M42-3.*
- **Signing a land without a memo key reads the history below it.** The commit a land signs
  names its parent's git commit id, which is derived from the store's objects; without the
  store's memo key (a host with no state directory) that walk reads the whole history once per
  land, as `push` does there. *Target: a memo key source for the commands that sign. Found:
  M42-3.*
- **A judged ref move runs the tool once per new commit.** A move onto a marked target that is
  no land checks each new first-parent commit with the user's `ssh-keygen` or `gpg`, one run
  each, at most 1,000 (`signature_chain_too_long` past it, before any run), each run killed at
  its bound (10 s): a move of 1,000 commits whose tool answers slowly can take 1,000 such runs.
  `ref set`, `ref txn`, the native wire's move and a push hold no lock meanwhile. A push is
  judged in each of its two hooks; within one hook its commands share what was found good, so a
  commit is checked at most once per hook, and a push of N commands costs at most N × 1,000
  runs per hook (each command's own new commits, those shared with an earlier command not
  again), twice that for the push. A command's judging ends at its first commit that is not
  good. A sync holds `git/lock`, as it does over git's own network work, and checks each remote
  commit once. The walk that finds what the old head reaches over a merge's other parents reads
  at most 10,000 changesets and fails closed: past that a commit it did not come to is judged,
  so it may refuse a move that brings nothing new by those parents, never admit one it did not
  judge. *Unscheduled. Found: M42-6.*

- **A retried commit that omits its parent can record a second changeset.** `commit --key` (a
  uuid v7) makes a retry of the same request replay the first attempt: the commit signs at the
  key's time and records the key as `commit_key`, so on the same parent it is the same
  changeset (`replayed`), and on the changeset the key made it replays that one. A keyed commit
  without `--parent` builds on `main`'s head (the advanced ref's, with `--advance`) as it is
  when it runs, so a retry after that head moved to another changeset commits again, on the new
  head. Given `--parent` by its full id, the retry records the changeset once; with `--advance`
  too, a ref that moved on past it makes the retry `E_CAS_MISMATCH`, and `swarmops log` shows
  whether the ref's history holds it. A commit without a key still signs at its own time, so
  its retry records a second changeset, or, as a `commit --advance` given `--parent` and retried a
  second or more after a first attempt that published, nothing: the ref names that attempt, so the
  retry fails with `E_CAS_MISMATCH`, whose `actual` may be the agent's own change; `swarmops show
  <actual>` gives its `agent` and `run_id` metadata, to check before applying the edits again on
  top of it. Without `--parent` that retry builds on the ref's head, the first attempt, so its puts
  change nothing (`E_EMPTY_COMMIT`), or a delete names a path no longer there
  (`E_PATH_NOT_FOUND`). *Target: M9
  (an index of commit keys, if measurements ask for one). Found: M1 final fix pass; the `--advance`
  case, the M1.6 review; narrowed by M4 Task 8.*
- **A keyed land searches first parents, not a key index.** A land with a key first looks for an
  earlier land of the same key on the target's first-parent chain, from its head down to the
  land's base, so a land made on an old base walks the changesets landed since. A key it does not
  find there is looked for on every other `main`, `release/<x>` and branch ref (not tags or
  remote-tracking refs), down to the same base generation, and a key that landed on another ref
  is `E_INVALID_ARG` with `details.target` (the M15 design §6). A key that lands between the
  walk's snapshot and the publish is found under the store's lock, among the ref moves the
  snapshot does not hold, so two lands with one key onto different targets at the same time land
  once (the M16 design §6). Two bounds stay. The walk of another ref ends at the first changeset
  at or below the base's generation, that changeset read: a key whose land is further below is
  not found, unless that land is the ref's head, or the first changeset of its chain at or below
  that generation. The cost grows with the refs a land has to walk. *Target: M9 (an index of
  commit keys, if measurements ask for one; it closes both bounds). Found: M4 Task 12's hand-off;
  the other-ref search, M15 Task S5a; the race closed, M16 Task S6a.*
- **`undo` does not take back a land on `main`, nor one that later lands built on.** `main`
  moves only forward, so the undo of a land on it is `E_REF_PROTECTED` (the M15 design §4). On a
  `release/<name>` ref an undo moves refs back only while they still name what the operation set;
  under later lands that is `E_CAS_MISMATCH`. `revert` takes a land back instead, by landing its
  inverse change, and keeps what later lands built (the M18 design §4); a range whose changesets
  include merges is taken back against their first parents only. *Unscheduled. Found: M4 Decision
  10; `revert`, M18.*
- **No hooks or annotations after a land.** A land records no post-land verification, and
  `land`'s result has no `verification` field: annotations need a journal record the current
  `FORMAT` lacks. Agents check a landed tree with `read_file` and their own runs. *Target: M7, on
  a `FORMAT 3` (M4 Decision 11; the M6 design, decision D6). Found: M4 Task 12's hand-off.*
- **A merge conflicts on a line both sides changed.** The three-way text merge (diff3) works
  on whole lines, so two edits to different parts of one line conflict. *Unscheduled. Found:
  the 2026-10-27 completeness report.*
- **No rename detection.** A rename is a delete and an add, for `diff`, `log --path` and a land's
  merge alike: v1 finds no renames (storage spec §4). *Documented. Found: M4 Task 12's hand-off
  (issue #10 item 8).*
- **History follows first parents only.** `log`, `log --path` and `history` walk first parents,
  and a changeset's changes are those against its first parent: what a merge brought in from its
  other parents shows as the merge's own change, and the changesets on those parents are never
  listed. Native histories have no merge (`main` is linear, workspaces land squashed); git
  import's do. `ancestry` answers along every parent (is one an ancestor, the merge bases, the
  changesets between two revisions; the M16 design §5), but `log` has no all-parent mode and
  `history` no path history along other parents. *Unscheduled: when imported merge histories need
  it (`LogReq.first_parent`). Found: M2 Task 15 (M2 Decision 8).*
- **`ancestry` is measured only in part.** Its benches (`ancestry/{20k,200k}/…`, merge-rich
  histories) are not yet baselined, so `bench/thresholds.toml` skips them and `docs/perf.md` has
  no p99 of theirs; a linear history, 1M changesets, a p99 bound of 1 ms, a bound on the growth
  from 20k to 200k, a latency at 100,000 changesets, and the answers against git's on the same
  history are not measured. Each read walks every changeset `to` reaches down to where nothing
  more can be found, reading its object: far-apart revisions on a long history cost a walk of most
  of it. A keyed land does not use it: its search still walks first parents (see "A keyed land
  searches first parents, not a key index"), and no test counts the records it reads. `merge_base`'s
  benches (`merge_base/{20k,200k}`, the same histories) are skipped by the gate as well, and its
  case on 1,000,000 changesets is not measured. *Unscheduled: M16's fan-in
  did not measure them; the baselines and p99s wait for a `just perf` window; `merge_base` on
  1,000,000 changesets joins M21's bundle. Found: the M16 design §5; the M18 design §8.*
- **`--expect` with a ref name cannot detect a move.** A ref name given as the expected target
  resolves when the command runs, so it matches whatever the ref holds by then (it fails only
  if the ref is gone); give an id for an expectation that can fail, or be replayed.
  *Documented (`--expect` help). Found: M1 Task 5; final review, question 13.*
- **Only `main` is protected.** `ref delete main`, an `op undo` that would delete `main`, and a
  `ref set` or `op undo` that would move `main` off its first-parent history fail with
  `E_REF_PROTECTED` in every format, with nothing written (the M15 design §4). Any other ref,
  `release/<x>`, a tag, a branch, can be deleted or moved back by whoever gives its value to
  `--expect`, and `op undo` of its move takes it back: the published procedures delete
  `release/*` refs as their normal flow, and a FORMAT 1 store takes no other name, so protecting
  them would leave it no deletable ref. No setting names other protected refs. No request rewrites
  a changeset a ref holds (an edit, a split, a squash or a drop of history), so only ref moves are
  judged. *Unscheduled: a configured set of protected refs (the v0.6.0 design, decision 8). Found:
  the 2026-10-27 completeness report (B23); narrowed by M15 Task S3.*
- **A rebuilt mirror lowers the sync's floor.** `sync` refuses a remote head that does not hold
  on its first-parent history the commit the last sync or push of `main` matched it to, recorded
  in the mirror as `refs/published/<remote>/<branch>` (the M16 design §3). A rebuilt mirror, or a
  remote removed and added again, loses `refs/published/*`; until the next successful sync the
  floor is the sync base B (the M15 level), so a remote forced below published work then has that
  work landed again on top of it. A `git import --into main` moves `main` only forward over every
  parent: an ancestor tip moves nothing, and a tip off the head's history is
  `E_GIT_IMPORT_DIVERGED`. A sync records the floor, and so does a push whose source is `main` by
  that name, sent to the branch the remote follows: a push of another ref that names the same
  changeset leaves the floor where it was, so the next sync checks the older floor, or B. A remote
  forced to a history that shares no changeset with `main` within 10,000 is refused before the
  floor is checked, as `E_REMOTE_DIVERGED` (`details.reason: no_common_base`), not
  `E_REF_PROTECTED`; nothing moves either way. *Documented (the M16 design §3). Found: the M15
  design §4; narrowed by M16 Task S3; the push's floor and the unrelated remote, the M16 review
  (issue #26).*
- **A commit holds its contents in memory.** All of them, up to the 1 GiB they may hold
  together, and up to about two to three times that while their objects are encoded in
  parallel, besides the request's text (at most 64 MiB). `blob put` (`blob_put`) and
  `{"blob": "<id>"}` take large contents out of the commit request. *Documented (bounded by the
  limits since M2). Found: the 2026-10-16 code review, issue 10.*
- **A commit resolves its parent before it reads its contents.** A commit takes its snapshot and
  resolves its parent (`--parent`, else the head of `main` or of the ref `--advance` names), then
  reads its contents, up to 1 GiB of client files. A commit whose reads take long builds on the
  head as it was when it started: without `--advance` it records a changeset there, and with
  `--advance` a ref that moved meanwhile makes it `E_CAS_MISMATCH`. *Documented. Found: M2's area
  A review (issue #1 item 6).*
- **Branches and tags stay in the store.** `git export`, `git import`, `push` and `sync` take
  `main` and `release/<name>` only: mapping a FORMAT 2 branch or tag to a git ref is M14's work.
  Names that differ only in case (`Feature` and `feature`) are two refs here, and would collide in
  git's loose refs on a case-insensitive volume. *Target: M14. Found: the M6 design, section 2.5;
  the M6 plan, risk R-7.*

## Verification and repair

- **Derived values about objects nothing names stay.** `gc` removes the values of a built-in
  derivation's older versions, and `repair` the damaged ones, but values of the current version
  stay, whatever they are about, and so do the versions of a derivation a caller registered,
  whose name `gc` does not know. The git export's keyed memos (`git_oid_mac` and its kin) made
  under a memo key the store no longer uses (its key file lost, so the CLI made another) stay too:
  no export reads them, and `verify --deep` cannot check their MAC. *Unscheduled. Found: M2 Task
  5; narrowed by M6 Task G1; the keyed memos, the v0.6 review (issue #21).*
- **`gc` collects no object.** Objects no changeset reaches (those of a commit that died before
  its frame, and those `blob put` stored that no commit has named yet) are counted, as
  `orphan_objects`, and stay: collecting them needs a freshness rule on the put path.
  *Unscheduled (the M6 design, decision D5). Found: the M6 design, section 8; `blob put`, M2's
  area A review (issue #1 item 4).*
- **`verify` holds every object id in memory.** Since M6 its metadata checks read the index and
  the sorted views in blocks of 4,096 entries, but its object phase holds the set of object ids,
  and a deep check of a store with derived values also holds the first-parent forest (a few words
  per changeset) and every `last_modified` value the store holds. *Unscheduled. Found: M1 Task 3;
  final review; narrowed by M6.*
- **A missing `journal.off` opens as `E_IO`** (`details.store_file: meta/journal.off`), not
  `E_STORE_CORRUPT`; `swarmops repair` writes it again. *Unscheduled. Found: M1 final review.*
- **`verify --deep` skips object files that are symlinks**, because the object listing ignores
  them; SwarmOps never writes one. *Unscheduled. Found: M1 final review.*
- **An upgraded store fails older handles as damaged.** After `swarmops upgrade`, an older
  release, and a handle this release opened as FORMAT 1 or 2 before the upgrade, fail their next
  read or write with `E_STORE_CORRUPT` and a hint to verify: the old format's checkpoint is
  poisoned so that no older writer appends to the old journal. Opening the store again with this
  release reads FORMAT 3; a release older than M20 opening it anew refuses it as no store
  (`E_NOT_A_REPO`). *Documented (the M6 design, section 3; the FORMAT 3 design §3, §4). Found: the
  M6 plan, risk R-3.*
- **FORMAT 3 has one way back, and it loses facts.** `upgrade` to FORMAT 3 cannot be undone, and
  no older release opens the store after it: the way back is a git export imported by the older
  binary into a new store. Once a release turns on a FORMAT 3 feature in a store (reviews,
  annotations, checks, queue entries, withdrawals, lineage, provenance), that way back drops the
  facts the feature recorded, since git has no place for them. *Documented (the FORMAT 3 design,
  amendment G7). Found: the FORMAT 3 design.*
- **A withdrawal's reason cannot be erased.** A FORMAT 3 withdrawal fact keeps its reason (up to
  1,024 bytes) in the journal itself, which nothing rewrites, so an erase removes the withdrawn
  content but never the reason written for it. Every other free text of a fact (a review's title
  and intent, an annotation's value, provenance's document) is a blob that a withdrawal can
  remove. No release writes withdrawals yet. *Documented (the FORMAT 3 design, amendment G3;
  withdrawal is M23's). Found: the FORMAT 3 design.*

## Hostile input

[SECURITY.md](../SECURITY.md) says which inputs are in scope.

- **A git object is read whole, up to 512 MiB.** The git import reads each commit, tree and
  annotated tag of the source whole to parse it, and each blob whole to store it, only once the
  object's header says it is at most 512 MiB long, the most an object holds (`MAX_OBJECT_LEN`,
  storage spec §7): a longer one is refused before a byte of it is read (`E_TOO_LARGE`, naming
  it). Within that bound a small loose file of a crafted repository can still inflate to
  512 MiB, and converting an object takes several times its length: about six to seven times
  for a tree of many short entries and up to about four times for a commit (measured at 16 and
  64 MiB), so one such tree near the bound takes some 3.5 GiB. *Unscheduled: parsing a tree in
  pieces would bound it. Found: M3's fidelity review (issue #5 item 1).*
- **A zstd bomb object is decoded whole.** An object file whose zstd frame really produces a
  large payload, a small file that decompresses to the size it records, is decompressed in full
  before its hash is checked: up to 512 MiB, the most an object holds (`MAX_OBJECT_LEN`, storage
  spec §2 rule 1), since a header that records more is refused as corrupt before anything is
  allocated for it. The bomb's real cost is 512 MiB of payload, plus the decoder window of up to
  128 MiB, and about 1.1 GiB of address space. A frame that only claims a size it does not produce
  is refused as corrupt
  too (`E_STORE_CORRUPT`, which `verify --deep` lists), before more than 64 MiB is reserved for its
  output, beside the decoder's window, which the frame's header sets up to zstd's default limit of
  128 MiB: about 192 MiB at worst. SwarmOps never writes such a file; a crafted store can hold one.
  A derived value's file (`meta/derived/`) over 4 KiB is a zstd frame too, decoded whole before its
  trailer, which covers the decoded value, is checked, within the same bound: a header that records
  a value longer than 512 MiB fails the file's checks before anything is decoded or allocated for
  it, and the file reads as missing. Since M2, streamed reads bound `cat` below 512 MiB
  (`read_chunks`); every other read of the payload, and every read of a derived value, decodes it
  whole. *Unscheduled; M2 streamed `cat`, and M3 Task 4 set the bound. Found: M1
  Task 1; the 2026-10-16 code review; for derived values, the 2026-10-20 security review.*
- **Crafted FORMAT 1 `journal.off` entries can mis-number a read.** In a FORMAT 1 store, entries
  crafted to agree with each other (one pointing into a payload whose bytes read as a frame header
  ending where the next entry starts), three or more links before the end, pass the two links
  recovery and readers check: a read that starts past them numbers its frames by them, and
  `frame_count` counts them. That is outside the crash model, and `verify`, which walks every
  listed frame, reports it. No frame is lost: before recovery cuts or lists anything it checks
  every listed frame ("Recovery after a crash walks all of a FORMAT 1 `journal.off`" above), which
  the `journal_recovery` fuzz target asserts on every input. A FORMAT 2 entry carries the frame's
  payload CRC and a checksum of its own, which close this. *Documented (M6). Found: M1 fuzzing;
  final review, question 7.*
- **A zeroed FORMAT 1 `journal.off` entry deep in the chain** (three or more links before the
  end) is outside the crash model: recovery checks the last two links, and `verify` finds the
  rest. FORMAT 2 refuses a zeroed entry anywhere but at the end. *Documented (M6). Found: M1
  fuzzing review.*
- **A crafted index's generations steer history queries.** A read checks what the changeset
  index says where it can do so cheaply: a sorted view's entry must name a record that holds its
  key, and a record's parents must start where the record before it leaves off, or the read
  fails with `E_STORE_CORRUPT`; and every first-parent walk takes its parents from the changeset
  objects, which their hashes bind to their ids, so that no walk drops a committed changeset or
  loops. A record's generation below the checkpoint or under the sorted views is read as it is,
  but the walks that order or bound by one check it against the generations of the parents its object names (1 + the largest, 1 for a root), or fail with
  `E_STORE_CORRUPT`: each changeset a merge base's walk steps from, each touch `log --path`
  orders, where a no of `is_ancestor` stopped, and where a keyed land's walk of its target
  stops; and a revision's `~N` takes no `None` from a generation, reaching a root or a skip
  list's checked end instead. Each check covers one link: a generation that agrees with its
  parents' crafted ones passes, as does a no of `is_ancestor` from the two generations alone, no
  step taken. Such a `meta/idx/gen.col` can still have a land take an older common ancestor than
  the newest for its merge base, or `log --path` list its changesets out of order; a record's
  delta hash is taken as it is. Every changeset such a walk reaches is on the objects'
  first-parent chain, and `verify` reports the damage, which `swarmops repair` rebuilds from the
  journal. Checking a generation fully on every read takes the journal, or every generation down
  to a root. *Documented (M6); narrowed to one link by issue #16 item 5's fix, and for a keyed
  land's walk by issue #23 item 17's. Found: 2026-10-20, when the read path came to check the
  index.*
- **A text file past the line diff's bound is not diffed or merged by lines.** The histogram diff's
  time can grow with the square of a file's lines, so `diff` and a land's merge run it only on sides
  of at most 49,152 lines and 8 MiB (`MAX_DIFF_LINES`, `MAX_DIFF_BYTES`): past that,
  `diff --format stat` and `unified` give a changed file no line counts and mark its hunks cut
  (`hunks_truncated`, `unified` with no hunk), an added or deleted file included, and a land whose
  two sides changed or added the file differently conflicts on it as `binary`, not `content` or
  `add_add`, which `land --resolve` takes whole, where git diffs and merges it by lines. Within the
  bound the slowest line diff measured takes about 4 s, and a merge of two such sides about 10 s on
  a loaded 32-thread host, once for each such file a request reaches, so a request over many of them
  can still take minutes. *Unscheduled: a line diff whose work, not its input, is bounded (upstream,
  in imara-diff). Found: the 2026-10-20 security review of M4.*
- **A land's conflict report leaves files out and joins hunks past its bound.** A merge holds its
  first 128 conflict hunks, over all its files, as the three-way merge makes them, and past those
  each file's hunks as one hunk that spans them, each side's lines from the first one's start to the
  last one's end, so such a hunk can span many lines that do not conflict; `read_file` reads its
  lines by their range. The report lists the conflicting files in path order while their entries,
  texts aside, fit in 24 KiB: the first always, its hunks that do not fit as one entry without texts
  that spans them, and a later one whole or not at all. The files it leaves out are counted only in
  the error's message, not in a field of the report, which says `truncated`, and `land --human`
  prints a `conflict:` line for each listed file, then `truncated: true`. The report's `auto_merged` and `stale` lists
  have no bound but the paths of the change, and the three-way merge still makes every hunk of a
  file, within the line diff's bound, before the merge keeps 128 of them. Past `max_conflict_bytes`
  a hunk keeps no text but the first such hunk's whole lines that fit (`text_head`), each such hunk
  says `truncated`, and a file names at most 16 changesets that changed it, newest first
  (`theirs_changesets_truncated` past them). *Unscheduled: a count of the files left out, a field
  of the report (a schema change). Found: the 2026-10-20 security review of M4.*
- **A conflict report names who changed a file, not who changed its lines.** Each conflicting
  file lists the changesets on the target since the base that changed it, newest first, not the
  one that wrote each conflicting line: that is blame, line provenance the store does not record.
  *Target: M7 (blame, G11; the M18 design §5). Found: the M18 design.*
- **A changeset written outside the repository library can hold both `x` and `x:b64`.** The
  library refuses a metadata key that ends in `:b64` for every writer
  (`swarmops_repo::check_metadata`, which `Repo::commit` runs), so only a store written by other
  means, such as a crafted one, can hold such a pair; `show` then gives one of the two entries,
  and `verify` does not report it. *Unscheduled. Found: M1 Task 4b.*
- **Crafted derived values that agree with each other are read as valid.** A file under
  `meta/derived/` carries a checksum over its slot and value, not a signature, so anyone who can
  write the store's files can place a whole file with any value. The readers check what they use
  where they can without the walk the value saves: a skip list's first entry against the index,
  its length against the generation, each jump against the generations and against the list one
  level down, and where a lift or a list ends; a last touch's changeset against the snapshot, its
  generation and its delta. One that fails is `E_STORE_CORRUPT`. Lists crafted to agree with each
  other, and a last touch that names an older changeset that touched the path, pass those checks
  and are read as valid, and the engine derives new values from them; `verify --deep` checks
  every value of the built-in derivations against the objects and reports each one
  (`derived_mismatch`), and removing `meta/derived/` has every value derived again. The git
  oids the export memoizes (`git_oid`, `git_tree_oid`, `git_blob_oid`) are no longer among the
  values a crafted file can steer: the export derives every tree's, blob's and commit's git oid
  from the store's own objects, a commit's over its parents' derived the same way down to the
  roots, and binds what it reuses, writes, names as a commit's parent, compares a branch with or
  moves a branch to to them; the git import derives the commit a target's head stands for the
  same way, and takes a tree or a blob of the head for a git object only where the store's own
  bytes render to that object's oid. So no memo either reads is taken for an object's content or
  a commit's history (a memo that disagrees is `E_STORE_CORRUPT`, refused before anything is
  written or a ref or a branch moves), and a deep `verify` re-derives `git_tree_oid`,
  `git_blob_oid` and `git_oid` against the objects too (`derived_mismatch`). A
  keyed trailer whose key lives outside the store would make a placed file fail the built-in
  derivations' checks, at the cost of a new layout version. *Target: an authenticated cache is
  unscheduled. Found: the 2026-10-20 security review.*

## Serving requests

- **A land through the server onto a target its lander signs is refused.** `signing.toml`'s
  `land = "lander"` needs the lander's key, which the server does not hold, and it must not sign
  with one it holds a commit that names another lander: a push to `refs/land/<target>`, the
  native wire's land, and so a client's native `sync` that pushes, are `E_POLICY_DENIED`
  `signed_land_not_served`, and no tool runs. Such a target takes signed commits by a land on
  the store's host, by its queue's runner, or by a git push of commits signed where they were
  made. *Target: M42-7 (`land = "store"`). Found: M42-3.*

- **A usage error placed before `mcp` is printed on stdout.** `swarmops --frob mcp` fails
  while the command line is parsed, before any server starts, and its `E_INVALID_ARG` envelope
  goes to stdout with exit code 2; a usage error on a line that parses as `mcp` goes to stderr.
  No protocol bytes are ever interleaved, because no server starts. *Unscheduled. Found: M1.5
  Task 5 review.*
- **`{"file": "<path>"}` content is read by whoever serves the request.** That is the caller for
  the CLI and the stdio MCP server. Through MCP a relative path, a path that is the server's own
  stdin or stdout, and anything that is not a regular file (a FIFO, a socket, a device or a
  directory, or a symlink to one) are refused before anything is read. `swarmops serve` (M14)
  takes no request from a git client as JSON, and the guard its operations run through refuses
  `{"file"}` content anyway (`E_INVALID_ARG` `file_content_refused`); M11's `serve --stdio`,
  which will take requests from another host, is to reuse that guard. *Target: M11. Found: M1
  Task 4b; M1.5 Task 9 review (M11's `serve`); closed for `serve`'s git paths by M14.*
- **One temp-file error names a host path.** When 65,536 temp-file names in a row are taken in
  a directory of the store, the `tempfile` crate gives up with `too many temporary files exist`
  and the directory's absolute path, which an `E_IO` then carries; the names are random, so it
  is not met in practice. The other errors that name the store's own path answer for the path a
  command was given (operations spec §0). `swarmops serve` (M14) masks the store's path, its
  `--root` and `serve.git` as `<path>` in every text it sends a client, so neither reaches a git
  client; M11's server is to do the same. *Target: M11. Found: the M1.6 consolidated review
  (error contract); narrowed by M14.*
- **git's own lines on a push's side band are not masked.** `serve` masks what it and its hook
  write, and git's stderr; receive-pack's side band travels on git's stdout, which `serve` passes
  on as it is. The one such line known to name a host path, `sh`'s error when a hook's program is
  gone (the serving binary replaced or removed), no longer reaches a client: each hook looks for
  its program first and, missing, refuses the push or the fetch with a line `serve` wrote, over
  ssh and HTTP alike. A program removed between that look and the hook's start still gets `sh`'s
  line, which names the hook file under the store and the program. *Unscheduled; narrowed by issue #35's fix.
  Found: M14 Task S3.*
- **A land through `refs/land/<target>` does not move the client's tracking branch.** The landed
  commit is a squash the server made, so the client holds none of its objects, and git would
  refuse to move `origin/<target>` onto it (`update_ref failed … nonexistent object`, git 2.43.0).
  The hook names the landed commit on a `remote:` line (`landed onto main as <40 hex>: git fetch
  brings it in`), and the next `git fetch` or `git pull` moves `origin/<target>`. *Documented (the
  M14 design §7). Found: M14 Task L1.*
- **A land attempt checks access before it starts, not under the lock.** A push to
  `refs/land/<target>` reads `access.toml` again before each attempt and stops with the
  connection's refusal when the `land` grant is gone, writing nothing (the M15 design §6). A
  grant removed after an attempt's check and before its publish does not stop that attempt: it
  can still land, lose its race or conflict. *Unscheduled (the M15 design §6 leaves it out of
  scope). Found: M15 Task S5b.*
- **Access is granted by ref, not by path.** `access.toml` grants `read`, and `push`, `force` and
  `land` by ref name; no rule limits the paths a push or a land may change, so a land attempt
  checks only the `land` grant of its target. *Unscheduled (path write rules are outside M15's
  scope). Found: the 2026-10-30 completeness report (E11).*
- **The first connection to a large store exports its whole history.** `serve` exports every
  served ref into `serve.git` before it advertises; a store whose history no export has reached
  yet pays that once, as loose objects: on 12,000 commits the first clone of a store never
  prepared took 1,286.376 s, against 0.568 s from git's own server
  ([perf.md](perf.md#m17-baselines--2026-11-07)). The connections after it export only what
  moved. `serve --prepare --seed-from <the import's source>` pays it before any client connects,
  with no object written: the import's objects fetched as one pack
  ([Serve over ssh](operate/serve-over-ssh.md#the-serving-account)); so prepared, the first clone
  after an import of 12,000 commits took 0.366 s against git's 0.512 s (perf.md, "M17-4a"). A
  store prepared without a seed, or never prepared, still pays it at its first connection.
  *Unscheduled; narrowed by the M17 design §4.3 (G20's first clone after import, prepared, within
  2× git's). Found: M14 Task Q1.*
- **A group land and a ref transaction leave `serve.git` to the next connection.** After `land`,
  `commit --advance`, `ref set`, `ref delete`, `op undo`, `revert`, `sync`, `fetch`, `git import`
  and `ws land`, a store with an access file starts a detached preparation that makes `serve.git`
  current; the operation's process only tries `git/serve.lock` once, without waiting, and neither
  opens nor repairs `serve.git`. `land-group` and `ref txn` (M18) start none, so the next
  connection exports what they moved before it advertises. *Unscheduled; narrowed by issue #30
  item 19's fix (`revert`). Found: the M18 slices' reviews.*
- **The hooks' thread bound differs by transport.** A push's hooks compress the store's objects
  on at most 4 threads (`RAYON_NUM_THREADS`), over ssh and HTTP alike. Over HTTP every request's
  git runs with that bound, so a fetch's pack-objects hook does too; over ssh a fetch's hook runs
  without it, with rayon's default of a thread per core. *Unscheduled. Found: the M17 closure
  review (issue #29).*
- **A land push run again walks the lands made since.** A push to `refs/land/<target>` names the
  landed commit by walking the target's first parents down to the landed changeset, in the store
  and in `serve.git` alike: no step for a land just made, and for the same push run again (a
  replay) as many commits as landed on the target since, each read from `serve.git`. No index
  shortens the walk. *Unscheduled. Found: the M14 v0.7 reviews (issue #22).*
- **A pushed tag's move costs an import before it is refused.** Tags do not move
  (`E_TAG_IMMUTABLE`), and a push that moves one is refused by the store's rule on the move as it
  would be made, after the push's tip was imported: nothing moves, and the imported objects stay
  in the store with no ref naming them (`gc` collects no object). *Documented. Found: the M14 v0.7
  reviews (issue #22).*
- **Identical clones send a cached pack one at a time.** A fetch that waited while another made
  the pack its request asks for then sends the kept pack while it holds that pack's lock, so the
  identical fetches that came while it was made are sent one after another; one that waits past
  10 s (the writer lock's wait) makes its own pack and keeps none. Fetches that come once the
  pack is kept send it without the lock. *Unscheduled: letting go of the lock once a sound pack
  is found would send them together. Found: the M17 review (issue #27).*
- **The pack cache's key sees beneath a git wrapper only through `PATH`.** A cached pack's key
  names the git binary `SWARMOPS_GIT` names (its path, length, modification time, device and
  inode) and, when that is a script, the git that `PATH` finds. A wrapper that runs a git `PATH`
  does not find keeps its keys when that git is upgraded; each kept pack is still checked against
  its digest before it is sent. *Unscheduled. Found: the M17 closure review (issue #29).*
- **A request takes the memory its type holds.** The MCP server reads of a message line, at
  most 64 MiB, only the members it serves, and a tool's arguments only as their request type,
  so what else a line holds costs it nothing beyond the line's bytes (operations spec §0). A
  request type's own fields are built in full, though: a long list of short strings (`blob_has`
  ids) or a map of small entries (`land` resolutions) takes up to about 15 times its text, near
  1 GiB for a line at the cap, before the operation refuses what is not an id or a resolution;
  the CLI reads `--changes` and `--resolve` the same way. *Unscheduled. Found: the 2026-10-20
  security audit.*
- **No web view.** History, trees and diffs are read through the CLI and the MCP server; no
  page serves them to a browser. *Unscheduled. Found: the 2026-10-27 completeness report.*

## Git import and export

- **`created_at` cannot show a time before 1970.** A changeset keeps its signatures' times as
  signed seconds (storage spec §1, §7), but the API's `created_at` in `show` and
  `log`, unsigned milliseconds derived from the committer's time, reports 0 for any time before
  1970. The git import keeps such commits as they are, without loss (the M3 plan's decision 4),
  and `show`'s `signatures` give their exact times. *Documented (storage spec §7). Found: M1
  Task 4a.*
- **Real repositories are read weekly only, and nothing is landed on them.** The default gate
  reads fixtures that real git made. `host_repos::every_mirror_round_trips`, behind
  `SWARMOPS_HOST_REPOS=1` and run by the weekly `host repositories` job, round-trips bare mirrors
  of this host's repositories: import, deep verify, export, `git fsck --strict`, import of the
  export. It lands no change on them, and passes over a partial clone, whose objects are not all
  on the host. *Target: M8's round trip of them with lands (its plan's Task 11), in the pilot.
  Found: M1, final review, question 14; narrowed by the host-repository tests (v0.5.0).*
- **An import's step can hold the writer lock past 100 ms at 1,000,000 records, on FORMAT 1 and
  2.** Each frame of an import is sized so that its commit holds the lock about 100 ms (the M17 design §3.1), but a
  frame whose commit finds the index's tail past 1,024 records, or a metadata flush before the
  target's move that does, also rewrites the sorted views under the lock ("Compaction rewrites both sorted views under the
  writer lock" below): at 1,000,000 records that rewrite alone takes 173 ms, so a commit or a land
  beside the import can wait that long once per compaction. Beside the import of 12,000 commits,
  the longest of 109,659 commits by 8 committers took 0.796 s from spawn to exit (median
  0.207 s), against G18's 100 ms; that figure holds the committers' queue behind each other and
  their own syncs, which the case does not separate from the import's holds (the import of 1,000
  commits alone held the lock 0.067 s at most;
  [perf.md](perf.md#m17-baselines--2026-11-07)). FORMAT 3 builds its sorted views after the lock
  is released, so its import steps hold no view work; G18 at 1,000,000 records on FORMAT 3 is not
  measured yet: `just perf`'s case for it has run only on a 20,000-changeset trial under load
  ([perf.md](perf.md#m20--format-3-at-1000000-records--2026-11-12-not-measured)). *Target:
  `upgrade` to FORMAT 3 (M20), and that case's run in a quiet window. Found: the M17 design §3.1;
  narrowed by M20.*
- **An import's last step is bounded in transactions, not in flushes.** The step that moves the
  target takes as many write transactions after 12,000 commits as after 1 (the M17 closure
  design §3.1), but only no more flushes: its first transaction, the metadata flush, flushes
  nothing when the last frame's commit compacted the index, which depends on the history's length
  (9 flushes after 12,000 commits against 15 after 1, 3 transactions each). The test asserts no
  more, not as many.
  *Documented. Found: the M17 closure review (issue #29).*
- **A git import or export reports what it repaired only when it succeeds.** An import's
  `meta.recovered` adds up what its frames' and its ref move's write transactions repaired of what
  earlier writers left. An import that fails reports none of it (the import's error carries no such
  record), and the metadata flush before the ref move reports nothing either
  (`Repo::flush_metadata` returns no record), so an import that has no commit to write and finds
  the store in need of repair does the repair unreported. An export's reports what the tail check
  of its committed snapshot repaired, and an export that fails after that check (a divergence, a
  held branch lock) reports none of it: the export's error carries no such record. *Unscheduled.
  Found: M3 Task 12; M8 Task 6.*
- **An export writes loose objects.** Each object an export writes is a loose file, fsynced on its
  own, so the first export of a long history writes one file and one fsync per object until `git
  gc` packs them (M8 Decision 5; one pack per export is the alternative, which M8 Task 11's
  measurement of the service repositories, deferred until after the pilot, weighs). *Documented
  (storage spec §7). Found: M8 Task 5.*
- **An export without its memo key reads the whole history below its head.** With the store's
  memo key (32 bytes the CLI keeps outside the store, in
  `$XDG_STATE_HOME/swarmops/memo-keys/<repo_id>.key`, made on first use), the export trusts an
  export oid memo whose keyed MAC checks (`git_oid_mac`, `git_tree_oid_mac`, `git_blob_oid_mac`)
  and reads nothing below it: an export of one commit over 2,000 imported ones reads 9 of the
  store's objects, not 2,015. Without the key (no state directory, or a library caller that
  passes none) it derives the export oid of each changeset below the head from the objects, as
  before: about 20 µs a changeset, 0.25 s for one new commit above 12,000 imported ones. The
  threat model: whoever can write the store but not the user's state directory cannot steer an
  export through memos (a memo under the key whose MAC fails is `E_STORE_CORRUPT`, never
  re-derived in silence); whoever can write both can. Below a trusted memo the export reads
  nothing, so an object missing or damaged there no longer fails it: `verify --deep` finds it.
  The key is a cache key, outside any backup ([backup and
  restore](operate/backup-and-restore.md#the-git-mirror-and-the-remotes-files)): a store restored
  without it derives its history once, then exports incrementally. *Documented (the v0.6.0
  design, decision 2). Found: the 2026-10-20 security review's re-verification of the git
  export; narrowed by v0.6.0.*
- **An import onto a target without its memo key reads the head's whole tree, and onto a native
  head the whole history below it.** With the memo key (the export's entry above) the import
  takes a subtree's, a blob's or a parent's git oid from a memo whose keyed MAC checks and reads
  nothing below it: an import of one commit onto a native head 2,000 changesets deep reads 8 of
  the store's objects, not 2,008. Without it, the import reads and hashes each of the head's
  trees and blobs before they seed its conversion, and where the head is native, or holds a git
  commit the source does not go on from, derives the head's export oid with the whole history
  below it: 0.31 to 0.36 s onto a native head above 12,000 imported commits, about 25 µs a
  changeset, at a load of about 20. An object missing or damaged in what it reads fails the
  import (`E_STORE_CORRUPT`, which `verify` lists) until it is restored. The threat model is the
  export's. *Documented (the v0.6.0 design, decision 2). Found: the 2026-10-20 security review's
  re-verification of the git export, and of the git import; narrowed by v0.6.0.*
- **A crash while an export moves its branch leaves the branch's lock.** A `git export` that dies
  between taking `refs/heads/<branch>.lock` and renaming it onto the branch leaves the lock file,
  as git does: every later export of that branch, and git itself, refuses the branch
  (`E_GIT_WRITE`, `details.reason` `ref_locked`) until the file is removed by hand, once no git
  process runs. The store's own git mirror (M13) does not keep them: under the mirror's lock no
  one else writes it, so the first remote command after the crash removes git lock files older
  than ten minutes, with a warning, and a newer one is the retryable `E_BUSY`
  (`details.lock` `git_mirror_file`). *Documented (storage spec §7). Found: M8 Task 5; the
  mirror's case closed by M13.*
- **An export leaves no reflog entry.** The branch moves without a line in the repository's
  `logs/`, so `git reflog` does not show an export's moves. *Documented (storage spec §7). Found:
  M8 Task 5.*
- **A history imported with a loss exports as new commits.** A commit the import took with a loss
  (`git.lossy`: a dropped gitlink, say) renders to other bytes than the commit it came from, and so
  does every commit above it, whose parent's oid changes with it: they export as new commits
  (`rewritten`, and a warning), which a branch built on the originals does not take
  (`lossy_history`), and the signature headers they keep verbatim (`gpgsig`) no longer verify.
  *Documented (storage spec §7; M8 Decision 13). Found: M8 Task 5.*
- **A git directory's file longer than 16 MiB is refused.** The git import and export let gix
  read a repository's refs (`HEAD`, every loose ref and every pseudo-ref, which a symbolic `HEAD`
  can name), `config`, `config.worktree` and `objects/info/alternates` whole, so they refuse one
  longer than 16 MiB before anything reads it (`E_GIT_UNSUPPORTED`, `details.reason`
  `file_too_long`), as they refuse a FIFO, a socket or a device where they read a file
  (`special_file`). No such file that git writes comes near the bound, but a `FETCH_HEAD` left by
  a fetch of some hundreds of thousands of refs, or a `SQUASH_MSG` of a squash of very many
  commits, can pass it: remove that file, which git keeps only for its next command, and run the
  import or export again. A ref file within the bound that gix cannot decode fails `E_GIT_READ`,
  whose reason is cut at 1 KiB, so the message never quotes the file whole. *Documented (storage
  spec §7). Found: 2026-10-20; the reason's cut, issue #16 item 11.*
- **A served push's hook peaks above one batch.** Since M17 the import stores a commit's trees
  and blobs every 64 MiB (`ImportRequest::object_batch_bytes`) inside one commit too, so it holds
  one batch and the file it converts (the M17 design §3.2). The `pre-receive` hook that imports a
  push still peaks above that: its reader maps the quarantine's pack, whose pages count in its
  resident memory as they are read, and the store compresses a batch on every core, each thread
  with buffers of its own. A push of 200 incompressible files of 1 MiB peaked at 374 MiB in a
  debug build on 32 cores (222 MiB of it the mapped pack; 71 MiB anonymous on one thread). In a
  release build the server tree peaked at 1,194.6 MiB for a push of 1,024 files of 1 MiB and
  3,228.8 MiB for 2,040, against G22's 256 MiB at 2 GiB
  ([perf.md](perf.md#m17-baselines--2026-11-07)). A commit refused after a batch was stored
  leaves that batch's objects unreferenced, counted as `orphan_objects`. *Unscheduled. Found: the 2026-10-20 security review; narrowed by M17-6.*
- **A commit an earlier import took with a loss is reused without `--lossy`.** A commit the store
  already holds is reused as it is, so a later import without `--lossy` that reaches one an
  earlier import took with a loss reports `lossy_total` 0 and skips it rather than refusing, as
  `GitImportReq.lossy` and `git import`'s help say. *Documented (issue #8 item 3; refusing or
  listing such a commit is unscheduled). Found: M3's consolidated review.*
- **A refused import does not say how far it got.** An import stops before the frame that would
  hold a commit it refuses (`E_GIT_IMPORT_LOSSY`, `E_GIT_UNSUPPORTED`, `E_GIT_READ` for an
  object it cannot read, `E_TOO_LARGE` for one past the store's object size, or `E_INTERNAL` for
  a fault of the conversion), and the frames before it, up to 8,192 commits each, stay recorded with their
  external ids; but the error carries no `details.imported` or `details.last_commit`, which only a
  store failure and a failure after a frame's commit point report. An `E_CAS_MISMATCH` after the
  last frame, which recorded every commit, carries neither. The same import run again, once
  the refusal is dealt with, continues after those frames. *Unscheduled: the refusal would carry
  the run's progress, as a store failure's error does. Found: M3's import review (issue #7 item
  2, issue #8 item 2).*

## Git remotes

- **A sync grows with the history.** A push and a fetch no longer do: with the memo key, a
  one-commit push costs 1.02 times on 12,000 commits what it does on 1,000 (3.7 to 3.9 times
  before v0.6.0), and with the mirror's commit-graph (v0.7.0) a one-commit fetch costs 1.34 times
  (1.65 in v0.6.0), against the roadmap's 1.5. The first sync of one land after a clone of
  12,000 commits takes 13.081 s and on 1,000 commits 0.694 s (18.8 times), against the roadmap's
  1 s and 1.5 times (49.6 s in v0.7.0). Since M18 the import leaves the export oid memos under
  the memo key (the M18 design §2.3), so the sync's push no longer derives the history below the
  land; what grows is the sync's published-changes step, which stores the export oid of every
  changeset below the land as a derived value the first time. Both figures run with the test
  build's write-order checker (`SWARMOPS_TEST_ORDER_CHECK`), which every remote case runs with:
  on calls it scans the changes it has not seen made durable, and a derived value never is, so
  its cost grows with the memos a process writes. With it off the same sync takes 1.018 s
  and 0.257 s (3.96 times), and the clone's import of 3,000 commits 4.6 s with the memos and
  4.3 s without, against 62 to 78 s and 18 s with it on. The memos cost the import: in a release
  build without the checker an import of 4,000 commits took 6.281 s with them and 5.649 s
  without, about 11 % more, which the push and the sync after it save. A second sync takes 0.213 s
  ([perf.md](perf.md#m18-first-sync-after-a-clone--2026-11-08)). A 10-minute sync beside 20
  lands/s kept pace, its lag over the last minute 0.520 times its lag over the first, but on a
  host at a 1-minute load of 263 to 118, with bursts of hundreds of lands where the load stalled
  the syncer; a run on a quiet host is owed
  ([perf.md](perf.md#m18-continuous-sync-lane--2026-11-08)). *Open: G17's sync (goals.md).
  Found: the M13 design's risks; measured by M13 Task C11, v0.6.0, v0.7.0 and M18.*
- **A squash that lost its trailer lines, then edited on the remote, stops sync.** Sync
  recognises a change the remote holds by a `SwarmOps-Changeset`, `SwarmOps-Squashed-From` or
  `SwarmOps-Land-Key` line in a remote commit, or by its merging as no change. A pull request
  squashed with a message that dropped the commit bodies, whose lines someone then changed again on
  the remote before the sync, matches neither: the sync stops with `E_CONFLICT` naming the change.
  When the remote holds it, move `main` to the remote head's changeset
  (`so ref set main <id> --expect <main>`) and sync again
  ([GitHub as a remote](guides/github-remote.md#when-sync-stops)). *Documented (operations spec
  §6). Found: the M13 design's risks.*
- **A trailer line is taken as proof.** A remote commit that names a change on a `SwarmOps-` line
  makes sync drop that change without checking the commit's content; anyone who can push to the
  remote can write such a line. Every drop is listed in `dropped`, and the change stays in the
  store. *Documented (the M13 design's decision 5). Found: the M13 design.*
- **A remote whose history the import took with a loss cannot be pushed onto.** Commits fetched
  with a `--lossy` class export as new commits (above, "A history imported with a loss exports as
  new commits"), so a push onto such a branch fails with `E_REMOTE_DIVERGED` (`details.reason`
  `lossy_history`) and sends nothing. Fetch and sync work; publishing onto that branch needs git.
  *Documented (operations spec §6). Found: the M13 design's risks.*
- **The mirror doubles the space a repository takes on disk.** It is a git repository of the
  remote's history beside the store's own objects. *Unscheduled: packs only, or packs served from
  the store's objects. Found: the M13 design's risks.*
- **A credential helper that opens a window can wait for a person.** SwarmOps sets
  `GIT_TERMINAL_PROMPT=0`, which git's own prompts obey; a helper with a window of its own does
  not, and under an MCP server no one answers it. Agents' hosts use ssh keys, `--token-env` or a
  login (`auth login --gh --with-token`).
  *Documented ([GitHub as a remote](guides/github-remote.md#credentials)). Found: the M13 design's
  risks.*
- **A login whose token the remote refuses is not passed over.** An https remote that names no
  `--token-env` goes with the token of the login for its host, sent with the first request, before
  git asks a credential helper. A token that has expired or cannot see the repository can fail the
  command (`E_REMOTE_REJECTED`, `details.login_used` true) on a host where a helper holds one that
  works; what git does with a helper after such a refusal is not tested. Log in again, or log out.
  *Documented ([`auth login`](reference/commands/auth-login.md#where-the-login-is-used)). Found:
  the login's design.*
- **A remote that redirects fails when a token is sent.** A command that sends a token, a
  login's or the one `--token-env` names, follows no HTTP redirect, since git would add the
  token to what it sends the redirect's target. A repository that was renamed or moved, which
  git alone would follow, ends `E_REMOTE_REJECTED` (`details.reason` `unclassified`, the status
  in `details.stderr_tail`) until the remote's URL is the new one. *Documented
  ([`auth login`](reference/commands/auth-login.md#where-the-login-is-used)). Found: a review of
  the login.*
- **A login is for one host and port, exactly.** A login for `github.com` is not sent to
  `gist.github.com` or to another port, and a remote that names a token variable never uses a
  login, the variable set or not. *Documented
  ([`auth login`](reference/commands/auth-login.md#where-the-login-is-used)). Found: the login's
  design.*
- **A login's token is kept in plain text.** The login file holds it unencrypted, with no keyring:
  its mode (0600, in a directory made 0700) is the protection, and any process that runs as the
  same user can read it. A loose file is refused, never fixed for the user. *Documented
  ([`auth login`](reference/commands/auth-login.md#the-login-file)). Found: the login's design.*
- **A login is not checked with the provider, and a logout does not revoke.** `auth login
  --with-token` keeps whatever token stdin held, wrong or expired ones too, and `auth status` reads
  the file alone. `auth logout` removes the token from the file; it stays valid at the provider
  until it is revoked there. *Documented ([`auth login`](reference/commands/auth-login.md)). Found:
  the login's design.*
- **The device flow needs a client ID you supply, and curl.** `auth login --gh` without
  `--with-token` asks GitHub in the name of an OAuth app, and SwarmOps has registered none: no
  client ID is built in, and `SWARMOPS_GH_CLIENT_ID` must name one of an app with the device flow
  turned on (`E_INVALID_ARG`, `details.reason` `client_id_unset`, without it). Its requests are
  runs of the host's `curl` (`curl_missing` on a host without one). `--with-token` needs neither.
  *Planned: an OAuth app of SwarmOps's own, its client ID built in. Documented
  ([`auth login`](reference/commands/auth-login.md#asking-github-for-the-token)). Found: the
  login's design.*
- **The device flow has not been run against GitHub.** Its tests answer it from a stand-in for
  curl, with the answers GitHub documents; what GitHub answers to an unknown client ID in
  particular is taken as a 404 or `incorrect_client_credentials`, and anything else is reported
  as `unexpected_answer`. *Planned: one run against GitHub with an app of the maintainers', before
  a release ships it. Found: the login's design.*
- **A token that expires is refused.** An answer of the device flow that carries a refresh token
  (a GitHub App with expiring user tokens gives one) is `E_AUTH` (`details.reason`
  `expiring_token`) and nothing is kept: SwarmOps renews no token, so such a login would stop
  working within hours. Use an OAuth app, whose tokens do not expire, or `--with-token`.
  *Unscheduled. Found: the login's design.*
- **One login, for `github.com`.** `--gh` is the one provider, and its host is fixed: no flag
  names a GitHub Enterprise host, and a second login replaces the first. *Unscheduled. Found: the
  login's design.*
- **Two logins at once: the later one's file stands.** The login file is rewritten whole with no
  lock, so a login or a logout that ran between another's read and its write is lost. A rewrite
  keeps the keys and logins the build does not know, and drops comments. *Documented
  ([`auth login`](reference/commands/auth-login.md#the-login-file)). Found: the login's design.*
- **A long fetch inside an MCP call holds the agent's session.** The MCP server answers one request
  at a time, so a `fetch` or `sync` of a large remote blocks that session until git ends.
  *Unscheduled. Found: the M13 design's risks.*
- **`authors.toml` changed between a keyed commit and its retry makes a different changeset.** The
  file is read each time a changeset is signed, so a retry made after the file changed signs with
  the new address: the retry records a second changeset rather than replaying the first.
  *Documented (operations spec §5). Found: the M13 design's risks.*
- **A remote whose history holds an object git's fsck refuses cannot be fetched.** git's fsck
  checks every object a fetch receives (`fetch.fsckObjects`, `transfer.fsckObjects`) and the
  fetch's tips must reach only objects the mirror holds; an error-level finding, or a missing
  object, fails the fetch with `E_REMOTE_REJECTED` `details.reason: "bad_objects"`, nothing
  imported and no tracking ref moved, and every later fetch fails the same way until the remote's
  history changes. There is no `fsck.<id>` override and no way to skip the check. *Documented
  (the v0.6.0 design, decision 9). Found: the 2026-10-27 completeness report (A3).*
- **A damaged mirror object the import does not read is not caught.** Before it moves any
  tracking ref, a fetch reads, and checks against its id, each object of the followed branch's
  commits that the store does not hold yet. The objects only commits the store already holds
  reach, and those of the other branches and the tags, are checked by git's fsck on receive and by
  the closure check (every object is there), not by an id check: a mirror object there that holds
  other bytes stays unnoticed until a new commit of the followed branch reaches it. One that the
  import reads fails every fetch with `E_GIT_READ` (`details.reason: "corrupt"`,
  `details.object`) until `git/mirror.git` is moved aside; the next fetch makes it again.
  *Documented. Found: the 2026-10-30 completeness report (D45); narrowed by M15 Task S2.*
- **A server that cuts git's first HTTP response inside its headers looks like an empty remote.**
  git then falls back to the old "dumb" HTTP protocol, finds no refs and succeeds: the fetch reports
  no branches and prunes the mirror's tracking refs, and a clone ends with no `main`. Nothing is
  forced (a later push leases on the pruned value and fails), and the next good fetch restores
  them. *Unscheduled. Found: M13 Task C10.*
- **Tested on Linux only.** The remote suites ran with git 2.43.0 on x86_64 Linux; the weekly run
  adds git 2.39.5 and 2.56.0 once its host has curl's headers. macOS and Windows, and git for
  Windows' `http-backend`, are M12's. *Target: M12.*

## Workspaces

- **A power cut can leave a workspace's files torn.** Materialised files are not synced: the store
  holds them durably, and `workspace.json`, the registry and the intent records are synced. After a
  power cut a file written just before it can be torn; `ws status` shows it as an edit, and
  `ws discard <path>` restores it from the head. An update with edits records them in the store,
  synced, before it moves any file: after a power cut they are held by the snapshot's id (the
  update's `snapshot`, or `.swarmws/snapshot.json`). *Documented (the M5 design's decision 4).
  Found: M5 design.*
- **A checked land takes two lock passes.** `ws land --check` commits the rebased changeset, runs
  the check outside the lock, then publishes only if the target has not moved: on a busy target a
  check of minutes may rebase and run again until `--max-attempts` (`E_CAS_RETRY_EXHAUSTED`,
  retryable), and each lost race leaves one unlanded changeset in the journal. `--mode merge` with
  `--check` lands onto a moved target, a weaker promise. Checked lands are not measured yet.
  *Documented (the M5 design's decision 1). Found: M5 design, risk R1.*
- **`ws:<name>` is a label, not a revision.** No read resolves it: it is only the `to` label of
  `ws diff`'s result. A read takes the workspace's head by its id, which `ws info` gives, and
  never sees edits that are not committed; `ws status` and `ws diff` show them. *Unscheduled.
  Found: M5 design, decision 5; the 2026-10-27 completeness report.*
- **No agent transcripts.** A changeset records its `agent` and `run_id`, not the session or the
  prompts that made it; a transcript stays wherever the agent's tool keeps it. *Unscheduled.
  Found: the 2026-10-27 completeness report.*
- **Names that differ only in Unicode normalisation (NFC and NFD) are two paths.** The case check
  of a case-insensitive volume folds ASCII only, and a volume that normalises names, such as
  macOS's, can make two paths of the tree one file. *Target: M12. Found: M5 design.*
- **On Windows, a timed-out check kills the check's process only.** On Unix the check runs in a
  process group of its own and a timeout kills the group; Windows has no such group kill here, so
  the check's children may outlive it. Windows is not built yet. *Target: M12. Found: M5 design,
  risk R5.*
- **Claude Code does not remove a subagent's workspace.** When a subagent or a workflow agent
  finishes, Claude Code keeps its worktree and runs no `WorktreeRemove`, so the workspaces its hook
  made stay until `so ws delete`; `so ws list --check` lists them. *Documented (Claude Code's hooks
  reference, read 2026-10-22). Found: M5 Task W9.*
- **A failed bootstrap is not run again.** When the repository's bootstrap command fails, the hook
  fails and Claude Code may retry it: the retry finds the workspace (`created: false`) and returns
  its path without running the bootstrap. *Documented. Found: M5 Task W9 review.*
- **Rough edges the reviews left.** A `ws land` cut while it publishes and run again can answer
  `E_NOTHING_TO_LAND`, or `E_CAS_RETRY_EXHAUSTED` with a smaller `--max-attempts`, though the land
  is durable and the workspace stands on it; a cut unchecked land run again with `--check` replays
  the unchecked land; a `ws land -m` cut inside its own commit asks for `ws commit` first; the
  `timeout_s` of `.swarmops/workspaces.json`'s `check` is not read by `ws land --check` (the
  request's, 900 s by default, applies), and a `--check-timeout` too large for the clock aborts
  the command;
  `blob get` takes `--max-bytes 0` as one blob, and caps neither the ids nor the bytes it holds.
  A `ws land -m` cut after the store's land and run again after further edits replays the land
  only while the operation that made the workspace's head is among the journal's newest 10,000;
  past them it lands the head without the edits under the key and can answer `E_INVALID_ARG`.
  *Unscheduled. Found: M5 Tasks W3, W7 and W10 reviews; M19-9's fix review.*
- **An older sparse workspace lacks the ignore files above its prefixes.** A sparse workspace
  holds the `.gitignore` and `.swarmignore` files of the directories above its prefixes, so its
  walk ignores what a workspace of the whole tree does. One made before that, or an ignore file
  the base gained after the workspace was made (`ws rebase` and `ws land` add no prefix), is not
  on disk: `ws commit` and `ws land` refuse build output outside the prefixes that only such a
  file names (`E_WS_OUTSIDE_PREFIXES`), and following the hint writes the ignore file with the
  path. A directory off the prefixes whose contents alone are ignored (`build/` holding only
  `*.o`) is still refused as `build`; after the hint, nothing under it is committed.
  *Documented (the M15 design §5a). Found: M15 Task S4b; narrowed by M15 Task S4b3.*
- **A new path materialises only when it is on disk with a parent.** A commit no longer widens the
  prefixes; `ws materialize` does, and takes a path the tree lacks only when it is on disk and its
  parent is the root, a directory of the tree or a directory above a prefix: only the ignore files
  above it that the workspace lacks are written, and the next commit stores it. A path absent from
  disk (a typo) or without such a parent (`nope/deeper/x` where the tree has no `nope`) is
  `E_PATH_NOT_FOUND`: materialise its topmost new directory instead, the path the refusal's hint
  names. *Documented (the M15 design §5a). Found: M15 Task S4b; narrowed by M15 Task S4b3.*
- **A `.worktreeinclude` copy off the prefixes can block a sparse workspace.** A new workspace
  gets the copies (`.env` and the like, which the tree does not hold) at their paths whatever its
  prefixes. One an ignore file of the tree names (the root `.gitignore` naming `.env`), at the
  root or in a directory above a prefix, is ignored, as in a workspace of the whole tree. Any
  other copy outside the prefixes is an edit outside them: `ws commit`, `ws land`,
  `ws delete --rescue` and the `worktree-remove` hook refuse it (`E_WS_OUTSIDE_PREFIXES`), the
  directory and its edits kept. A copy inside another directory is refused as that directory
  whatever the ignore files say (`config` for `config/master.key`, when the tree has `config/`):
  `ws materialize config` clears it, and an ignore file naming the copy keeps it out of the
  commit. For a copy no ignore file names, following the hint makes the next commit store it,
  which may be a secret, in the store for good ([`gc` collects no
  object](#verification-and-repair)): delete the copy or name it in an ignore file first. Then
  run `ws delete --rescue <name>` for a workspace the hook could not remove.
  *Documented (the M15 design §5a). Found: M15 Task S4b review; narrowed by M15 Tasks S4b2 and
  S4b3.*
- **A tree path outside the prefixes the agent wrote first loops the hints.** When the agent
  writes a file at a path the tree holds outside the prefixes, or at an ignore file above them
  the workspace does not hold yet, the refusal's hint `ws materialize <path>` is `E_WS_DIRTY`,
  whose hint (`ws commit`, `ws discard`) is refused again. Move the file aside, materialise the
  path, then put the edit back. No command drops a prefix with nothing to write (a deleted
  copy's `.env`); it stays and does no harm. *Unscheduled (the M15 design §5a leaves it out of
  scope). Found: M15 Task S4b3 design.*
- **An older binary drops the edits the tree check refuses.** A build without the tree check does
  not compare a sparse workspace's tree with the disk: in a workspace whose ignore files above the
  prefixes are on disk (every sparse workspace this release makes), its `ws commit`, `ws land` and
  `ws delete --rescue` leave out, without refusing, an edit to a tree path outside the prefixes
  that an ignore file names and an edit under an ignore file the base gained above the prefixes.
  Use this release's binary on such workspaces. *Documented (the M15 design §5a). Found: M15 Task
  S4b3 design review.*
- **A plain `ws delete` drops the edits outside a sparse workspace's prefixes.** Without
  `--rescue`, `ws delete` refuses an edit under the prefixes (`E_WS_DIRTY`), but an edit outside
  them, which `ws delete --rescue` refuses, goes with the directory. *Unscheduled (the M15 design
  §5a leaves it out of scope). Found: M15 Task S4b3 review.*
- **A command that scans a sparse workspace can fail on the tree check.** `ws status`, `ws diff`,
  `ws discard`, `ws rebase` and a plain `ws delete` scan the workspace as a commit does, the tree
  check included, though they refuse nothing it finds: an lstat error on a tree path off the
  prefixes fails them with `E_IO`, and leaves out the `status_after` page other commands attach.
  *Unscheduled. Found: M15 Task S4b3 review.*
- **Sparse workspaces' latencies are not measured yet.** G9's whole-tree cases ran last in
  v0.6.0. Since M19, `just perf` times a sparse create of 10,000 files from a 1,000,000-file
  tree, its status, a 1-file commit and the update, the status of 500,000 files, 50 creates at
  once and an update across 1,000 lands; they have run only on a loaded host, which gives no
  verdict ([perf.md](perf.md#m19-8--2026-11-08-not-measured-the-host-was-never-quiet)).
  *Deferred to a quiet window. Found: the 2026-10-27 completeness report (A28); narrowed: M19-8.*
- **The reserved name is matched in ASCII case, and only Linux runs the refusal.** A component is
  `.swarmws` when it equals that name with ASCII letters folded; other letters are not folded, so
  `.ſwarmws` (U+017F, which a case-insensitive volume of macOS or Windows may fold to `s`) is
  written. The refusal's tests run on Linux: macOS and Windows are M12's. *Target: M12. Found:
  the 2026-10-30 completeness report (E38); M15 Task S4a review.*
- **A workspace written by an older build is checked only so far.** A `workspace.json` without
  `base_op` (written before 0.11, or rewritten by an older binary, which drops the field) is
  stale only when an operation that moved the target to the base is among the journal's newest
  10,000; past them, it is not refused. So is a base whose move was past the newest 10,000
  operations when `ws create`, `ws rebase` or `ws land` recorded it. `ws rebase` leaves the
  pending record of a land cut short that it cannot place, and answers "run it again first": the
  journal names the land's changeset and the target's history is longer than the last 10,000
  commits, which do not hold it, or the operation that made the record's head is not among the
  journal's newest 10,000. `ws delete <name> --rescue` is the way out when both refuse.
  *Unscheduled. Found: M15 Task S4c; narrowed: M19-2.*
- **An update whose chain conflicts leaves the workspace rebasing.** `ws rebase` snapshots edits
  on disk before it updates (the M19 design §4) and carries those that apply; one whose chain
  conflicts with the new head still leaves the workspace rebasing, with markers in the files and
  the snapshot recorded, until `ws resolve` and `ws rebase --continue`, or `ws rebase --abort`.
  The kill sweep of `ws land -m` runs 10 kills per format in `just check`; its 500 kills per
  format are in the slow suite and have not run whole yet. *Unscheduled. Found: the 2026-10-27
  completeness report (B3); M15 Task S4c; narrowed: M19-3, M19-9.*
- **An edit at a conflicting path is held only by the snapshot.** When the chain conflicts, the
  markers overwrite that file; the snapshot holds the edit, `--continue` returns it as `kept`,
  `--abort` restores the head's file. *Documented. Found: M19-3.*
- **An update with edits leaves unlanded changesets.** Each `ws rebase` with edits records a
  snapshot and, when edits carry, a second changeset on the new head; neither is on a ref, and
  `gc` never removes a changeset, as with `ws commit`. *Documented (the M19 design, risk R6).
  Found: M19 design.*
- **Snapshots are taken on demand and by an update only.** `ws snapshot` and `ws rebase` record a
  workspace's edits by id; `ws status` and `ws diff` take none. A snapshot has no revision name
  (`ws info` gives the latest id), and there is no list of earlier snapshots and no restore from
  one. *Unscheduled (the M19 design, decision D4). Found: the 2026-10-27 completeness report (B1,
  D22).*
- **An older binary reads an update's carried edits as committed.** Workspace records stay
  format 1 with new fields. An older binary ignores `base_op`, the pending record's snapshot
  fields and `.swarmws/snapshot.json`, and drops `base_op` when it rewrites `workspace.json`. If
  it finds an update's materialisation record that stands for the new head, it takes the carried
  edits' changeset as the workspace's files: its next status shows those edits as committed in
  no changeset. Use this release's binary on workspaces it updated. *Documented (the M19 design,
  decision D3). Found: M19 design.*
- **The land's walk names `.` when it fails.** Since M19 a scan that cannot read a directory names
  it in `E_IO`'s `details.file`; the walk `ws land` makes of the disk outside a sparse
  workspace's prefixes still names `.`. A directory that becomes a file while the walk reads it
  is `E_IO` naming it, not walked again as a file or link that changes kind is.
  *Unscheduled. Found: M19-7 review.*
- **The OpenCode adapter is the commands only.** `ws hook opencode-create`, `opencode-remove` and
  `opencode-list` are what an OpenCode plugin calls to make and remove an agent's workspace; the
  plugin itself, which OpenCode loads, is not part of SwarmOps. Of the other agent hosts whose
  public documentation was read on 2026-11-08, none makes or removes an agent's directory through
  a hook; two were inconclusive and two not examined. *Unscheduled. Found: M19-D, M19-DA.*
- **A target that gains a reserved path after the check is not refused.** `ws land` and `ws rebase`
  check the target's paths for names the files cannot hold (`E_WS_UNPORTABLE`) before the store
  call. A target that gains a path with a component named `.swarmws` between that check and the
  store's call is landed or rebased onto, and the materialisation then refuses it with the pending
  record kept. After the store's rebase (`ws rebase`, `ws rebase --continue`, the rebase step of
  `ws land --check`) a re-run is refused the same way while the target holds the path, and rebases
  again once it does not. After the store's land (`ws land`, the land step of `ws land --check`) a
  re-run depends on the target. While it holds the landed changeset, which holds the path for good,
  `ws land` replays it and is refused again, even after the target drops the path, and `ws rebase`
  answers `E_INVALID_ARG`; the way out is `ws delete <name> --rescue`: the workspace's commits stay
  in the store. A target moved back below the landed changeset but not off the workspace's base has
  left the land: `ws land` lands it anew and `ws rebase` takes the record over, unless the target
  still holds the path (moved back to the commit that added it), when both answer `E_WS_UNPORTABLE`
  before the store lands or rebases anything, until the target drops it. A target moved back off the
  base makes `ws land` answer `E_WS_STALE`, and `ws rebase` takes the record over. The same window
  lets a case collision through that the target creates after the check. *Unscheduled (the window is
  the time between two calls of one command). Found: M15 Task S4c review.*
- **A workspace's reads still follow links.** Since M16 the tree's writes go from the workspace's
  root without following a link below it, and a component replaced after the check is
  `E_WS_DIRTY`. The reads (the check before a write, `ws status`, `ws diff`, a commit's scan) go by
  full path: a directory swapped for a link while they run is read through it. A read never
  writes, and the writes after it refuse the link, so nothing outside the workspace changes; the
  check can count the outside files as edits and refuse. *Unscheduled (the M16 design §1). Found:
  the 2026-11-01 completeness report (F8).*
- **A write refused at a swapped link blocks the workspace until it is moved aside.** When an
  update's write finds a directory or file below the root swapped meanwhile, it refuses with
  `E_WS_DIRTY` naming that path, and its materialisation record stays. Every command that opens
  the workspace finishes that record first, `ws status` and `ws discard` included, so each
  answers the same `E_WS_DIRTY` until the path is moved aside; then the next command finishes
  the update ([troubleshooting](troubleshooting.md#e_ws_dirty)). *Documented. Found: the M16
  review (issue #26).*
- **Other targets than Unix write a workspace's tree by full path.** The writes that refuse a
  swapped link use the Unix calls that open from a directory without following links. On Windows
  and the other targets the tree is written by full path after the check, as before M16: a
  directory swapped for a link between the check and the write is written through, not refused.
  Windows is not built yet. *Target: M12. Found: the 2026-11-01 completeness report (F7).*
- **The check log is written by full path.** `ws land --check` writes its log to
  `.swarmws/checks/<attempt>.log` by full path, as the other `.swarmws` records are written: a
  `.swarmws` swapped for a link is written through. The tree's files are not, nor the volume probe
  of `ws create`, whose writes start at the workspace's root and refuse such a `.swarmws`
  (`E_WS_DIRTY`). *Unscheduled (the M16 design §1). Found: M16 Task S1; the probe, the M16 review
  (issue #26).*
- **A hold record records; it guards nothing.** Since M21 each workspace mutation that succeeds
  writes `workspaces/hold/<name>.json` beside the registry: the identity that made it, when, and
  the commits not landed yet. It is not synced, and a failed write is a warning: after a power cut
  or a full disk it can be missing or torn, which reads as unknown until the next mutation writes
  it again. Two identities can still work in one workspace, and the record names the last; a
  second holder is not refused and an expired one is not reclaimed. Only a mutation renews it: an
  agent that only runs `ws status` and `ws diff` keeps the time of its last change. *Unscheduled
  (decision D21 of the M21 design, §10). Found: the M21 design §10.4.*

## Checks and delivery

What SwarmOps does not do for a repository's checks today. Each item is planned; of the work, the
check file with its stages, `check list` and `check run` are built
([roadmap](roadmap.md#checks-and-delivery)).

- **One command per checked land.** `ws land --check` runs one argv: the command after `--`, else
  `check.argv` of `.swarmops/workspaces.json`. `check run` runs a stage's checks of
  `.swarmops/checks.toml`, but the land does not: a tree that holds both files gives `check list`
  and `check run` the check file's checks and `ws land --check` the other file's command, and a
  land is gated by that one command alone. *Target: M31-10. Found: requirement CD-E20.*
- **A process that leaves a check's group outlives it.** `check run` kills a check's process
  group at once (SIGKILL) past its timeout or on a signal, and once the check has exited and its
  output has ended, whatever it left running in the group; `swarmops mcp` stops its
  `check_run` the same way on SIGINT, SIGTERM or SIGHUP before it exits. A process the check
  started in a group or session of its own keeps running, and so does the running check when
  `swarmops` or `swarmops mcp` is killed with SIGKILL, which it cannot catch. There is no grace
  before the kill, and the outcome does not name a process that left. *Target: M31-9. Found: the
  M31 plan; the M31-1 review.*
- **A check is told no changed paths, but in a shadow run.** `SWARMOPS_CHECK_CHANGED` is set and
  empty: `check run` makes a plan only with `--shadow`, which writes the paths it knows to the
  run's `changed` file and names it there, so a check of any other run takes the whole tree as
  changed. *Target: M31-10. Found: the M31 plan.*
- **A shadow run only records what a plan would do.** `check run --shadow` runs every check and
  counts the misses in `check runs --selection`; no run skips a check because of a plan, and the
  count is read from run lines, which are unsynced diagnostics. A sparse workspace that lacks a
  check's directory counts a miss it did not earn. *Target: M31-10, M33-1. Found: the M31 plan.*
- **A check's outputs, summary and artifacts are read by nothing.** `check run` gives each check
  the paths `SWARMOPS_CHECK_OUTPUTS`, `SWARMOPS_CHECK_SUMMARY` and `SWARMOPS_CHECK_ARTIFACTS`;
  what a check writes there changes no answer yet. *Target: M31-6, M31-18, M36-3. Found: the M31
  plan.*
- **Findings last as long as their run.** A check's findings are in `check run`'s result and in
  its run's `run.json` alone, of which the newest 20 runs are kept; nothing keeps them beside the
  store, and nothing reads them beside the lines a change touched. *Target: M36, M36-11. Found:
  the M31 plan.*
- **A report is read only after its check, and not after a stop.** A cancelled check's report
  file and declared reports are not read, and a declared report whose file system's clock is
  more than a second behind the wall clock can read as `stale`. *Unscheduled. Found: the M31
  plan.*
- **JUnit and SARIF are read in part.** A JUnit case gives a path only from its `file` and `line`
  attributes, never from its failure's text; of a SARIF result only the first location is read,
  `uriBaseId` is not resolved, a path outside the check's directory is left out, and a rule's own
  level is not looked up. *Unscheduled. Found: the M31 plan.*
- **Two runs of one directory are not kept apart.** `check run --dir` takes no lock on the
  directory: two runs at once run their checks side by side, each with a run directory of its
  own, but for the checks of one exclusive group, of which only one runs on a host at a time. The
  workspace form holds the workspace's lock. *Unscheduled. Found: the M31 plan.*
- **A host group stays held while a process of a killed runner's check lives.** With a host
  group, the group stays held while a process of a check whose runner was killed still holds the
  lock's descriptor; another check of the group waits, and its wait runs out as `not_started:
  group`. A runner that lives lets the group go once the check's process group is killed, and a
  process the check left behind on purpose does not hold it. Nothing names the process that holds
  the lock. *Target: M31-9. Found: the M31 plan.*
- **Run lines are kept on the host that ran the check.** `check run` appends them in the
  workspace's state, beside a directory's runs (removed with them once that directory is gone),
  or where the caller says; none is kept beside a store, and `ws land --check` and the queue's
  runner, which do not go through `check run`, leave none. *Target: M31-10, M33-1, M34. Found:
  the M31 plan.*
- **Peak memory is sampled, on Linux only.** A run line's `peak_rss_kib` is the largest sum of
  the check's process group's resident memory seen once a second: a spike between two samples
  and a process that left the group are missed, and the key is omitted on other hosts and for a
  check over within 100 ms. *Target: M31-22, M34. Found: the M31 plan.*
- **`check runs` reads both files whole for each page.** A page of run lines streams
  `run-lines.1.jsonl` and `run-lines.jsonl` from their starts, at most 128 MiB together, whatever
  the cursor: there is no index, and the time a page takes on full files is not measured.
  *Target: M33-1. Found: the M31 plan.*
- **A run's logs last as long as its run directory.** A host keeps the newest 20 runs of a
  directory or a workspace; the run lines outlast them, so `check log --failed --run RUN
  --run-lines DIR` answers `run_gone` for an older run its lines still name, with the names of
  what failed and no log. Of a run that still runs, `check log --failed` knows no failed check
  until the run's record is written at its end. *Target: M36-1. Found: the M31 plan.*
- **This repository's CI leaves its run lines on the runner.** The `check` job of `ci.yml` starts
  the gate with `check run --dir . --stage before-land` from the 0.13.0 release, pinned by its
  archive's SHA-256 and the commit its tag names (CD-D18); the run lines it writes stay in the
  checkout's state on the runner until `SWARMOPS_CHECK_RUN_LINES_DIR` names a directory of the
  operator's there. *Target: M31-11. Found: the switch, 2026-11-23.*
- **`check list` refuses some `workspaces.json` files that `ws land --check` runs.** It holds
  `check.argv` and `check.timeout_s` to version 1's rules, which the land does not read: a
  `check.timeout_s` of 0 or past 86,400, an empty program, or an argv past 1,024 strings is
  `E_CHECK_FILE` to `check list`, while the land accepts the file and runs the argv under its own
  `--check-timeout`. The `timeout_s` that `check list` gives the check `default` is not the one
  the land uses. *Target: M31-10. Found: the M30-1 review.*
- **A check's definition digest can change.** `check list` gives each check the digest of its
  definition by a provisional recipe, outside the hash contract: a later release may give the
  same definition another digest, so digests compare only between builds of one release.
  *Target: M32. Found: the M30 plan.*
- **A check result is not recorded.** A checked land's result is in the command's envelope and
  nowhere in the store: no record says which tree passed which check, so no gate and no later
  land can read it. *Target: M7, M32. Found: requirement CD-E20.*
- **A check result's recorder is self-asserted on the store's host.** `check record` takes the
  recorder's identity from `--as` or `SWARMOPS_AGENT`, and anyone with the store's files can append
  facts, so the access file's `check` grant ("counts only if granted") defends only the records
  that arrive through `serve` with the recorder's own key. The record's `origin` (`local` today)
  lets a later gate count only `serve` records. *Target: M34-3, M37-6. Found: the M32-8 plan.*
- **A recorder granted a required check can admit its own change.** The landing gate counts every
  record its recorder is granted: one granted a required check can record `passed` for its own
  change's tree and land it, and, since the latest final result wins, can overturn another
  recorder's `failed` by recording a pass after it. On the store's host identities are
  self-asserted, so there the gate guides agents and does not defend against them. Grant required
  checks only to CI jobs, or to `serve` identities you trust
  ([The landing gate](operate/serve-over-ssh.md#the-landing-gate)). *Documented (the M7-C2
  review).*
- **A check record's id need not be unique.** The id of a record is a hash of its content, its
  time in whole seconds included, and the same content can be recorded again after another
  result (passed, failed, passed again). Two such records written in the same second have the
  same id, so an id names a record's content and not one record; journal order, not the id, says
  which is later, and a reader that keeps records by id keeps one of the two. *Found: the M32-2
  review.*
- **Every land's push starts a run on GitHub, even for an unchanged tree.** Where the checks run
  on GitHub (topology 2), a pushed commit is checked again although the same tree already passed,
  because nothing keys a result by tree (issue #43). *Target: M32. Found: requirement CD-E20.*
- **No runner, schedule or trigger.** SwarmOps starts a check only inside `ws land --check` or
  `check run`, on the caller's host. Nothing starts one after a land, on a tag, on a schedule or on
  another host. *Target: M33, M34. Found: requirement CD-E20.*
- **No secrets handling.** A check of `ws land --check` gets the environment of the process that
  runs it; one of `check run`, a short fixed list of it and what `--pass` names. SwarmOps neither
  stores a secret for a check, nor scopes one, nor masks one in output.
  *Target: M35. Found: requirement CD-E20.*
- **No logs or artifacts kept.** A check's output comes back as the tails in the envelope and as
  a log file on the host it ran on (`.swarmws/checks/` for `ws land --check`; a run's directory,
  of which the newest 20 are kept, for `check run`), and the files a check makes stay there.
  Nothing is kept beside the store, by digest or for a set time, and a log is read on its own
  host only. *Target: M36. Found: requirement CD-E20.*
- **A land's results are judged once per attempt.** The landing gate judges the tree a land
  would publish on the results recorded for it, outside the store's lock, then the land publishes
  exactly that changeset or makes another attempt, judged again. A grant taken away from the
  recorder of a result, or a result recorded afterwards, between the judgement and the publish
  is not seen: the land lands on the results as they were when it was judged. *Found: the M7-C2
  plan.*
- **No one bypasses the landing gate yet.** On a target `rules.toml` marks, only `land`,
  `revert` and the queue's publish move the target, each judged; every other writer
  (`land-group`, `ref set`, `ref txn`, `ref delete`, `commit --advance`, `git import`, `op undo`,
  a push through `serve`, a sync into a store whose `rules.toml` marks `main`, which is refused at
  its start, before any fetch, even when it has nothing to move, a clone) is refused
  (`checks_required`), whoever asks. Until bypass by grant, moving a marked target any other way
  means editing `rules.toml` on the store's host. *Target: M37-4. Found: the M7-C2 plan.*
- **The queue asks for no check onto a marked target.** On a target `rules.toml` marks, the
  queue runs no check and asks for none: it prepares each entry's attempt (`candidate` and `tree`
  in `queue status`) and lands it once the results recorded by other means (`check record
  --tree`) pass. Whoever enqueued it, or a CI job, must check the attempt and record its results;
  an attempt prepared again after the target moved needs its own. *Target: M22-C2. Found: the
  M22-C3 plan.*
- **A marked queue's publish that its own judgement refuses also drops its removal.** The queue's
  publish onto a marked target judges the tip's tree again; when that judgement is pending or
  failed (a result expired or recorded since the round judged it), the publish fails as a whole,
  so the failed entry it would also remove stays until the next round. *Found: the M7-C2 plan.*
- **A result recorded during a marked queue's publish is not seen by it.** The queue's publish
  admits the tip's tree on the results recorded for it, outside the store's lock, then takes the
  lock and publishes. A `failed` result, or a grant taken away, between that admission and the
  lock is not seen: the same window as `swarmops land`'s, between its judgement and its publish.
  *Found: the M22-C3 review.*
- **Only the tip of a marked queue's chain is judged at its publish.** A round judges every tree
  of the chain, then publishes its passed prefix in one frame; the publish judges again only the
  tip's tree, the last one the prefix lands. The entries before it land on the judgement made
  when the round was planned: a result recorded for one of their trees between that judgement
  and the publish is not seen. The tip's tree holds their changes too, and its own required
  results passed at the publish. Where each change must be judged at its own publish, enqueue one
  at a time and wait for it (`swarmops queue wait`) before the next, or land each change with
  `swarmops land`. *Found: the M22-C3 review.*
- **The queue removes an entry that changes a required check's definition.** On a marked target
  whose rule refuses definition changes, an attempt whose tree changes a required check's
  definition, or defines one the target's check file does not, can never land, so the queue
  removes its entry (`check_failed`, the check named) rather than leaving it to wait. Entries
  stacked behind it in the same chain hold its change too and are judged again once it has
  gone. Land the check file first, while `rules.toml` does not require the check. *Found: the
  M22-C3 plan.*

## Git's verbs on the command line

- **A git verb's help and usage errors are the target command's.** `so status` is read as
  `so ws status` before it is parsed, so `so status --help` prints `ws status`'s help, a usage
  error names `ws status` and the envelope's `op` is `ws_status`; the same holds for every git
  verb that runs ([Coming from git](reference/coming-from-git.md)). No git verb is a command of
  its own in `--help` or in the CLI reference. *Documented (the git-familiar command design, §1
  and §9 D-2). Found: that design.*
- **`so clone` makes no working tree.** `so clone URL DIR` makes a store, as `git clone --bare`
  does; the files come with `so ws create NAME`. A working tree in the same step would be a new
  flag (`--ws NAME`), never a new meaning of `so clone URL DIR`, and `so clone URL` without a
  directory is refused with a hint. *Unscheduled (the git-familiar command design, §9 D-3 and
  D-6). Found: that design.*
- **No `HEAD`, `^`, `A..B`.** A revision is `main`, a ref name, an id prefix, `~N` or `NAME@{N}`.
  git's `HEAD`, `^`, `A..B`, `A...B` and `@{upstream}` are not read: a store has no HEAD of its
  own, and history follows first parents. A range is `so ancestry FROM TO`. *Documented (the
  git-familiar command design, §8). Found: that design.*
- **`so restore` deletes a file never committed.** `so restore PATH...` is `so ws discard
  PATH...`, which drops the named paths' edits, new files included; `git restore` leaves an
  untracked file where it is. The file is not kept anywhere: copy it first, or record it with
  `so ws snapshot`. *Documented (the git-familiar command design, §2). Found: that design's
  review.*
- **`so log` and `so push` start from `main`, not the workspace.** Inside a workspace `so log`
  lists `main`'s history and `so push` sends `main`, where git reads the checked-out branch. A
  workspace's own commits are `so log ID` with the head `so ws info` gives, and they reach `main`
  by `so ws land`. *Documented (the git-familiar command design, §2). Found: that design's
  review.*
- **Paths are read from the workspace's root.** `so status PATH`, `so restore PATH...`,
  `so commit -m MSG PATH...` and `so diff --path PATH` read a path from the workspace's root; git
  reads it from the working directory. Below the root such a line is refused, exit 2, with the
  root-relative form in the hint, and no file changes; a line without a path runs anywhere in the
  workspace. Reading paths from the working directory is a candidate for later. *Unscheduled (the
  git-familiar command design, §3). Found: that design's review.*

## Platforms

- **macOS: Apple silicon only, from 0.12.0 on, and outside CI.** The workspace builds and its
  test suite passes on macOS (aarch64, APFS), the installer takes an Apple silicon Mac, and the
  release workflow builds, smoke-runs and packs `aarch64-apple-darwin` on the maintainers' Mac.
  0.12.0 is the first release with that archive: 0.11.0 and older hold Linux archives only, so
  the installer has nothing to install from them on a Mac. Every release now waits on that
  Mac's self-hosted runner, labelled `macos-local`, and none is published without it.
  No workflow runs `just check` on macOS, which is M12's exit criterion. The binaries are built
  for macOS 11 or newer and were run on macOS 27 only. There is no build for an Intel Mac
  (`x86_64-apple-darwin`): the installer refuses one. The binaries carry the linker's ad-hoc
  signature, no Developer ID signature and no notarization. No `.deb`, `.rpm` or Homebrew formula
  is made for macOS. *Target: M12. Found: the macOS install work.*
- **Directory fsync failures are assumed fail-stop.** On ext4 with a journal, XFS and btrfs a
  failed directory fsync makes every later sync fail until the filesystem is mounted again, so a
  later sync that succeeds covers the entries made before it (storage spec §2 rule 5). ext4
  without a journal, ext2, FUSE and network filesystems do not behave this way and are not
  supported. Since M6 a store is refused unless `statfs` names ext2/3/4, XFS, btrfs, tmpfs, ZFS,
  F2FS or overlayfs (`E_UNSUPPORTED_FS`), which keeps FUSE and network mounts out, but ext2 and
  ext4 without a journal share ext4's magic and pass. *Documented. Found: the 2026-10-16 code
  review; narrowed by M6.*
- **btrfs and a resumed `init`.** Resuming an interrupted `init` relies on ext4's and XFS's
  ordered journal to make the crashed attempt's directories durable; on btrfs they might not be
  (recoverable by creating the store again). *Unscheduled. Found: M1 Task 3.*
- **How a store path resolves.** A `..` after an existing file is taken lexically, and a
  dangling symlink is followed (both documented on the resolver). *Unscheduled. Found: M1
  Task 3.*
- **The umask still decides some of a store's modes.** A store makes its own files readable and
  writable by their owner only (mode `0600`) and its own directories with mode `0700`, whatever
  the umask. Made without a mode, so the umask decides theirs: the write queue's directory
  `meta/queue/`, the maintenance lease `meta/maint.lock`, the `health/` directory and its
  records, and the whole `git/` tree (`git/serve.git` with its config, objects, refs, info and
  hooks, `git/serve-hooks`, `git/serve-cache`, `git/serve-split`, `git/serve.state`,
  `git/SERVE` and `git/serve.lock`; `755` and `644` under a umask of `022`). A store made by 0.11
  or earlier keeps the modes it was made with: its directories, journal, index and `meta/lock`
  followed the umask then (`chmod -R go-rwx <store>` narrows them). *Unscheduled. Found: the pilot pre-flight (issue #15);
  left by its fix.*
- **No default store location.** A store is found by `--repo`, `SWARMOPS_REPO`, or, since M5, the
  nearest `.swarmws/workspace.json` above the working directory; `init` needs its directory, and
  `~/.local/state/swarmops/repos/<name>/` is only the convention the README follows.
  *Unscheduled. Found: M1 Task 5; umbrella spec §4; M1.5 final review.*
- **No migration between pre-release formats.** A store made before a format change may be
  refused afterwards and need creating again; it happened once during M1. A FORMAT 1 or 2 store
  moves to FORMAT 3 with `swarmops upgrade` (M6, M20). *Documented (the versioning policy, before 1.0).*
- **The release binaries print an `ld.so` line on glibc 2.34 to 2.38.** On glibc 2.34 to 2.38 hosts
  (Ubuntu 22.04, Debian 12, RHEL 9) every start of the release `swarmops` and `so` binaries prints
  one `ld.so` line on stderr, `weak version 'GLIBC_2.39' not found (required by …)`; exit codes,
  stdout envelopes and the MCP protocol are unaffected, and on glibc 2.39 nothing is printed.
  *Unscheduled: a build against an older glibc, or a static build, would remove it. Found: the
  2026-10-20 review of the aarch64 release build.*
- **Packages are unsigned and come from no repository.** Each release's `.deb` and `.rpm` carry
  no signature of their own (`SHA256SUMS` checks them), and no apt or dnf repository serves
  them, so `apt upgrade` and `dnf upgrade` do not see a new release: install the next release's
  package ([install and upgrade](operate/install-and-upgrade.md#install-from-a-deb-or-rpm-package)).
  *Unscheduled: signing needs a key the maintainers hold. Found: the 2026-10-29 ops wave's review
  (issue #24).*

## Updating the program

- **Only the latest release is looked at.** A build that updates itself asks GitHub for the
  latest release, and that release for the mark of the build's own minor line
  (`auto-update-from-<major>.<minor>`), and for nothing else. Where the latest release holds no
  such mark, builds of that line install nothing unasked: not that release, and not an earlier
  one that did hold their mark and that they missed, a patch release with a fix among them. A
  line the maintainers withheld a release from stays behind for good, since every later release
  crosses the same change: its builds say once, at a terminal, that the release is out, and
  stay as they are until `so update` is run there. *Documented
  ([`update`](reference/commands/update.md#in-the-background)). Found: the update design's
  review.*
- **A release's marks are uploaded by hand, after it is published.** The maintainers run
  `just release-marks` once they have checked a release ([RELEASE.md](../RELEASE.md#checklist),
  step 9). Until then, and for good when the step is forgotten, the release is announced and
  not installed, and no check fails over it. *Unscheduled. Found: the update design's review.*
- **What is withheld is what the changelog's headings say.** A release is kept from automatic
  update only by a group heading that says `no automatic update`, which the maintainers write
  for a release that changes what stores older builds can open, or that needs a step by hand.
  A release with a `(breaking)` group and no such heading is installed unasked, and a script
  that relied on what it changed meets the change at its next run; the line an update prints
  links the release's notes. *Documented ([RELEASE.md](../RELEASE.md#checklist), step 4). Found:
  the update design's review.*
- **`update` itself has not been run against GitHub.** Its tests answer its requests from
  stand-ins on the testing host. GitHub was asked by hand what the command asks, on 2026-11-18,
  with the three `curl -sI` lines of [RELEASE.md](../RELEASE.md#not-there-yet), and answered as
  the command needs: a HEAD request for `releases/latest` got a 302 whose address curl reports
  (`%{redirect_url}`) as `https://github.com/KeiaiLab/SwarmOps/releases/tag/v0.11.0`; the
  file `releases/download/v0.11.0/SHA256SUMS`, which that release holds, got 302; and
  `releases/download/v0.11.0/auto-update-from-0.11`, which it does not hold, got 404. One
  answer is still assumed: that a release takes a file of one line as a mark. *Planned: that
  one shows at the first `just release-marks X.Y.Z --upload`, which fails when the release does
  not list the file afterwards. Found: the update design's review.*
- **Releases up to 0.11.0 hold no `update`.** 0.12.0 is the first release that holds the
  command. 0.11.0 and every release before it have no `update` command, read no receipt and
  never update themselves: they are moved by the installer run again, or by their package. An
  install of 0.11.0 gets automatic update with the first later release the installer puts
  there, not before. *Documented ([Install](guides/install.md#how-do-i-update)). Found: the
  update design.*
- **An update is not signed, and a freeze is not seen.** `update` trusts what the installer
  trusts: HTTPS to GitHub, and the release's own `SHA256SUMS`, which comes from the same place
  as the archive. It takes no older release, but a host that is shown no newer release at all,
  by a proxy or by whoever answers for GitHub, cannot tell, and stays as it is in silence.
  *Unscheduled: signed releases need a key the maintainers hold. Documented
  ([SECURITY.md](../SECURITY.md)). Found: the update design.*
- **Only installs of the installer update, and not everywhere.** A `.deb` or `.rpm`, a server
  image, an archive unpacked by hand and a build from a clone never update themselves, and
  `update` refuses there (`no_receipt`, `not_a_release_build`). An installer's install does
  not either for root, in a directory another user owns, where `CI` is set, or in a container,
  which is known only by `/.dockerenv` and `/run/.containerenv`: another container runtime is
  not recognised, and an image whose install updates itself there downloads the release again
  in each new container, so pin the version in an image
  ([Install](guides/install.md#how-do-i-install-on-many-hosts)). *Documented
  ([`update`](reference/commands/update.md#automatic-updates-switch)). Found: the update
  design's review.*
- **A host that uses SwarmOps through `swarmops mcp` alone never updates itself.** Nothing
  looks for a release after `mcp`, `serve`, `auth git-credential` or `ws hook`, and none of
  them prints a note. Such a host is updated by `so update`, or by any other command run there
  once a day. *Documented ([`update`](reference/commands/update.md#after-a-command)). Found: the
  update design's review.*
- **One host runs two releases for a while after an update.** A process that runs keeps the
  program it started with, so a `swarmops mcp` server answers with the old release until its
  session ends, while the commands and hooks started after the update run the new one. The
  entries on older binaries under [Workspaces](#workspaces) say what an older build does to a
  newer one's records. On Linux, a process that outlives the replacement of its own file can
  no longer start itself again (the system names its file as deleted): on a store served to
  git, a `swarmops mcp` server from before the update no longer starts the run that makes
  `serve.git` current after a ref move, and the next git connection refreshes it instead, as
  it did before that run existed. Any replacement did this, the installer's too; with automatic
  update it happens without anyone having run one. *Unscheduled: starting the child from
  `/proc/self/exe`. Found: the update design's review.*
- **The note is for a terminal, and can be lost.** What a background run did is printed by the
  next command whose stderr is a terminal, where automatic update is on for that command;
  after `so update --auto off`, or under `SWARMOPS_AUTO_UPDATE=off`, a note that was waiting
  stays in its file and only `so update --status` shows it. A command that reads the note and
  removes it while a background run writes a newer one prints the old note and removes the
  new. A failed install's reason, the installer's last line, is in the printed line and in the
  note file, not in `pending`. *Unscheduled. Found: the automatic update's implementation.*
- **The background run keeps descriptors 10 and above open.** It is started through `/bin/sh`,
  which closes the descriptors 3 to 9 that the command inherited, so that a `flock 9` of a
  script or a pipe a harness reads to its end is not held for the length of a download.
  `unsafe` code is forbidden here, so nothing closes the rest: a descriptor numbered 10 or
  more that the caller passed down without close-on-exec stays open in that run, for up to
  three minutes when it installs. A script that locks through such a descriptor sets
  `SWARMOPS_AUTO_UPDATE=off`. *Unscheduled. Found: the update design's review.*
- **The installer takes no lock.** `update` holds `.swarmops-update.lock` while it replaces the
  binaries; the installer run by hand does not look at it. An installer run into a directory
  while an update runs there can leave `swarmops` and `so` of two releases, which the next
  `so update` or installer run puts right. A stopped `update --auto` or background run can
  leave a file `.swarmops-receipt.<pid>` or `.swarmops-update.note.<pid>` beside the binaries,
  which nothing removes. *Unscheduled. Found: the update design's review.*
- **`update` needs curl where the installer takes wget.** The request for the latest release is
  a run of curl; a host with wget alone is `E_INVALID_ARG` (`details.reason` `curl_missing`),
  though the installer, run by hand, installs there. In the background such a host does
  nothing and says nothing. *Unscheduled. Documented
  ([`update`](reference/commands/update.md#what-it-runs-and-what-that-sends)). Found: the update
  design's review.*
- **A release the built-in installer cannot install fails once, and then waits.** An update
  runs the installer of the build that is installed, not the new release's. A release that
  needs a newer glibc than that installer knows of, that holds no archive for the host, or
  that changed the archive's layout fails there: the background run notes the failure, does
  not try that release again, and the host waits for `so update`, which fails the same way, or
  for the installer from get.swarmops.cc. A download that fails, or does not end within the
  background run's three minutes, is not such a failure: it is tried again at the next day's
  check, in silence, and counts as one only at its third try. A host whose link never
  downloads the archive in three minutes therefore ends there too, after three days, and
  `so update`, which allows ten minutes, is what installs the release. *Documented
  ([the versioning policy](policies/versioning-and-stability.md#what-automatic-update-crosses)
  lists what a release must keep). Found: the update design's review.*
- **The update's tests have run on macOS only.** The tests of `update` and of automatic update
  ran on the maintainers' Mac. Their Linux run is CI's: the pseudo-terminal test there uses
  util-linux's `script`, with other arguments than macOS's, and has not run yet. *Target: the
  first CI run of the branch. Found: the automatic update's implementation.*

## The landing queue

- **The queue's fold reads every queue record of its target.** Each look at a target's queue
  (`queue status`, `queue wait`'s poll, each round of the runner) reads all of the target's
  queue records, landed and removed entries' too, so its cost grows with the queue's history.
  A22's case, 50 entries, does not show it ([perf.md](perf.md#m22--the-landing-queue-under-50-processes--2026-11-18)). *Target: an index of open
  entries, when a measurement asks for one (the M22 core design §9). Found: the M22 core
  design.*
- **A spaced batch leaves its middle trees unchecked.** When more entries wait than the runner
  checks at once (`--inflight`, 4 by default), it checks candidates spread across them and lands
  the longest green prefix: the trees between two checked candidates are never checked
  themselves. What lands is always a tree that passed its check. *Documented (the M22 core
  design §9, requirement C4).*
- **A red head blames the first entry.** When the target's own head fails the check, the first
  entry's candidate fails with it, and that entry is removed (`check_failed`); the next round
  blames the next one. No lane repairs the target first. *Unscheduled (the prototype's
  trunk-repair lane, the M22 core design §8). Found: the M22 core design.*
- **Prepared attempts accumulate.** On a target `rules.toml` marks, each attempt the queue
  prepares is a changeset that no ref names, and one is made again each time the target moves;
  `gc` never removes a changeset, so the attempts stay in the store for good. *Unscheduled.
  Found: the M22-C1 review.*
- **Undoing a publish keeps its Landed records.** `op undo` of a queue's publish moves the target
  back, but the entries it landed stay landed: they are not queued again. *Unscheduled (undo of
  queue records, the M22 core design §8). Found: the M22 core design.*

## The server kit on Kubernetes

What the first installation of the server's Helm chart on a cluster found: chart 0.11.0 with the
0.12.0 image, one pod on a new block volume, its Secrets synced from a secret store
(2026-11-21). The chart's own tests render it and start no pod. Each item names what got that
installation past it.

Five of its findings are fixed since and are not listed: the volume's directories, sshd's key
lines, the root page at start, the backup's settings and the alert program
([changelog](../CHANGELOG.md)).

- **A store the kit makes has no `main`.** `so-kit create-store`, and so `so-kit run setup`,
  runs `init` and writes an `access.toml` that grants the identity `read` and `land` on `main`;
  the store holds no changeset. A push to `refs/land/main` is `E_REV_NOT_FOUND: main: not
  found`, a store client's `sync` is `neither main nor main on the remote exists`, and the grant
  lets no caller make `main`. The operator makes the root commit on the host
  (`commit --allow-empty --advance main`). A store client's `sync` over the git wire needs
  `push` on `main` as well, which that grant lacks. *Unscheduled. Found: the first installation
  on a cluster.*
- **The chart's Service is ports 22 and 443, and takes no label.** A cluster that shares one
  load-balancer address between Services, or picks the address pool by a Service's label, cannot
  give the chart's Service that address: it runs it as `ClusterIP` behind entrances of its own.
  *Unscheduled. Found: the first installation on a cluster.*
- **The server image prints a loader line on every connection.** The image is Debian 12, whose
  glibc is 2.36, and the release binary prints
  `weak version 'GLIBC_2.39' not found (required by /usr/bin/swarmops)` there
  ([Platforms](#platforms)): stock git shows it as a `remote:` line on each fetch and push, and
  it is on `setup`'s log. Nothing fails. *Unscheduled. Found: the first installation on a
  cluster.*
- **The chart's egress names addresses, not pods.** `wiring.networkPolicy.egress` takes
  `(cidr, port)` pairs. A bucket or an alert receiver inside the same cluster is a set of pods,
  which a network plugin that enforces policy by identity does not match by address; a second
  NetworkPolicy with pod selectors, made beside the release, opens them. *Unscheduled. Found:
  the first installation on a cluster.*
- **Nothing schedules the restore drill beside a served release.** The drill is the chart's
  second mode, a release of its own with its own key and credential, to which the item above
  applies again; without it the daily check mails that no rehearsal passed once the last
  record is older than eight days. The first installation runs `so-backup rehearse` from a
  CronJob of its own, with the image, the backup's settings and the rehearsal key.
  *Unscheduled. Found: the first installation on a cluster.*
- **A drill that cannot write a state directory says only that `verify --deep` failed.**
  `verify --deep` makes a memo key under the account's state directory; in a pod whose home is
  on a read-only root that is `E_INVALID_ARG` (`the memo key ... cannot be made`), and
  `so-backup` drops the message and reports `<store> fails verify --deep`. Got past by giving
  the drill's pod a `HOME` it can write. *Unscheduled. Found: the first installation on a
  cluster.*
- **`so-backup` cannot reach a bucket with the curl of an Enterprise Linux 9 host.** The backup
  signs its requests with curl's `--aws-sigv4`, and curl 7.76.1 does not sign what it is told;
  the bucket answers 403 and the backup ends with `cannot ship the backup to the bucket`. This
  is the acceptance case `backup_wipe_restore` for the `.rpm`, red since 2026-11-18. Two builds
  that both call themselves 7.76.1 differ: the one in the current `almalinux:9` image signs the
  host without its port and an upload always as `UNSIGNED-PAYLOAD`, and accepts a request that
  sends just that; the one the acceptance's host has signs `host;x-amz-date` alone and refused
  each of three forms of upload tried (the payload declared unsigned, the body as posted data,
  and that with a content type). curl 7.88.1, as Debian 12 and the image ship it, signs as the
  bucket expects. No form of request was found that every build signs alike, so `so-backup` is
  as it was; signing without curl is the way left. Measured 2026-11-21 with a listener that
  recomputed each signature from the request it received, and with the acceptance run on a
  second host. *Unscheduled.*
- **The image is in no registry, and the chart names no digest.** A release holds the image as
  an OCI archive (`swarmops-server-<version>-oci.tar`); the chart's default repository is not
  published and its default digest is zeros. An operator copies the archive's index into a
  registry of their own, under its digest, and sets `image.repository` and `image.digest`. *Unscheduled. Found: the first
  installation on a cluster.*

## Performance

- **Part of each lock pass through the binary is unexplained.** In the quiet-window run the lock
  passed every 8.27 ms at store level (about two raw `fdatasync`s, which is what a transaction
  makes) and every 13.75 ms through the binary; the difference appears only with the commits'
  own object writes on the same filesystem. *Target: M1.6's quiet-window runs (docs/perf.md),
  then M2's journal-sync decision, both deferred until after the pilot. Found: M1 Task 7b.*
- **Commit-path costs.** Every commit's materialization scans the index tail; and the reflog
  walks frames past the snapshot only to drop them. M2's decision 18, on the `history` bench, keeps
  the commit path as it is: the interpolation search's `find` hit is 64 % below a bisection's at
  1,000,000 changesets (2.58 against 7.23 µs), and a full 1,024-record tail adds 0.05 % to the
  in-lock p50 (the bound is 5 %). The reflog walk is over its 1 ms bound: `reflog(100)` takes
  30.9 ms at 200,000 changesets and 154 ms at 1,000,000
  ([perf.md](perf.md#v010--just-perf-in-a-quiet-window-2026-10-21)). *Target: revisited with
  FORMAT 3, whose per-ref index the walk needs (M20). Found: M1 Tasks 2c and 3; decided by M2's
  decision 18.*
- **Compaction rewrites both sorted views under the writer lock, on FORMAT 1 and 2.** When the
  index's unsorted tail passes 1,024 records, the writer that holds the lock merges it into the sorted views and
  writes them anew before it lets go, so the writers queued behind it wait for a rewrite that
  grows with the store; one that waits past the 10 s `lock_timeout` fails with the retryable
  `E_BUSY`, and nothing is lost. The rewrite takes 50 ms at 100,000 records and 173 ms at
  1,000,000 (p50; 179 ms at most, [perf.md](perf.md#v060--2026-10-28)). It also holds the unsorted
  tail in memory: the tail's ids read in one piece and its (id, record) pairs sorted, 72 bytes a
  record, for a tail of a little past 1,024 records, or more after one transaction that adds
  many (an import's frame). FORMAT 3 keeps the sorted views as immutable runs under a manifest
  and builds them after the lock is released: by the command that wrote, once its reply is out,
  by a commit whose unbuilt tail passes 8,192 records, and by `gc`. A reader there scans the
  unbuilt tail, at most about 9,216 records and a frame while the builds succeed. The lock hold
  of a FORMAT 3 commit at 1,000,000 records is not measured yet
  ([perf.md](perf.md#m20--format-3-at-1000000-records--2026-11-12-not-measured)). *Target:
  `upgrade` to FORMAT 3 (the FORMAT 3 design §2.5), and the measurement in a quiet window. Found:
  M1.6 Task 7 (the compaction design); the 2026-10-20 plan triage; the tail in memory, the M6
  resolve round (issue #20); narrowed by M20.*
- **A blob is stored whole.** Each version of a file is one object (zstd-compressed past a
  small size), with no chunks or deltas, so a small edit to a large file stores it again.
  *Unscheduled (content-defined chunking). Found: the 2026-10-27 completeness report.*
- **`ref log` of a name that never moved reads the whole journal.** A ref's log is the journal's
  moves of it, read back from the end; there is no per-ref index, so a valid name the journal
  records no move of (`E_REF_NOT_FOUND`), or a page below a ref's first move, is answered only
  after every frame is read. Reading back is the `history` bench's reflog case: `main`'s last 100
  moves, read back from the end of a journal whose every frame moves `main`, on a snapshot 31 frames
  past the checkpoint (`reflog100_tail31`), take 30.9 ms on a 200,000-changeset chain and 154 ms on
  a 1,000,000-changeset one (criterion median, [perf.md](perf.md)), against decision 18's 1 ms
  bound; the bench has no case of 1,000,000 frames, and no
  case of a name that never moved. *Target: a per-ref index, which needs a layout (M20, FORMAT 3;
  the M18 design §3.2). Found: the M18 design.*
- **Small object-store costs.** A put that creates a fan-out directory checks for it under the
  store's mutex. *Unscheduled. Found: M1 Task 1.*

## Tests and tooling

These do not change what SwarmOps does, only how well the tests can see it.

- **The gate lints the build without features only through `test_hooks`.** Clippy runs over
  every target with `--all-features`, and without features only for the `test_hooks` target and
  the library crates it builds; the other targets (unit tests, binaries, benches, the other test
  files) are linted only with the features on. *Unscheduled. Found: M1 final fix pass; narrowed by
  the M1.5 final review.*
- **The check gate runs the OpenPGP path only against a stand-in.** Signing a land with `gpg`,
  the check of what it printed, and `show --signed` on an OpenPGP signature are tested in the
  gate against the test kit's stand-in for `gpg`, which prints the documented status lines. The
  interop test with the real `gpg` (a key in a keyring of its own, a signed land, `git
  verify-commit`, `show --signed`) runs only with `SWARMOPS_HOST_GPG=1`, on a host that has
  GnuPG; without the variable it says so and passes. It ran once by hand on 2026-12-04, on macOS
  on Apple silicon with GnuPG 2.5.24, and passed. *Target: the check image gains GnuPG and the
  test runs there. Found: M42 Task 3b.*
- **Coverage is not measured by the gate.** It was measured once, part-way through M1, for core
  and store only: 94.61 % of lines. *Unscheduled.*
- **No test watches what a `RealFs` call does inside.** The order checker judges the order of
  `FsOps` calls, and the power-loss images are built from them, each call taken as `FsOps`
  documents it. That `atomic_replace` syncs its temp file before the rename and the directory
  after it, that `append_durable`, `truncate` and `write_durable_temp` sync, that
  `rename_durable` syncs the directory, and that `sync_data` and `fsync_dir` flush are read in
  `fs_ops.rs`, not tested: a `RealFs` that dropped one of those syncs would pass every gate. The
  tracer of `bench/compare` (`docs/perf.md`) counts a metadata commit's sync calls by file, but
  `just check` does not run it. *Unscheduled. Found: M1.5 final coverage review.*
- **The index reads its vouching journal around the store's filesystem seam.** To vouch for the
  records past the checkpoint, the index reads the journal through a `Journal` of its own on the
  real filesystem: in `Index::open`, which `verify` uses, and in a snapshot's or a write's index
  open that finds none of the changesets past the checkpoint among the index's last records
  (`vouched` and `vouched_with` in `meta/index.rs`). No injected failure, recorded call or hook
  reaches those reads' measurements of `journal.off` and `journal.log`, so their re-read of a
  `journal.off` a writer cut is tested only at the journal's level. *Target: M9 (the metadata
  read paths through `FsOps`, umbrella spec §14; the M6 design, decision D4). Found: M1.5 Task 3 review (M3); M1.5 final
  review (D5).*
- **No test runs a streamed read out of memory.** `stream_failure` turns a zstd stream's
  `OutOfMemory` into a failed read of the object's file, not damage, and its unit test pins that
  mapping. No test drives `read_chunks` (`visit_payload`) into it: no hook injects an allocation
  failure, and a custom allocator needs `unsafe`. Its piece buffer is fixed, so only zstd's own
  allocations (the decoder's context and window) can fail there, and the zstd crate reports those
  as `ErrorKind::Other`: the read comes back as `E_STORE_CORRUPT`, not as a failed read.
  *Unscheduled. Found: issue #4 item 14.*
- **Golden envelopes cover 58 of the 59 error codes.** `error_codes_reach_the_cli` pins the
  envelope of 44, the nine workspace codes (M5), `E_WS_OUTSIDE_PREFIXES` and `E_WS_STALE` (M15),
  `E_FORMAT_REQUIRED` (M6), `E_AUTH` and `E_POLICY_DENIED` (M14), `E_REF_NOT_FOUND` (`ref log`
  of a name that never moved, M18) and `E_CHECK_FILE` (`check list --dir` of a file with a key
  version 1 does not take, M30) among them; `check_status::check_wait_envelope` `E_CHECK_PENDING`
  (`check wait` of a check no result was recorded for, M32-4); `remote_error_codes_golden` the four `E_REMOTE_*`
  codes over smart HTTP and ssh (M13); the FORMAT 2 goldens `E_TAG_IMMUTABLE` and
  `E_MAINTENANCE_BUSY` (M6); `too_new_maps_to_its_code_and_hint` `E_STORE_TOO_NEW` (M20); and goldens
  of their own six the first test cannot raise (M15):
  `E_AMBIGUOUS_ID`, `E_IO_TRANSIENT`, `E_INTERNAL`, `E_CAS_RETRY_EXHAUSTED`, `E_BUSY` in the slow
  `op_log_behind_a_held_lock_is_e_busy`, and `E_UNKNOWN_PARENT` as an error object, since every
  operation resolves a parent first. What remains: `E_QUEUE_WAIT_TIMEOUT` (M22), which `queue wait`
  raises and the queue's own tests pin, not the golden test; and a code a later milestone adds
  joins the same test, which fails until it is pinned or listed. *Closed for today's codes in M18 (the M18 design
  §3.2; `E_IO` joined in M1.6, the six `E_GIT_*` codes in M3, `E_WS_OUTSIDE_PREFIXES` and
  `E_WS_STALE` in M15). Found: the 2026-10-16 comparison.*
- **The git remotes' reference pages have no recorded example.** The pages of `clone`,
  `remote add|remove|list`, `fetch`, `push`, `sync` and `sync status`, and of their five MCP tools,
  say "No recorded example yet": no golden step runs them, since they need a remote. *Unscheduled.
  Found: M13 Task C1.*
- **The weekly live run with GitHub needs this host's runners.** The `github-live` job pushes to a
  scratch repository whose own workflow runs on a self-hosted runner of the maintainers' host; with
  that host down, the job fails its 15-minute wait for the workflow. *Documented. Found: M13 Task
  C13.*
- **The eight-committer race can meet `E_BUSY` on a loaded host.**
  `multiprocess::eight_processes_commit_concurrently_all_persist` races eight commits, which are
  what it measures, so it retries none: a lock wait that load stretches past 10 s fails it. Its
  two fifty-racer siblings run again a command that meets `E_BUSY` (`retry_busy`): the `ref set`
  race its setup commits, and the `commit --advance` race its racers' publishes, since one that
  met `E_BUSY` recorded nothing. *Unscheduled. Found: M1.5 Task 3.*
- **Some tests run on one format.** Verify's damaged ref, lock and checkpoint cases
  run on FORMAT 1 and 2. Every sweep that runs per format (the crash, I/O-error, power-loss and
  SIGKILL sweeps of the store, of the git import and export and of the CLI) runs on all three. The CLI's damaged sorted-view
  cases and the repository's verify cases that compact the index run on FORMAT 2 alone: FORMAT
  3's runs have checks of their own, of a broken partition and a run's CRC. *Unscheduled. Found:
  M6 Task A4; narrowed by issue #20 item 29 and by the FORMAT 3 sweeps (M20).*
- **Gaps the reviews found and left.** The I/O-error sweeps now fail each of a commit's calls
  once, the object store's links and directory fsyncs included, and check that the commit
  reports honestly, but the cleanup after a failed link is still not asserted; the CLI's panic
  path and the journal's adoption path in the crash sweeps are untested; there are no tests yet for a
  relative symlink target or a `..` after a symlink in the store path, and `verify`'s "read only
  up to its damage" message is not pinned; the CLI tests assume a temporary directory without
  spaces; and one end-to-end test skips when run as root. *Unscheduled. Found: M1 Tasks 1, 2a,
  3, 5 and 8, and the final fix pass; narrowed by M1.5 Task 2.*
- **The `git merge-file` oracle pairs lines with Myers.** git 2.43, the declared oracle
  version, has no `--diff-algorithm` for `merge-file` (git 2.44 added it), so the corpus in
  `crates/swarmops-merge/tests/fixtures/merge_file/` records git's merges over its Myers diff,
  while the three-way merge pairs lines with the histogram diff. The cases are built from
  distinct lines, which the two diffs pair alike, and diffy, the other oracle, uses Myers too: a
  merge that only the histogram diff pairs differently is checked by no oracle. *Unscheduled:
  when the declared git moves to 2.44 or later, `generate.sh` adds
  `--diff-algorithm=histogram`. Found: M2 Task 8; M4 Task 3b.*
- **The specs are in Korean.** They are the authority; [architecture.md](architecture.md) is an
  English overview, not a translation. *Unscheduled.*

## The final review's 14 questions

The final review of M1 left 14 questions for the maintainer to rule on. All 14 were ruled, and
each ruling is tracked above:

| # | Question | Ruling | Entry |
| --- | --- | --- | --- |
| 1 | Concurrent `init` on one directory | unsupported, documented; revisit with workspaces | closed in M5: `REPO` is linked no-clobber before `meta/`, under a lock held until `FORMAT`, so one `init` makes the store and the other fails with `E_EXISTS` |
| 2 | Readers return state from frames not yet synced | allowed for local readers; committed snapshots for off-host readers (M8) | "Readers may return state" |
| 3 | The lock's wait tail | `lock_timeout` stays 10 s; a FIFO hand-off later | Unscheduled (the M6 design, decision D3), "bounded, not first-in, first-out" |
| 4 | Commit latency against the spec's target | target restated without syncs; batching re-evaluated | M2 (its Task 4, after the pilot), "Full fsync is slow" |
| 5 | The recovery walk under the lock | with fsck, and the lock timeout against journal size | closed in M6 for FORMAT 2 (entry checksums) and by `swarmops repair`; FORMAT 1, "Recovery after a crash walks all of a FORMAT 1 `journal.off`" |
| 6 | `read_file` reads the whole blob | ranged reads | closed in M6: `cat` reads a blob in windows (ranged reads: M2) |
| 7 | Crafted `journal.off` entries | a per-entry checksum in the next `FORMAT` | closed in M6 for FORMAT 2; FORMAT 1, "Crafted FORMAT 1 `journal.off` entries" |
| 8 | `objects/tmp` leftovers | `gc` | closed in M6: `swarmops gc` |
| 9 | Wide directories in `ls` | size and depth | Unscheduled, "`ls` of a wide directory" (size and depth: M2) |
| 10 | Parked helper threads | the daemon | narrowed by M43-4 to one a lock file, "A lock wait keeps one helper thread a lock file" |
| 11 | `abort()` standing in for `SIGKILL` | a literal `SIGKILL` test | closed in M6: a literal `SIGKILL` test on a real disk; "The power-loss model is a model" |
| 12 | Second root commits | `commit_raw` | closed in M3: `Repo::commit_raw`, the git import's writer, makes a root changeset whatever refs exist |
| 13 | `--expect` with a ref name | documented | "`--expect` with a ref name" |
| 14 | Tests that read host repositories | none in M1: nothing to judge | M3's narrowed by the weekly host-repository round trip; M8 (its Task 11, the pilot), "Real repositories are read weekly only" |
