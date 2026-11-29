# Monitoring

After this page you know what to collect from a swarm and what to read in it.

**You need:** SwarmOps 0.1.0 or newer on Linux (`swarmops --version`);
[Give agents the store](agents.md), whose wrapper keeps the envelopes.

Commands and outputs here follow the
[conventions of the operations guide](../operations.md#how-to-read-these-pages).

## Before you start

- The agents' envelopes: the [wrapper's files](agents.md#keep-a-copy-of-every-envelope), one per
  agent, or the client's transcripts.

## Summarise the envelopes

Every command and every tool result is an envelope, so a log of envelopes is the monitoring data. A
command prints its envelope; the MCP server keeps none of its answers, so what agents' calls did is
read from the files that [the wrapper](agents.md#keep-a-copy-of-every-envelope) keeps, one per agent, or from the
client's transcripts. A line of those files holds its envelope twice, as an object and, escaped, as
text; these commands read the object, which has no escaped quotes, and need no `jq`. In the
wrapper's directory:

```sh
cd ~/.local/state/swarmops/envelopes
for f in *.jsonl; do
  printf '%-22s calls %s, failed %s, recovered %s, warnings %s\n' "${f%.jsonl}" \
    "$(grep -c '"structuredContent"' "$f")" "$(grep -c '"isError":true' "$f")" \
    "$(grep -c '"recovered"' "$f")" "$(grep -c '"warnings":' "$f")"
done
cat *.jsonl | grep -o '"code":"E_[A-Z_]*"' | sort | uniq -c | sort -rn
cat *.jsonl | grep -o '"elapsed_ms":[0-9]*' | cut -d: -f2 | sort -n | tail -3
```

```text
agent_worker-1         calls 7, failed 1, recovered 0, warnings 0
agent_worker-2         calls 6, failed 2, recovered 0, warnings 0
      1 "code":"E_PATH_NOT_FOUND"
      1 "code":"E_CONFLICT"
      1 "code":"E_CAS_MISMATCH"
19
23
31
```

The first command counts, for each agent, the calls answered, the failed ones, the writes that
repaired what a dead writer left (`meta.recovered`) and the results that carry `warnings`; the
second counts the failures by code; the third lists the three slowest calls by `meta.elapsed_ms`.


## What to read in them

### Errors by code

Expected now and then, and handled by the agent: `E_CONFLICT` (exit 3), `E_CAS_MISMATCH` (re-read,
then land). A rising count of `E_BUSY` or `E_CAS_RETRY_EXHAUSTED` (exit 4) means more contention
than the lock serves: too many writers, a slow disk, or something holding the lock (a backup). An
`E_BUSY` whose `op` is `update` (`details.reason` `update_running`) is none of that: two updates of
the program met, and no store was involved. Act at once on `E_IO`, `E_IO_TRANSIENT` (their `details`
name the file operation and the store file), `E_STORE_CORRUPT` and `E_INTERNAL`, and on an MCP
server that exits.

### `meta.recovered`

`meta.recovered` on a write: what it repaired of a writer that died mid-write. Agents get
killed, so it appears now and then; often, it means something keeps killing writers.

### `warnings`

`warnings` in a result: what an operation that succeeded still wants you to know, such as a
commit that is durable but whose follow-up work failed (the next write finishes it), or an export
that wrote commits anew because their history was imported with a loss.

### `meta.elapsed_ms`

`meta.elapsed_ms` of commits and lands: the lock's wait is in it.

### `verify --deep`

`problems` and `findings` empty, on a schedule and on every backup.

### Disk

Free space on the store's filesystem, and the size of `objects/`, `objects/tmp/` and
`meta/derived/`, which only grow. `meta/derived/` grows with the exports: the first export of a
history writes one file of derived git ids per object it exports, about as many files as
`objects/` holds, each taking a whole filesystem block (4 KiB on ext4) for its 72 or 73 bytes. At
470 commits the store took 57 MB in 8,854 files after the import, and 92 MB in 17,232 files after
the first export.

The store keeps one file per object and one per derived value, so count its files and the
filesystem's inodes as well: ext4 fixes the number of inodes when the filesystem is made, and a
store of small files can use them up before it uses the space. [Making room](making-room.md) says
what may go.

```sh
find "$SWARMOPS_REPO" -type f | wc -l
df --output=iused,iavail,ipcent "$SWARMOPS_REPO"
```

```text
91
  IUsed     IFree IUse%
3021323 241161717    2%
```

### The git remote

Each `push`'s and `sync`'s `status`, `rewritten` (0 unless the remote's history was fetched with a
loss) and `dropped`; any `E_REMOTE_UNREACHABLE` (the network; retried), `E_REMOTE_REJECTED` (a
credential or a rule of the remote's) or `E_REMOTE_DIVERGED`; how far `main` is ahead of the trunk
(`swarmops sync status origin`, after a fetch); and any `git/mirror.git.broken-*` directory in the
store, a mirror a fetch moved aside and made again, which SwarmOps never deletes.

### The git side

With a bare clone instead of a remote, each export's `exported`, `branch_moved` and `rewritten` (0 unless the history
was imported with a loss), any `E_GIT_IMPORT_DIVERGED` or `E_GIT_EXPORT_DIVERGED` (someone wrote
the trunk, or an export waits for its review) or `E_GIT_WRITE`, how long the review branch has
been ahead of the trunk (`git -C "$GIT_SIDE" log --oneline stable..review` lists what waits), and
the CI runs on the review branch and the deployment runs on the trunk.

### Check runs

Each check that `swarmops check run` reaches appends one run line, a JSON object, to
`run-lines.jsonl`: in the workspace's `.swarmws/check-runs/`, or beside the kept runs of the
directory it checked. To gather the lines of several directories, workspaces and accounts in one
place, set `SWARMOPS_CHECK_RUN_LINES_DIR` to an absolute directory in the environment of whatever
starts the checks (or pass `--run-lines DIR`): every run then appends there. SwarmOps makes that
directory, if it is not there, for its owner alone, and never changes one that exists: a
directory shared between accounts gets its group and mode from you, and the files in it are made
under each writer's umask. Past 64 MiB the file is renamed to `run-lines.1.jsonl`, replacing the
one older file, so a directory holds at most 128 MiB of lines.

The lines are diagnostics: unsynced, and nothing decides from them. `swarmops check runs
--run-lines DIR` reads them back, newest first, a page at a time; this counts the runs and sums
their checks' seconds over a window of Unix milliseconds, in one page of at most 1,000 lines
(page on with `--cursor` while the answer gives one):

```sh
swarmops check runs --run-lines "$DIR" --since "$FROM_MS" --until "$TO_MS" --limit 1000 |
  jq '.result.runs | {runs: (map(.run) | unique | length), seconds: ((map(.duration_ms) | add // 0) / 1000)}'
```

To count what a plan would have skipped before one is honoured, start the gate with `check run
--shadow` (and, in the directory form, the changed paths with `--changed-from`): every check
still runs, and `swarmops check runs --run-lines "$DIR" --selection` gives the shadow lines'
counts of would-be skips and misses, per check ([`check runs`](../reference/commands/check-runs.md#shadow-lines)).
A miss is a check the plan would have skipped that failed, timed out, or could not start for its
program or directory; a held group lock or a stop is none.

No figure for a host's check runs is recorded yet: [the measurements](../perf.md) hold none.
`peak_rss_kib` is a sample of the check's process group taken once a second on Linux, not the
kernel's high-water mark ([`check run`](../reference/commands/check-run.md#run-lines)).

### `op log`

Who moved which ref, for moves no one expected.

## Next

**Next:** [Troubleshooting](../troubleshooting.md): from a symptom to its cause and the command
that fixes it.

- [Verify and repair](verify-and-repair.md): check a store, and act on what the check finds.
