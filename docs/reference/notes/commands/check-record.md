`check record` writes a check's result on a tree as a check record: one Check fact in the store's
journal, under the check key the store computes. It runs no check: whatever ran the check tells
the store what came of it.

### The tree and the check

- `check record REV CHECK`: the check `CHECK` of the `.swarmops/checks.toml` of `REV`'s tree,
  resolved once and recorded in `meta.resolved`.
- `check record --tree TREE CHECK`: the same, in the tree `TREE`, a full id, read from the store
  by its own id.

A name the file does not define is `E_INVALID_ARG` with `details.reason` `no_such_check`. The key
is made from the tree, the check's definition and the keys of the checks it needs, as
[`check plan`](../../commands/check-plan.md) reads them; a need the file does not define is
`E_CHECK_FILE` (`need`). `--expect-key HEX` refuses another key with `key_mismatch`, and
`details.key` gives the store's.

### The queue

Once the record is written, `check record` starts the landing queue's runner, detached, for each
target [`rules.toml`](../../../operate/serve-over-ssh.md#the-required-list-rulestoml) marks that
has open entries and no runner: the entry whose attempt's tree this result completes lands with no
other call. It starts no runner for a target the rules do not mark, whose runner runs the queue's
own checks. The answer is the record's whatever the start comes to, and no lock is held while the
runner works.

### What a record holds

| Field | From | Rule |
| --- | --- | --- |
| state | `--state` | `pending`, `passed`, `failed`, `timed_out`, `cancelled`, `error` or `neutral` (`state`). Only `passed` passes; `error` is the infrastructure's, not a red check; `neutral` is final, neither. |
| stage | `--stage` | Default `before-land`; a stage name, and one of the check's `stages` (`stage`). |
| summary | `--summary` | One line of 1 to 255 bytes with no control character (`summary`). |
| completed at | `--completed-at` | Unix seconds, no later than the record's time; default the record's own time (`completed_at`). |
| report | `--report` | A version 1 report file, measured before it is read: at most 1 MiB and 1,000 findings, no field version 1 does not know (`report`). Stored as a blob beside the record. |

Through the API and MCP an unknown field of the report is ignored (the stored report holds only
the fields of version 1), while the `--report` file is refused when it holds one.

The record also holds who recorded it (`--as` or `SWARMOPS_AGENT`; without one,
`E_IDENTITY_REQUIRED`), when, and where (`local`).

### Once only

A record is written once when it equals the last record under its key for its stage: the last by
anyone, for any tree. Equal means the same actor, tree, stage, key, state, summary, report, run
and origin, completed at the same time, with the held record at most a day (86,400 seconds) older
than the request; then the answer is that record, `replayed: true`, and nothing is written. A
result with no completion time completes when it is recorded, so only a repeat within the same
second is a replay: a re-run records a new result, and so does an identical result after the day.
After another result, the same content is a new record: a result that returns after
another, another recorder's or another tree's with an equal key too (passed, failed, passed
again), is written again, and a `pending` after a final result is written like any other. The answer gives the `record` id (64 hex digits), the
`tree`, the `check`, the `key`, the `state`, the `stage`, `replayed` and `counted`.

A record id names a record's content: it is a hash of the record's kind, tree, key, time in whole
seconds, recorder and body. Two records with the same content recorded in the same second (passed,
failed, passed again, all within one second) have the same id; journal order, not the id, says
which is later.

### The store

The store must be FORMAT 3 (`E_FORMAT_REQUIRED` otherwise, after the checks above). The report
blob is durable before the record; the writer lock is held only to look for the same record and
write one frame. The first record turns on the store's `check` feature, which cannot be turned
off: a build without it refuses the store with `E_STORE_TOO_NEW`.

### Who may record

The store's `access.toml` says: a grant's `check` lists the check names its `who` may record (the
patterns of the other lists; `*` is every name of a check file). `check record` reads the file
first, before the tree or anything else, and refuses:

- a store with no `access.toml`: `E_AUTH`, `details.reason` `no_access_file`, as `serve` answers;
- a caller no grant names: `E_AUTH`, `unknown_identity`;
- a caller whose grants do not list the check: `E_POLICY_DENIED`, `not_granted`, with
  `details.identity`, `details.action` `check` and `details.check`.

A refusal writes nothing, not a record, not the report's blob, and does not turn on the `check`
feature. The answer's `counted` is true for a record that was taken. A record already in the
journal counts only while the access file, as it is when read, grants its recorder that name: a
revoked grant stops it counting and a grant added later starts it, and with no file nothing
counts. On the store's host the identity is self-asserted, so this defends only records that
arrive through `serve` ([known limitations](../../../known-limitations.md#checks-and-delivery)).
