`check lint` says what a tree's check file names that cannot work. It reads the file as
[`check list`](../../commands/check-list.md) reads it, then looks at what each check names, and runs
nothing: it takes no identity and no lock, and writes nothing. It is the check a gate can make of
its own check file with no parsing: no fault is exit 0, any fault is exit 1.

### Two forms

- **From the store**, `check lint [REV]`: the tree of `REV` (default `main`), resolved once and
  recorded in `meta.resolved`; the answer names that `tree` and says `vouched: false`.
- **From a directory**, `check lint --dir DIR`: the check file and the files below `DIR` on this
  host. It opens no store, so `--repo`, `SWARMOPS_REPO` and `--as` are not used, and the envelope
  has no `meta.repo`. The answer says `vouched: true`; no entry of the directory is followed if it
  is a symbolic link, and `.git` and `.swarmws` are no part of the tree. `REV` and `--dir`
  together are a usage error.

### What it looks at

| Kind | A fault when | `key` | `value` |
| --- | --- | --- | --- |
| `need_undefined` | A need names no check of the file. | `check.<name>.needs` | The need. |
| `need_off_stage` | A need is a check of the file, but not of every stage the check that names it is of: `check run` of one of those stages refuses the run. | `check.<name>.needs` | The need. |
| `input_matches_nothing` | An input pattern matches no entry of the tree. A pattern that names a directory exactly matches nothing, and a link is matched by its own path. | `check.<name>.inputs` | The pattern. |
| `dir_missing` | A check's `dir` is no directory of the tree (a link is none). The root, `.`, always is. | `check.<name>.dir` | The directory. |

Each fault carries the `check` it is of and the `line` its table starts on. The faults come
ordered by check name, then by kind in the order of the table, then by value, at most 1,000 of
them: the rest are counted in `faults_omitted`. A file that does not read is refused as
`check list` refuses it (`E_CHECK_FILE`, with the reason it gives), and so are checks that need
one another in a circle (`cycle`); neither is a fault of the kinds above.

### The answer

No fault: the result holds `vouched`, the `tree` (the store form), the `file` and `version` read,
how many `checks` it looked at and an empty `faults`; exit 0. A tree with no check file has no
check and no fault.

Any fault: `E_CHECK_FILE`, exit 1, not retryable, `details.reason` `lint`. `details.file` and
`details.vouched` say what was read, `details.line` and `details.key` are the first fault's, and
`details.lint` is the whole result, the one the clean answer would have been, with its faults.
The message counts the faults and names the first three, so `--human` prints what to fix; the
hint says where the rest are.

### In the gate

`just check` runs `check lint --dir .` with the build under test, after `check list --dir .`, so
that a need or a pattern that names nothing fails the gate with its line in the log. The CI job
that runs `check run` uses a pinned released build, which reads the file without the keys that
build does not know, so this repository's file declares none of `inputs` or `needs` until that
build holds them.
