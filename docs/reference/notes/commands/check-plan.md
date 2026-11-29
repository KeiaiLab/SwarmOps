`check plan` says which of a tree's checks a change needs, and why. Each check comes back as `run`
or `not_applicable`, with the one reason that decided it. It runs nothing, takes no identity and
no store lock, and writes nothing to a store. It exits 0 whatever the plan says: a plan informs.
A step of a workflow that cannot read the answer treats any non-zero exit as "run".

### Three forms

- **A change in the store**, `check plan HEAD [--base REV] [--target REF] [--key KEY]`: the plan
  of landing `HEAD` onto the target (`main` by default), made by the call `land --dry-run` makes
  (`land_check`): `onto` is the target's head it was made on, `outcome` what the landing would
  come to, `tree` the root tree it would make, and the changed paths those it would change. With
  `--key`, a change the target holds a land of is `replayed`. A change already on the target is
  `nothing_to_land`. Neither has a changed path, so no check is needed. A head or base not found,
  or a base that is no ancestor of the head, is the store's error, not a plan.
- **A workspace**, `check plan [--ws NAME | --ws-path DIR]`, or the workspace around the working
  directory: the plan of its chain onto its target, with the edits in its files added to the
  changed paths. It reads the workspace as `ws status` does and leaves it as it was: the workspace
  must not be rebasing or stale, and its files must stand for its head, as `check run` asks; its
  index file is not written, and no store lock is taken. As every read of a workspace does, it
  finishes a materialisation a crash left, under the workspace's own lock, and its scan makes and
  removes a temporary file in `.swarmws/`. With edits the answer is `vouched: true` and has no
  `tree`, since no changeset holds them; without, it is the store form's answer for the head.
- **A directory**, `check plan --dir DIR`: the files below `DIR` on this host, with the changed
  paths you give. It opens no store, and the answer is `vouched: true`.

The three forms answer the same type. The store form reads the check file of the tree the
landing makes, as `check list` reads it; the directory form reads `DIR`'s own.

### The changed paths of the directory form

`--changed PATH`, repeatable, and `--changed-from FILE` (`-` is standard input) give the changed
paths; both together are one list, sorted, each path once. In a file, entries are separated by a
newline, or with `--nul` by NUL, as `git diff --name-only -z` writes them; a last empty entry is
dropped, and a list given and empty means nothing changed. At most 16 MiB of a file are read, and
at most 100,000 paths. A file that is not there, or is no regular file, is `E_INVALID_ARG` with
`details.reason` `changed_from`. A path is a repository path: `/`-separated, relative, with no
empty, `.` or `..` component and no control character. With neither flag the changes are not
known.

### The rules

The first rule that holds decides each check:

| Rule | State | Reason |
| --- | --- | --- |
| The plan is widened (below) | `run` | `widened` |
| The check declares no `inputs`, and a path changed | `run` | `whole_tree` |
| The check declares no `inputs`, and no path changed | `not_applicable` | `no_input_changed` |
| A changed path matches one of the check's `inputs` | `run` | `input_changed` |
| No changed path matches | `not_applicable` | `no_input_changed` |

A plan never resolves a pattern against the tree: it matches each changed path against the
patterns, which are read as [`check list`](../../commands/check-list.md) gives them. An added, modified, deleted
or merged path matches alike. Each check comes with its definition digest and its stages, as
`check list` gives them. `--stage` keeps the checks of one stage, and leaves out the others
rather than marking them; `--check NAME`, repeatable, keeps the named checks, each of the stage.
A name the file does not define is `E_INVALID_ARG` with `details.reason` `check`, one not of the
stage `stage`. `checks` is empty only when the file defines no check, or none of the stage.

### Failing closed

What a plan cannot read or tell makes the checks run, never skip, and the plan says why in
`widened_by`. When several apply it names the first of this order.

| `widened_by` | When |
| --- | --- |
| `conflict` | The change conflicts with the target: nothing says what it would land. |
| `changes_unknown` | The directory form was given no changed paths. |
| `changes_truncated` | The land check lists more than 1,000 paths, the plan reads more than 100,000, or a file of paths is cut at 16 MiB. |
| `path_unreadable` | An entry is no repository path, holds a control character, is not UTF-8, or, in a list of lines, starts with a quote, as git quotes a path it cannot print: use `-z`. The entry is left out of the list. |
| `edits_outside` | A sparse workspace holds edits off its prefixes, which no path names. |

A widened plan can differ from the plan of the same tree that is not widened, and then it names
every check `run`.

A file that does not read is an error and never an empty plan: the check file of the tree is
`E_CHECK_FILE`, a head or target not found is the store's error, and a `--dir` that is no
directory is `E_INVALID_ARG` with `details.reason` `dir`. `checks` is `[]` only when the file
defines no check of the stage.

### The MCP tool

`swarmops mcp` serves the store form as the tool `check_plan`, whose arguments are `CheckPlanReq`
(`head`, `base`, `target`, `idempotency_key`, `stage`, `checks`) and whose result is the
command's. There is no workspace or directory form there.
