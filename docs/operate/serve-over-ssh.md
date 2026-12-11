# Serve over ssh

After this page people and CI reach a store with stock git alone: clone, fetch, pull and push over
ssh, through `swarmops serve` as the forced command of an `authorized_keys` line.

**You need:** SwarmOps 0.7.0 or newer on Linux (`swarmops --version`); [Stores](stores.md); git
2.39 or newer on the server (`git --version`); an OpenSSH server (`ssh -V`).

Commands and outputs here follow the
[conventions of the operations guide](../operations.md#how-to-read-these-pages); the client
outputs come from a run with git 2.43.0. Over HTTPS instead: [Serve over HTTP](serve-over-http.md),
which reuses this page's access file and refusals.

## Before you start

- `swarmops` and git 2.39 or later on the server ([Install and upgrade](install-and-upgrade.md)),
  an OpenSSH server, and any git on the clients.
- A store under one directory, here `/srv/so`, owned by the account that serves it
  ([Stores](stores.md#set-the-permissions)). A store's name is its directory's path under it: one
  segment of `[a-z0-9][a-z0-9._-]{0,62}`, here `acme`, or an owner's segment and the store's,
  `<owner>/<name>`, as a forge writes a repository's address (`/srv/so/acme-co/app` is
  `ssh://so-host/acme-co/app.git`). An owner's directory holds stores and no store of its own.
- A `FORMAT 2` store for branches beyond `main` and `release/<name>`, and for tags
  (`swarmops init --format 2`, or [`swarmops upgrade`](../reference/commands/upgrade.md)).
- A filesystem that lets the serving account run files: git runs the hooks `serve` writes in the
  store (`git/serve-hooks/pre-receive` and `git/serve-hooks/proc-receive`), so a store mounted
  `noexec` refuses every push.

## How it works

```text
git (client) ──ssh──▶ sshd ──forced command──▶ swarmops serve --root /srv/so --as person/ada
                                                 │ 1 the caller: --as alone
                                                 │ 2 the store named by the client's path
                                                 │ 3 access.toml: may the caller read?
                                                 │ 4 git/serve.git refreshed from the store,
                                                 │   unless git/serve.state shows nothing moved
                                                 ▼
                                    git upload-pack | git receive-pack on serve.git
                                                 │ a fetch: swarmops serve --hook
                                                 │ pack-objects sends the pack, from
                                                 │ git/serve-cache/ when an identical
                                                 │ request was answered before
                                                 │ a push: git checks the pack in its
                                                 │ quarantine, then runs
                                                 ▼
                                    swarmops serve --hook pre-receive: per ref, access,
                                    forward or force, import; one refused ref refuses the
                                    push, and git drops the quarantine
                                                 ▼
                                    swarmops serve --hook proc-receive: per ref, the same,
                                    then compare-and-swap of the store ref, or a land
```

`serve` runs once per connection and ends with it; there is no daemon. The pack protocol is the
host git's, so every git client that talks to GitHub talks to it. What git advertises is the
export of each store ref's committed head, made again before every connection, so a client never
fetches what a crash could take back. `git/serve.state` names the store ref, the changeset and
the commit of each export; a connection whose store refs and `serve.git` refs both match it
advertises `serve.git` as it is, taking neither the store's writer lock nor `git/serve.lock`, so a
fetch with nothing new does not wait behind the agents' lands. Anything else (a ref moved, the file
missing or damaged, a `serve.git` ref moved by hand) refreshes first, as before.

Refreshes coalesce. `git/serve.state` (version 2) also says `covered`: how far into the store's
journal the last full refresh read. A connection that started before that point finds `serve.git`
current even when the store has moved since, because that refresh already holds every land
acknowledged before the connection started; a refresh that finds such a newer export once it has
the lock writes nothing. A refresh lets `git/serve.lock` go while it waits for the store's writer
lock, and a preparation lets it go between its rounds, so connections and pushes do not wait
behind the agents' lands. Only a refresh's last round, after 7 lost to other exports, keeps the
lock while it waits, as a push's export does, so that it ends rather than being refused. A state of version 1 (an older `swarmops`) is read as not current: the
next connection refreshes and writes version 2.

git hands each fetch's pack to `serve --hook pack-objects` (its `uploadpack.packObjectsHook`,
which `serve` sets in git's environment). It sends only commits a served ref is or reaches: a
want of anything else, such as the commit of a refused push that git kept in `serve.git`, is
refused before any byte, with either protocol. Identical requests (the same wants, haves, depth
and options, the same git) share one pack in `git/serve-cache/`: the first produces it, and
the others are sent it, after its header's BLAKE3 digest is checked against its bytes; an entry
that fails the check is removed and the pack produced again. The cache keeps at most 4 GiB a
store, the least recently used removed first.

`git/serve.git`, `git/SERVE`, `git/serve.lock`, `git/serve.state`, `git/serve-hooks/` and
`git/serve-cache/` in the store are a cache of that export: deleted, the next connection makes
them again, and a backup may leave them out. `git/serve-records.jsonl`, its older file and
`git/serve-split/` are [records](#records) of the requests served, which a backup may leave out
too.

## The serving account

One Unix account runs `serve` for every key: the account that owns the stores, since their files
are readable by their owner alone. Its environment does not name the caller: `serve` ignores
`SWARMOPS_AGENT` and `SWARMOPS_RUN_ID`, so a key line without `--as` is refused rather than given
the account's identity.

**Its state directory.** The account keeps one memo key per store,
`$XDG_STATE_HOME/swarmops/memo-keys/<repo_id>.key` (`~/.local/state` without `XDG_STATE_HOME`;
`SWARMOPS_MEMO_KEY_DIR` moves the directory), made at its first connection. With it, the refresh
before each connection stops its walk of the history at what it exported before; without a home
directory it stays correct but walks the history every time. Give the account a home directory it
can write ([Backup and restore](backup-and-restore.md) says what the key is).

**Its first connection** exports the store's whole history into `serve.git`, as loose objects that
`git gc --auto` packs later ([known limitations](../known-limitations.md#git-import-and-export)).
Prepare a large store before people clone it, as the serving account:

```sh
swarmops --repo /srv/so/acme serve --prepare --seed-from /srv/import/acme.git
```

```text
{"ok":true,"op":"serve_prepare","api":1,"result":{"refreshed":{"moved":1,"removed":0,"objects":0},"rounds":1,"seeded":1,"skipped":null,"warnings":[]},...}
```

`--seed-from` names the repository `git import` read: `serve --prepare` fetches the imported
commits' objects from it into `serve.git`, exports (finding every commit there, so writing none),
and packs the whole history with a bitmap. Without `--seed-from` it exports what `serve.git`
lacks. It needs no `--root`; it waits for `git/serve.lock` as a connection does (`--prepare-wait
zero` gives up at once and marks the lock's holder to run again), and exits 0 when it finds
nothing to do. It helps only when it runs as the account that serves the store and that the agents
run as: it writes `serve.git` and uses that account's memo key. Without the memo key, on a store
whose `main` head is no imported commit, it exports nothing and says so in `warnings`; the next
connection then refreshes as before.

**After every ref move** of a store that holds `access.toml` (`land`, `commit --advance`, `ref
set`, `ref delete`, `op undo`, `sync`, `fetch`, `git import` and `ws land`, from the command line
or as an MCP tool) `swarmops` starts `swarmops serve --prepare --prepare-wait zero` for that store
once its response is out (after `git import`, with `--seed-from` the repository it read). That
run is detached: its own process group, no stdin, stdout or stderr, and nobody waits for it; the
MCP server reaps the ones it started. When another refresh holds `git/serve.lock` it leaves
`git/serve.dirty` for that one and exits, so a burst of lands costs one preparation running at a
time. A preparation that fails changes nothing the operation returned; the next connection
refreshes as before. It helps only when the agents run as the same account as `serve`.

## Write `access.toml`

The store grants nothing until its root holds an `access.toml`, read on every connection. Write it
as the serving account, beside `FORMAT` and `REPO`; no command writes it, and a change applies to
the next connection. A push to `refs/land/<target>` also reads it before each land attempt: a
`land` grant removed while a land retries after a lost race stops it before its next attempt,
with the refusal the connection would get and nothing written. An attempt already checked is not
stopped by the check: it can still land, lose its race or conflict.

```toml
# Who may do what through `swarmops serve`.
# Read on every connection and before each land attempt.
version = 1

[[grant]]
who = ["person/ada", "ci/*"]          # an identity, or <family>/* for every instance of a family
read = true                            # clone, fetch, pull
push = ["release/*", "feature/**", "tags/**"]   # refs a push may create and fast-forward
force = ["feature/**"]                 # of those, refs a push may also move backwards or delete
land = ["main", "release/*"]           # targets a push to refs/land/<target> may land onto

[[grant]]
who = ["person/bob"]
read = true

[[grant]]
who = ["ci/*"]
check = ["*"]                          # check names whose results these callers may record

[checks]
retention_days = 90                    # optional, 1 to 3650: how long results stay in the roll-ups
```

- **Names** are store ref names: `main`, `release/1.4`, `feature/x`, `tags/v1.4.0`. A pattern is
  an exact name, `*` for one segment without `/`, or a trailing `**` for every depth below.
- **Grants add up**, and there are no deny rules: what any grant naming the caller allows, the
  caller may do, whatever their order.
- `push`, `force` and `land` each imply `read`. `force` acts only on refs `push` also covers, and
  a deletion needs `force`.
- `main` never moves backwards and is never deleted: a `force` that covers `main` makes the file
  invalid. The example lets people change `main` only by a land; a grant with `push = ["main"]`
  lets a push move it forward along first parents as well.
- `check` lists the check names whose results the callers may record with
  [`check record`](../reference/commands/check-record.md): the same patterns, matched against a
  check's name by whole segments (`*` is every name of a check file, which holds no `/`;
  `github/*` is the names under `github/`). It implies `read`, and nothing more: not `push`, not
  `land`. A caller a grant covers for one name may not record another.
- `[checks]` is optional, and holds one key, `retention_days`, from 1 to 3,650 (default 90): how
  many days results stay in the roll-ups. A result older than that, counted from when its check
  completed (else from when it was recorded), leaves [`check status`](../reference/commands/check-status.md),
  `uncounted` included; the record stays in the journal. A value outside the range, or another
  key, makes the file invalid, at its line.
- The file holds at most 1 MiB ([Access file](../reference/limits.md#access-file)).

### Who may record a check's result

`check record` reads this file, as it is at that moment, before it reads the tree or writes
anything:

- no `access.toml`: [`E_AUTH`](../reference/errors.md#e_auth), `details.reason` `no_access_file`,
  the answer `serve` gives; a store with no grants takes no record;
- no grant names the caller: `E_AUTH`, `unknown_identity`;
- grants name the caller, none lists the check: [`E_POLICY_DENIED`](../reference/errors.md#e_policy_denied),
  `not_granted`, with `details.identity`, `details.action` `check` and `details.check`.

Nothing is written for a refusal: no record, no report blob, and a store that has no record yet
does not turn on its `check` feature. The refusal does not say whether the store has a check of
that name.

A record already in the journal is never rewritten, and it counts only while the file, as it is
when it is read, grants its recorder that check name. Revoke a grant and that identity's records
stop counting; add one and its earlier records start counting; with no file nothing counts. A
record that does not count is still listed, as not counting. On the store's host an identity is
self-asserted, so this defends only the records that arrive through `serve`: see
[Known limitations](../known-limitations.md#checks-and-delivery).

### Who a roll-up counts

[`check status`](../reference/commands/check-status.md) is a read, and reads this file the same
way: a record counts only while the file grants its recorder the check, and it is one of the
records `retention_days` keeps. A reader is not refused for the file, since a broken file would
then take down every reader: with no file, or one that cannot be read, nothing counts, every check
reads `missing`, and the answer says why in `uncounted_because`: `reason` `no_access_file`, or
`access_file_invalid` with the file's error line as `message`. A record of a check the file does
not grant is counted, never shown, in that check's `uncounted`.

A build before this one refuses a file that holds `check` or `[checks]` as any file with a key it
does not know: [`E_POLICY_DENIED`](../reference/errors.md#e_policy_denied) `access_file_invalid`,
with the line, for every caller. Update every build that serves the store before adding them.

| The file | Every caller gets |
| --- | --- |
| Missing | [`E_AUTH`](../reference/errors.md#e_auth), `details.reason` `no_access_file` |
| Not TOML, an unknown key, `version` other than 1, a bad pattern, a `force` covering `main`, more than 1 MiB | [`E_POLICY_DENIED`](../reference/errors.md#e_policy_denied), `details.reason` `access_file_invalid`, with the line |

```text
fatal: remote error: E_POLICY_DENIED: access.toml has force "**", which covers main (line 22)
```

### The required list: `rules.toml`

Which checks a land onto a target needs is the operator's to say, in `rules.toml` in the store's
root, beside `access.toml`. Write it as the serving account; no command writes it. It is read
whenever it is needed, so a change applies to the next read.

```toml
version = 1

[[target]]                       # zero or more; the first table whose ref matches decides
ref = ["main", "release/*"]      # 1 to 64 patterns, the access file's grammar; a first segment
                                 # `tags`, `remote`, `*` or `**` is refused
stage = "before-land"            # optional, default "before-land": one of the six stages
require = ["tests", "lint"]      # 1 to 64 names; each 1 to 128 bytes, ASCII graphic
                                 # only (`!` to `~`: no space, no non-ASCII), no name twice
definition_change = "refuse"     # optional, "refuse" (default) | "allow"
```

- `ref` names the targets the table is for, as the access file's patterns do; the first table in
  the file that matches a ref decides, and a ref no table matches has no rule. The first match
  decides even when its `stage` is not the one asked: with `ref = ["release/*"]` in a first table
  and `ref = ["release/1", "main"]` with `stage = "after-land"` in a second, `release/1` is
  decided by the first table alone, so an `after-land` status of `release/1` finds no rule
  rather than the second table's. A table whose `ref` pattern is written identically to one of an
  earlier table's is refused (`rules_file_invalid`, with the line), because it could never apply
  to it; a pattern that only overlaps an earlier one is allowed.
- With a `rules.toml` in the store, `check status --target` and `check wait --target` take a ref
  name (`main`, `release/1`); a changeset id, a prefix or a `~N` revision is
  [`E_INVALID_ARG`](../reference/errors.md#e_invalid_arg) `details.reason` `target_not_a_ref`.
  Without a `rules.toml` any revision is accepted, as before.
- `stage` is the stage whose results are required. A [`check status --target`](../reference/commands/check-status.md)
  of another stage ignores the table.
- `require` names the checks a land onto the target needs. A name a check file defines is held to
  its result for the tree; a name no check file defines is an outside result, read under a key
  made of the name and the tree, with no definition: `check record` cannot write a result for it
  yet, so the entry in the answer carries a `note` ("NAME is defined in no check file; results
  for it cannot be recorded yet"), and so does the `E_CHECK_PENDING` of a wait that is on it. The
  stage's other checks are listed and are not required.
- `definition_change` says whether a land that alters a required check's definition is refused
  (the default) or allowed. A required check that a change introduces counts as a changed
  definition: with `--target`, a name the table requires that the target's check file does not
  define and the change's tree does is reported with `definition_changed` true, so a change cannot
  satisfy a required name by defining it itself. The landing gate (below) reads
  `definition_change`: with the default `refuse`, a land that changes a required check's
  definition, or that introduces a required check the target's check file does not define yet, is
  refused (`definition_changed`). `definition_change` is per target and stays as it is set: while
  it is `allow`, any change may redefine a required check (to `true`, or narrow its `inputs`) and
  land on results it recorded itself, so set it back to `refuse` after the land that needed it.
  The safer way to introduce or change a required check is to land the check file change first,
  while the rule does not yet require it, and then add the name to `require`.
- A key not listed here, such as a longest timeout for a check, makes the file invalid.
- The file holds at most 1 MiB ([Required list file](../reference/limits.md#required-list-file)).

[`check status --target`](../reference/commands/check-status.md) (and so
[`check wait --target`](../reference/commands/check-wait.md)) and the landing gate read this file.
A file they cannot read refuses every `check status --target` and every writer the gate is asked
about, whatever its ref:
[`E_POLICY_DENIED`](../reference/errors.md#e_policy_denied) `details.reason` `rules_file_invalid`,
with the line (`details.line`), or with `details.bytes` and `details.limit` for a file over 1 MiB.
A store with no `rules.toml` requires every check of the stage, as before. "No `rules.toml`" means
nothing at all at that path: a path that is there and cannot be read as a regular file (a dangling
symlink, a symlink loop, a directory, a read error) is refused with the store's I/O error, never
read as no rules. `signing.toml` is read the same way.

### The landing gate

On a target `rules.toml` marks, [`land`](../reference/commands/land.md) (on the store's host,
through `serve`'s `refs/land/<target>`, or the native wire), `revert` and the queue's publish
publish only a tree whose required results passed, as
`check status --tree <tree> --target <ref>` reads them at that moment. The file is read once per
request, and the roll-up is made with that reading. Each attempt's tree is judged outside the
store's lock, before `signing.toml` signs it; the land then publishes exactly the changeset that
was judged, or, when the target moved meanwhile, merges onto the new head and is judged again. A
judged land is never relocated.

| What the roll-up says | The land |
| --- | --- |
| No result can count (no `access.toml`, or one that does not read) | [`E_POLICY_DENIED`](../reference/errors.md#e_policy_denied) `results_uncounted`, `details.because` |
| A required check whose definition the change alters, or which only the change defines, with `definition_change = "refuse"` | `E_POLICY_DENIED` `definition_changed`, `details.checks` |
| A required result failed, or a required check was removed | [`E_CHECK_FAILED`](../reference/errors.md#e_check_failed) `checks_failed`, `details.failed`, `details.removed` |
| A required result missing, pending or expired | [`E_CHECK_PENDING`](../reference/errors.md#e_check_pending) `checks_pending` (exit 4, retryable), `details.waiting` |
| Every required result passed | Lands; `admitted_by` names each record that admitted it |

A result counts for every tree with the same check key, which covers the check's definition, its
the contents of its declared inputs and its needs: a result recorded for another tree under an equal key admits the
land (`admitted_by.tree` is the record's own tree, not the land's). Narrowing `inputs` is a
changed definition, and is refused by default.

The gate is only as strong as the recorders it counts. A recorder granted a required check can
admit its own change: it records `passed` for the change's tree and lands it. Since the latest
final result wins, it can also overturn another recorder's `failed` by recording a pass after it.
On the store's host identities are self-asserted (`--as`, `SWARMOPS_AGENT`), so there the gate
guides agents and does not defend against them. Grant required checks only to CI jobs, or to
`serve` identities you trust ([Known limitations](../known-limitations.md#checks-and-delivery)).

Every other writer onto a marked target is refused, whoever asks:
`E_POLICY_DENIED` `checks_required`, with `details.ref` and `details.op` (`land_group`, `ref_set`,
`ref_txn`, `ref_delete`, `commit_advance`, `git_import`, `op_undo`, `push`, `sync`, `clone`). A
push to `refs/heads/main` of a marked `main` is refused in `pre-receive`; push to
`refs/land/main` instead. The hint names the way for the op: a push goes to `refs/land/<ref>`, a
group lands its changes one by one with `swarmops land`, a ref move, a commit that advances or an
import lands the change with `swarmops land`, and each of these may queue the change with
`swarmops queue enqueue <ref> --head <change>` instead; a sync, a clone and an undo have no step
an agent can take, since only the operator changes `rules.toml`. No flag, grant or variable bypasses the
gate: the operator's way out is editing `rules.toml`.

On a marked target the landing queue runs no check. `queue enqueue` needs no check in the
repository's `.swarmops/workspaces.json`, and `queue run` prepares each open entry's attempt, the
changeset the land would produce, stacked on the entries ahead of it, which no ref names, and
records it: `queue status` lists its `candidate` and its `tree`, `ws create NAME --base
<candidate>` writes it out, and `check record --tree <tree>` and `check status --tree <tree>
--target <ref>` write and read its results.

Whoever checks the attempt records its results: a CI job, or a `serve` identity you trust, granted
the check in `access.toml`, as for any land (see the trust of recorders above). The queue lands an entry by itself once every required result
for its attempt's tree passes, judged as a land is, onto the head it moves from; the entries
ahead of it in the same chain land with it, since its tree holds their changes. An entry whose
required result failed, or ran out of time, leaves the queue (`check_failed` or `timed_out`),
naming the failing check in its `check`; a change that alters a required check's definition,
where the rule refuses that, leaves the same way. Nothing lands while a required result is
missing or pending: the entry waits, and `queue status` shows the `tree` to check. When the
target moves, each attempt is prepared again on the new head, and its new tree needs its own
results (a result counts for every tree with the same check key). Every `check record` starts
the queue's runner for each target the rules mark that has open entries, so nobody has to wait
or run `queue run`. A refusal no result can lift (no `access.toml`, a `rules.toml` that does not
read) ends the run with that error, and the entries stay.

## Add a key line

In `~/.ssh/authorized_keys` of the serving account, one line per person or tool, each naming its
own identity with `--as` ([Identities](stores.md#identities)):

```text
command="swarmops serve --root /srv/so --as person/ada",restrict ssh-ed25519 AAAA… ada@laptop
command="swarmops serve --root /srv/so --as ci/runner-1",restrict ssh-ed25519 AAAA… ci
```

`restrict` turns off forwarding, the pty and `~/.ssh/rc`; the forced command runs whatever the
client asks, and `serve` reads the request from `SSH_ORIGINAL_COMMAND` without a shell. It runs
`git-upload-pack` and `git-receive-pack` (or `git upload-pack`, `git receive-pack`) on a path that
names one store under `--root`, and refuses anything else. sshd starts the command through the
account's login shell, so `swarmops` must be on that shell's `PATH`, or named by its full path.

## Let protocol v2 through

git sends the protocol it wants in `GIT_PROTOCOL`, which sshd drops unless it accepts it. In
`sshd_config`, then reload sshd:

```text
AcceptEnv GIT_PROTOCOL
```

Without it, clients fall back to protocol v0, which `serve` also serves; v2 sends only the refs a
fetch asks for.

## What a client types

Nothing but stock git, with the store's name as the repository (`.git` is optional):

```sh
git clone ssh://so-host/acme.git              # main, the branches and the tags
git pull --rebase                             # fetch, then rebase onto main
git push origin HEAD:refs/land/main           # land: squashed onto main, as an agent lands
git push origin feature/x                     # a branch of its own (FORMAT 2)
git push --force origin feature/x             # with force granted
git push origin v1.4.0                        # a lightweight tag (FORMAT 2)
git push origin main                          # with push granted on main: forward only
```

A clone's commits keep their ids: the store's history imported from git exports back as itself.

**A land** squashes the pushed commits into one changeset on `main`, as `swarmops land` does, and
names the commit it made; nothing is left under `refs/land/`:

```text
remote: landed onto main as 211c210a39dba59a1f0897b5205bd65678ef79b8: git fetch brings it in
To ssh://so-host/acme.git
 * [new reference]   HEAD -> refs/land/main
```

The landed commit is new to the client, whose author is the pushed commit's and whose committer
is the caller; `git pull --rebase` drops the local commit it replaces:

```text
warning: skipped previously applied commit e6abb43
…
Successfully rebased and updated refs/heads/main.
```

The same push again (a dropped connection, a CI retry) carries the same land key, finds the land
on `main` and writes nothing (`remote: landed already onto main as 211c210…`). The same commit
pushed by another identity is a land of its own: a change of its own, or a refusal with
`E_NOTHING_TO_LAND` when `main` holds its changes already.

**A conflict** writes nothing; the report comes on git's `remote:` lines, at most 50 paths
([Land conflict lines](../reference/limits.md#land-conflict-lines)):

```text
remote: E_CONFLICT: 1 path conflicts with main at b62a907
remote:   README.md: both changed lines 1; main's change by unknown/unknown
remote: resolve it on top of main, then push again
To ssh://so-host/acme.git
 ! [remote rejected] HEAD -> refs/land/main (conflict)
```

`unknown/unknown` names a change that came in from git, which carries no agent; a change an agent
committed in the store names that agent. Fetch, rebase onto `origin/main`, resolve, push again.

## Refusals a client sees

A refusal before git starts is one line, `fatal: remote error: <CODE>: <message>`, and the
envelope after it, which ssh passes on from `serve`'s stderr:

```text
fatal: remote error: E_AUTH: the store has no access.toml: serve grants nothing without one
{"ok":false,"op":"serve","api":1,"error":{"code":"E_AUTH","message":"the store has no access.toml: serve grants nothing without one","retryable":false,"exit":5,"details":{"reason":"no_access_file"},"hint":"the operator writes access.toml in the store's root: version = 1, then one [[grant]] per set of callers (who, read, push, force, land, check)"},"meta":{"elapsed_ms":1,"resolved":{},"auth":"trust"}}
```

A push with one refused ref is refused whole, before any of its objects enters `serve.git`: every
ref is `! [remote rejected] <ref> (pre-receive hook declined)`, and a `remote:` line per ref gives
the reason, `<ref> <CODE>: <message>` (a ref refused only with the others reads `accepted alone`).
Push refs that must land independently in separate pushes. A ref that loses a race after that
check, to another push or a land conflict, is refused alone: `! [remote rejected] <ref>
(<reason>)`. No text names a path of the server.

| The client sees | Why | What to do |
| --- | --- | --- |
| `E_AUTH: serve names no caller: --as is not given, …` | The key line has no `--as` | Operator: add `--as` to the line |
| `E_AUTH: no grant of access.toml names person/eve` | No grant names the caller | Operator: add a grant, or the caller uses its own key |
| `E_AUTH: the store has no access.toml: …` | [Write `access.toml`](#write-accesstoml) | Operator |
| `E_POLICY_DENIED: access.toml … (line N)` | The file is invalid | Operator: fix line N |
| `E_POLICY_DENIED: person/bob may not push feature/b` | The caller's grants do not cover the action and ref | Push to a ref it covers, or land; or the operator widens the grant |
| `E_INVALID_ARG: the path names no store` | The URL's path is no store's name: a third segment, an empty one, or a character outside the grammar | `ssh://<host>/<name>.git` or `ssh://<host>/<owner>/<name>.git` |
| `E_NOT_A_REPO: no store named nope is served` | No such store under `--root` | Check the name with the operator |
| `E_INVALID_ARG: serve runs git-upload-pack, git-receive-pack and swarmops serve --stdio alone` | `ssh so-host <command>`, or `git archive --remote` | Clone, fetch, pull or push with git, or reach the store as a `so://` remote |
| `E_BUSY: …` | Another connection's refresh held `git/serve.lock` for 10 s | Connect again |
| `remote: {"ok":false,…"E_POLICY_DENIED",…"not_served"…}`, then git's `bad pack header` | A fetch by id of an object no served ref reaches | Fetch a branch or a tag |
| `non-fast-forward: main moves along first parents; push to refs/land/main` | A push to `main` that is not forward along first parents, such as the merge `git pull --no-rebase` makes | `git pull --rebase`, or push to `refs/land/main` |
| `! [rejected] … (non-fast-forward)` | A branch moved backwards without `--force` | `--force`, if `force` covers the branch |
| `stale: refs/heads/feature/y moved; fetch first` | Another push moved the ref after this client's fetch | Fetch, then push again |
| `E_REF_PROTECTED: ref "main" is protected: it is never deleted` | A deletion of `main` | None: `main` stays |
| `E_TAG_IMMUTABLE: tag "tags/v0.1.0" cannot move: …` | A tag pushed again at another commit | Delete it (with `force`), then push it again |
| `E_INVALID_ARG: … is an annotated tag, which the store does not hold: …` | `git tag -a` | Push a lightweight tag |
| `E_REF_NAME_INVALID: refs/notes/x is not served: …` | A ref outside `refs/heads/`, `refs/tags/` and `refs/land/` | Push a branch or a tag |
| `E_REF_NAME_INVALID: … names a ref the store reserves` | A branch under `remote/` | Another name |
| `E_FORMAT_REQUIRED: refs/heads/feature/z needs a store of format 2: …` | A branch or tag in a `FORMAT 1` store | Operator: `swarmops upgrade` |
| `E_GIT_IMPORT_LOSSY: …` | The pushed history holds what the store cannot keep, such as a submodule | Push a history without it |

## Records

`serve` appends one JSON line to the store's `git/serve-records.jsonl` for each request it served
from the store on: a clone, a fetch, a push, or a refusal after the store was found. Each line is a
`ServeRecord` (`swarmops schema ServeRecord`):

```sh
tail -n 1 /srv/so/acme/git/serve-records.jsonl
```

```text
{"at":1794048398609,"identity":"person/ada","service":"clone","prepare_ms":50,"send_ms":6335,"bytes":6293595,"exit":0}
```

`at` is when the connection started (Unix milliseconds) and `identity` the caller `serve`
resolved. `service` is `clone` for a fetch that excludes nothing (no have, no excluded commit, no
shallow client), else `fetch` (a fetch with nothing new too), or `push`. For a fetch,
`prepare_ms` runs to the pack's first byte (the refresh, the negotiation, the pack produced or
found in the cache) and `send_ms` from there to the end, so a slow client shows as `send_ms`; for
a push, `send_ms` runs to the start of the push's check (receiving it and git's own checks) and
`prepare_ms` from there to the end (judging, importing, landing, exporting). A request that sent
no pack, or a push that never reached its check, is all `prepare_ms`. `bytes` counts the pack sent
or received, `exit` is git's (`128 + signal` for a git a signal ended) or the refusal's, and
`code` names a refusal's error code, a push's first refused ref among them.
A push the hooks refuse records the refusal's code and that code's exit, though git exits 0:
`E_REF_PROTECTED` for a move of `main` off its first parents, `E_CAS_MISMATCH` for a stale push,
`E_CONFLICT` for a land that conflicts.

The hooks pass their split to the parent `serve` in `git/serve-split/<connection>`, a line per
hook run (a second pack on one connection adds its bytes), which it removes after reading; a
split older than a day, which a `serve` that died left, is removed by the next connection.
Lines are not synced: the records are diagnostics, a reader skips a torn
last line, and nothing reads them for correctness. A record that cannot be written is a `warning:`
line on stderr; the request stands. Records hold no path and nothing of the serving account's
environment. Past 64 MiB the file is renamed `serve-records.1.jsonl`, replacing the one older
file.

## Limits

- A push sends at most 2 GiB (`receive.maxInputSize`, [Push size](../reference/limits.md#push-size));
  git refuses a bigger pack before `serve` decides anything.
- A push names at most 1,000 refs ([Push commands](../reference/limits.md#push-commands)); past
  that, every ref is refused with `too_many_commands`.
- The serve lock waits 10 s, the store's writer lock wait; a refresh moves each served ref at most
  8 times against a concurrent writer before the connection is refused.
- The pack cache holds at most 4 GiB a store
  ([Serve pack cache](../reference/limits.md#internal-values)); a larger pack is sent and not
  kept. A fetch waits at most 10 s for another connection producing the same pack, then
  produces its own.
- The records of a store take at most 64 MiB before they move to the one older file
  ([Serve records](../reference/limits.md#internal-values)).

## Not served

Partial clone filters (the client warns and gets everything), `git push --atomic`, push options,
signed pushes, annotated tag objects, SHA-256 repositories, git LFS, submodules, server-side user
hooks, `git daemon`, a web interface, and `swarmops serve --stdio`, the store-to-store sync, which
is refused with `not_served`. A push to `main` moves it; it does not land: land through
`refs/land/main`.

## Next

**Next:** [Serve over HTTP](serve-over-http.md): the same store over HTTPS, with the same access
file.

- [Where serve answers differently from git](serve-differences.md): each difference a client may
  see.
