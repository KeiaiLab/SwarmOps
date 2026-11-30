`check status` rolls up a tree's checks for a stage: for each required check, its latest result
that counts, who recorded it and how old it is, and a verdict that says whether everything
required passed. It reads the records `check record` wrote; it runs no check and writes nothing.

### The tree

- `check status REV`: the tree of the changeset `REV` names, resolved once and recorded in
  `meta.resolved`.
- `check status --tree TREE`: the tree `TREE`, a full id of 64 hex digits (`tree`); the answer has
  no `changeset`.
- `check status --git-commit OID`: the tree of the changeset the store's external id index names
  for the git commit `OID`, a full oid of 40 hex digits (`git_commit`). A commit the store neither
  imported nor exported is [`E_REV_NOT_FOUND`](../../errors.md#e_rev_not_found) with
  `details.reason` `git_commit_unknown` and the hint "the store knows only commits it imported or
  exported: run so fetch"; one it holds only lossily (its changeset is not the commit) is the same
  code with `git_commit_lossy`.
- None of them: the head of `--target`, or of `main`.

More than one of the three is `E_INVALID_ARG`, `details.reason` `subject`. The answer is the same
for a tree whichever way it was named.

### What is required

Every check of the `--stage` (default `before-land`) in the tree's `.swarmops/checks.toml` is
required, and the answer says so with `required_by` `stage`. `required_count` is how many there
are; `--check NAME` (repeatable) lists only those named in `checks`, each a check of the stage
(`no_such_check` otherwise), and changes neither `required_count` nor the verdict, which always
cover every required check; such an answer says `narrowed` (left out otherwise).

With `--target REF`, the file at the head of `REF` is read too, as
[`check plan`](../../commands/check-plan.md) reads it: a check of the stage that file defines and the tree's does
not is in `removed`, and the verdict is `failed`. A check in both files is held to the
stricter `max_age_s` of the two, and says `definition_changed` (left out when false, as
[`check plan`](../../commands/check-plan.md) does) when its definition digest differs between them; that flag
does not change the verdict. Without `--target`, `removed` is empty and the answer has no
`target`. A check file that does not read, in either tree, is `E_CHECK_FILE`, as is a need that
names no check of the file.

### A check's state

A check's key is computed for the tree once, its needs first. Its state is read from the records
under that key for the stage, whichever tree they are about, and, for the last two rules, the
records about this tree:

1. The latest **final** record that counts (`passed`, `failed`, `timed_out`, `cancelled`, `error`
   or `neutral`): its state, unless it has expired. Another granted recorder's later final record
   replaces an earlier one, pass to fail or fail to pass; narrowing who may record is the access
   file's. `reused` is true when the record is about another tree with the same key.
2. With no final record, the latest `pending` one of **this** tree: `pending`, with `waiting_s` how
   long it has waited. A pending record never hides a final one.
3. With neither, a final record of this tree under another key (the check's definition or inputs
   changed since): `expired`, `expired_by` `definition_replaced`.
4. Otherwise `missing`.

`pending`, `missing` and `expired` say `waits_on` `record`. Only `passed` passes: `neutral` is
final and is not a pass, and `error` is the infrastructure's failure, not a pass either.

A record **counts** only while the access file grants its recorder that check, as the file is when
read ([the access file](../../../operate/serve-over-ssh.md#who-a-roll-up-counts)). The records that
do not are counted in the check's `uncounted`, and never shown. With no access file, or one that
cannot be read, nothing counts, and the answer, which is not refused, says so in
`uncounted_because`: `reason` `no_access_file` or `access_file_invalid`, and `message`, the
refusal's own words, the file's error line among them.

### Expired results

A result reads `expired`, never `passed`, when, as the answer is made:

- `max_age`: it is a `passed` record older than its check's `max_age_s` (a key of the check file;
  a check that sets none does not age);
- `definition_replaced`: it was recorded under a definition of the check other than its current
  one;
- `clock`: its time is more than 300 seconds past the clock.

Expiry is worked out when the answer is made and never written: the record is not touched, and
the same record reads `passed` again for a clock that is earlier, or a check file that raises
`max_age_s`. A record's age is counted from when its check completed (`completed_at`, never later
than the record's own time), else from when it was recorded, and is never negative. With
`--target`, `max_age_s` is the stricter of the tree's and the target's for the same check (the
smaller when both set one, the one that is set when only one does), and the check's `max_age_s`
in the answer is the value used.

### Retention

A record recorded longer ago than `retention_days` of the access file's `[checks]` table (90 days
by default) leaves the answer, `uncounted` included, whether or not it counts; the answer gives the
number as `retention_days`. The time is the record's own, never its `completed_at`, which the
recorder supplies. The records, their reports and the journal stay as they are.

### The verdict

| Verdict | When |
| --- | --- |
| `failed` | a required check's latest counting result is final and not a pass (`failed`, `timed_out`, `cancelled`, `error`, `neutral`), or a check was `removed` |
| `none` | no check is required: never `passed` |
| `passed` | something is required and every required check is `passed` |
| `pending` | otherwise: some check is `pending`, `missing` or `expired` |

A red verdict is still an answer: `ok` is true and the exit status is 0. The verdict is for the
whole stage; a gate, not this command, decides what a verdict allows.

### What a gate must know

- Without `--target` the answer trusts the tree's own check file: a change that drops, moves,
  renames or redefines a check, or changes its `max_age_s`, is judged by its own file, so such an
  answer is not a gate. An answer that names a target is judged against the target's file as well
  (`removed`, the stricter `max_age_s`, `definition_changed`).
- Until a required list exists, "required" is every check of the stage in the file.
- `narrowed` says `checks` listed fewer than the required ones; the verdict and `required_count`
  always cover every required check.
- Retention is by the record's own time; age is by `completed_at` when it is set.

### Other fields

`outside` lists, by name and at most 100 of them, the latest counting result of this tree for the
stage under a name that no check file read defines (a result recorded by a tool, say); it is never
required, and `outside_omitted` counts the names past the bound. `file` and `version` are those of
the tree's check file, as [`check list`](../../commands/check-list.md) gives them.

### The store

A read: no identity (`--as` is not read), no writer lock, nothing written, and the store's
`check` feature is neither needed nor turned on. A store with no record, or one below FORMAT 3,
answers with every check `missing`. The answer is made from one snapshot of the store's records.
