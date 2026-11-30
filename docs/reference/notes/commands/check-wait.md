`check wait` blocks until every required check of a tree's stage has a final result, then answers
the roll-up [`check status`](../../commands/check-status.md) gives. It runs no check and writes nothing; it needs
no identity and takes no lock between looks.

### What ends the wait

It looks at the roll-up, and looks again every 2 seconds while the verdict is `pending`. The
first look that finds one of these ends it:

| The roll-up says | The wait ends with |
| --- | --- |
| `passed` | the roll-up, exit 0 |
| `none` | the roll-up at once, exit 0: nothing is required, so there is nothing to wait for. `none` is never a pass: a caller that needs a pass reads `verdict` |
| `failed` | [`E_CHECK_FAILED`](../../errors.md#e_check_failed), exit 1, not retryable |
| `pending` after `--timeout` seconds | [`E_CHECK_PENDING`](../../errors.md#e_check_pending), exit 4, retryable, `details.reason` `timeout` |
| `pending`, and no required check's result changed for `--stall` seconds | `E_CHECK_PENDING`, `details.reason` `stalled` |

The timeout is tested before the stall, so `--timeout 0 --stall 0` is `timeout`. `--timeout 0`
looks once and answers; a `--stall 0` that finds the first look pending is `stalled`. `--timeout`
defaults to 3,600 seconds and `--stall` to 600; both are at most 86,400, and more is
`E_INVALID_ARG` with `details.reason` `timeout_s` or `stall_s` and `details.max`. The last sleep
is cut to the time the timeout leaves, so a wait never runs past it by more than a look.

A result "changed" when, between two looks, the verdict, the required checks `removed`, or any required
check's state, record or count of `uncounted` results is another. A new record, a record that
leaves the roll-up, a grant given or taken away, and a result that expires are changes; the
passing of time alone is not, so a check that never gets a result stalls.

### The tree

The tree, the stage, `--target` and `--check` are those of [`check status`](../../commands/check-status.md), with
the same refusals: at most one of `REV`, `--tree` and `--git-commit`, and a `--check` that names no
check of the stage is `E_INVALID_ARG`. A request that cannot be answered ends the wait at the
first look. The tree is resolved once, at the start: every later look asks for that tree, so a
land onto the target during the wait does not change which tree is waited on. Only the tree is
pinned: `--target`'s check file, the rules file and the access file are read as they are at each
look, so a land onto the target during the wait can add or drop a required check. With a rule of
`rules.toml` for the target, the wait is on the names the rule requires; the stage's other checks
are listed, never waited on.

### The errors

`E_CHECK_FAILED` says "required checks of TREE failed". `details`:

- `reason` `checks_failed`, `tree`, `target` when one was asked, `stage` and `verdict` `failed`;
- `failed`: the required checks whose result is final and not `passed`, each `name`, `state` and,
  when the roll-up shows one, the `record` id, at most 32 of them, and `failed_omitted` with how
  many more there were (left out when none);
- `removed`: the required checks the target defines and the tree dropped (the roll-up's
  `removed_required`), which fail the verdict by themselves, so that `failed` may be empty. A
  removed check that is not required is not listed.

The hint is the `check status` line that shows the roll-up.

`E_CHECK_PENDING` says what it waited for. `details`:

- `reason` `timeout` or `stalled`, `tree`, `target` when one was asked, and `stage`;
- `waiting`: the required checks that are not final (`pending`, `missing` or `expired`), each
  `name` and `state`, at most 32, and `waiting_omitted` when there were more; a required name that
  no check file defines also carries its `note` ("NAME is defined in no check file; results for it
  cannot be recorded yet"), which the hint repeats;
- `timeout_s` and `stall_s`, the bounds in force;
- `uncounted_because`, as in `check status`, when no result can count (no usable `access.toml`):
  the wait can then never succeed, and the hint names the reason.

The hint is the same `check wait` line again; `check status` shows what each check waits on.

`--check` never hides the cause of a failure or of a wait. The verdict, `failed`, `waiting`,
`removed` and the stall all cover every required check of the stage, so a wait on `unit` still
ends `failed` when `lint` failed, and `lint` is listed, and a wait does not stall while `lint`
keeps changing. `--check` narrows only the `checks` that the answer of a pass (or of `none`) lists, as
it does for `check status`; a name that is no check of the stage is refused at the first look. The
`E_CHECK_FAILED` hint is the `check status` line without `--check`.

### Over MCP

The tool `check_wait` is this command. An MCP server answers nothing else while a call waits, so a
call waits at most `timeout_s`, which is 60 seconds when omitted and at most 600; more is
`E_INVALID_ARG` (`details.reason` `timeout_s`, `details.max` 600) before the store is opened.
`stall_s` is as on the command line.

### Cost

Each look is a `check status` of its own, made from one snapshot of the store's records: on a
tree with many checks or many records, a wait costs that every 2 seconds, and a long `--timeout`
costs it many times over. Prefer a stage's few checks to a wait of a day on a large store.
